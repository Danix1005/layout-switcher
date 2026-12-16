//! Діагностичний лог (`layout-switcher.log`) і вивід у консоль.
//!
//! Лог можна вмикати й вимикати під час роботи (меню значка в треї): файл дописується, а в початок кожного
//! сеансу запису йде подія `start` з тими самими даними про словники й розкладки.
//!
//! Лог не росте без кінця і не зберігає набране вічно (`maintain`, раз на 10 хв):
//! - файл, більший за 5 МБ або з першим записом, старшим за 14 днів, стає `layout-switcher.log.1` (попередній
//!   `.1` видаляється), а `.1`, у який 14 днів нічого не дописувалось, видаляється — давніших за ~4 тижні записів нема;
//! - набрані слова пишуться не довше 7 днів від увімкнення (`words_window`), далі лог іде без слів.
//!
//! Хук клавіатури не має права зависати: якщо його обробник не відповість вчасно, Windows мовчки зніме хук,
//! і перемикач перестане працювати до перезапуску. А запис у консоль може заблокуватись надовго — досить
//! клацнути у вікні консолі (режим виділення). Тому з потоку хука в консоль пишемо лише через `say`: рядок іде
//! в чергу, а друкує його окремий потік.

use std::fs::{File, OpenOptions};
use std::io::{Read, Write};
use std::path::{Path, PathBuf};
use std::sync::mpsc::{channel, Sender};
use std::sync::{Mutex, OnceLock};
use std::time::{Duration, SystemTime, UNIX_EPOCH};

use crate::settings;

/// Розмір, після якого лог переїжджає в `.1`.
const ROTATE_BYTES: u64 = 5 * 1024 * 1024;
/// Вік першого запису, після якого лог переїжджає в `.1`; і вік `.1`, після якого його видаляємо.
const ROTATE_AGE: Duration = Duration::from_secs(14 * 24 * 3600);
/// Скільки пишуться слова від увімкнення.
pub(crate) const WORDS_WINDOW: Duration = Duration::from_secs(7 * 24 * 3600);

pub(crate) struct Logger {
    file: File,
    path: PathBuf,
    /// Час першого запису у файлі (мс Unix): від нього рахуємо вік логу.
    born: u128,
    /// Писати набрані слова (`--log-words`).
    pub(crate) words: bool,
    /// Лог на паузі (Scroll Lock).
    pub(crate) paused: bool,
}

impl Logger {
    /// Один рядок: `час_мс<TAB>подія<TAB>ключ=значення…`
    pub(crate) fn line(&mut self, event: &str, fields: &[(&str, String)]) {
        if self.paused {
            return;
        }
        let ms = SystemTime::now().duration_since(UNIX_EPOCH).map(|d| d.as_millis()).unwrap_or(0);
        let mut s = format!("{ms}\t{event}");
        for (k, v) in fields {
            s.push('\t');
            s.push_str(k);
            s.push('=');
            s.extend(v.chars().map(|c| if matches!(c, '\t' | '\n' | '\r') { ' ' } else { c }));
        }
        s.push('\n');
        let _ = self.file.write_all(s.as_bytes());
    }

    /// Переїхати в `.1` і почати новий файл. `false` — не вдалося (тоді пишемо далі в старий).
    fn rotate(&mut self) -> bool {
        let Ok(fresh) = rotate_file(&self.path) else { return false };
        self.file = fresh;
        self.born = now_ms();
        true
    }
}

fn now_ms() -> u128 {
    SystemTime::now().duration_since(UNIX_EPOCH).map(|d| d.as_millis()).unwrap_or(0)
}

/// `layout-switcher.log` -> `layout-switcher.log.1`
fn older(path: &Path) -> PathBuf {
    let mut s = path.as_os_str().to_owned();
    s.push(".1");
    PathBuf::from(s)
}

/// Час першого запису у файлі (мс Unix), якщо він є.
fn first_record(path: &Path) -> Option<u128> {
    let mut buf = [0u8; 24];
    let n = File::open(path).ok()?.read(&mut buf).ok()?;
    let digits: String = buf[..n].iter().take_while(|b| b.is_ascii_digit()).map(|&b| b as char).collect();
    digits.parse().ok()
}

fn too_old(born: u128) -> bool {
    now_ms().saturating_sub(born) > ROTATE_AGE.as_millis()
}

/// Лог -> `.1` (старий `.1` — геть), і новий порожній файл на місці логу.
fn rotate_file(path: &Path) -> std::io::Result<File> {
    let old = older(path);
    let _ = std::fs::remove_file(&old);
    std::fs::rename(path, &old)?;
    OpenOptions::new().create(true).append(true).open(path)
}

/// `.1`, у який давно нічого не дописувалось, — видалити.
fn drop_stale_older(path: &Path) {
    let old = older(path);
    let stale = std::fs::metadata(&old)
        .and_then(|m| m.modified())
        .ok()
        .and_then(|t| t.elapsed().ok())
        .is_some_and(|age| age > ROTATE_AGE);
    if stale {
        let _ = std::fs::remove_file(old);
    }
}

/// Лог спільний для потоків: виділений фрагмент обробляється у фоновому потоці.
static LOG: Mutex<Option<Logger>> = Mutex::new(None);
/// Шлях до файлу логу (відомий і тоді, коли запис уже вимкнено: меню «Показати теку з логом»).
static PATH: Mutex<Option<PathBuf>> = Mutex::new(None);
/// Дані для події `start`: словники, розкладки, режими. Заповнює `main` при запуску.
static START_INFO: Mutex<Vec<(&'static str, String)>> = Mutex::new(Vec::new());

pub(crate) fn with_log<R>(f: impl FnOnce(&mut Logger) -> R) -> Option<R> {
    let mut g = LOG.lock().unwrap_or_else(|e| e.into_inner());
    g.as_mut().map(f)
}

pub(crate) fn log_enabled() -> bool {
    with_log(|_| ()).is_some()
}

pub(crate) fn log_event(event: &str, fields: Vec<(&str, String)>) {
    with_log(|l| l.line(event, &fields));
}

/// Відкрити лог поруч з exe (або в поточній теці). Повертає шлях, якщо вдалося.
pub(crate) fn open(words: bool) -> Option<PathBuf> {
    let mut candidates = Vec::new();
    if let Ok(exe) = std::env::current_exe() {
        if let Some(dir) = exe.parent() {
            candidates.push(dir.join("layout-switcher.log"));
        }
    }
    // Якщо поруч з exe писати не можна (Program Files) — у профіль користувача.
    if let Some(dir) = std::env::var_os("LOCALAPPDATA") {
        let dir = PathBuf::from(dir).join("layout-switcher");
        if std::fs::create_dir_all(&dir).is_ok() {
            candidates.push(dir.join("layout-switcher.log"));
        }
    }
    candidates.push(PathBuf::from("layout-switcher.log"));
    let (mut file, path) = candidates
        .into_iter()
        .find_map(|p| OpenOptions::new().create(true).append(true).open(&p).ok().map(|f| (f, p)))?;
    // Давній чи великий лог — у `.1`, пишемо з чистого аркуша.
    let size = file.metadata().map(|m| m.len()).unwrap_or(0);
    let mut born = first_record(&path).unwrap_or_else(now_ms);
    if size > ROTATE_BYTES || too_old(born) {
        drop(file);
        file = match rotate_file(&path) {
            Ok(f) => {
                born = now_ms();
                f
            }
            Err(_) => OpenOptions::new().create(true).append(true).open(&path).ok()?,
        };
    }
    drop_stale_older(&path);
    let words = words && words_window(false);
    *LOG.lock().unwrap_or_else(|e| e.into_inner()) = Some(Logger { file, path: path.clone(), born, words, paused: false });
    *PATH.lock().unwrap_or_else(|e| e.into_inner()) = Some(path.clone());
    Some(path)
}

pub(crate) fn set_start_info(fields: Vec<(&'static str, String)>) {
    *START_INFO.lock().unwrap_or_else(|e| e.into_inner()) = fields;
}

/// Подія `start`: версія, чи пишуться слова, як увімкнено (`via`: `args` — параметром, `tray` — з меню), решта даних.
pub(crate) fn log_start(words: bool, via: &str) {
    let mut f = vec![
        ("version", env!("CARGO_PKG_VERSION").to_string()),
        ("words", words.to_string()),
        ("via", via.to_string()),
    ];
    f.extend(START_INFO.lock().unwrap_or_else(|e| e.into_inner()).iter().cloned());
    log_event("start", f);
}

/// Увімкнути лог під час роботи. Повертає шлях до файлу.
pub(crate) fn enable(words: bool, via: &str) -> Option<PathBuf> {
    let path = open(words)?;
    log_start(words, via);
    Some(path)
}

/// Вимкнути лог (файл лишається).
pub(crate) fn disable() {
    log_event("stop", vec![]);
    *LOG.lock().unwrap_or_else(|e| e.into_inner()) = None;
}

/// Запис слів — тимчасовий, для аналізу: не довше `WORDS_WINDOW` від увімкнення. Повторне ввімкнення в цьому
/// вікні його не подовжує; після кінця вікна — починає нове. `check_only`: лише перевірити, чи вікно ще триває.
/// Повертає, чи можна зараз писати слова.
pub(crate) fn words_window(check_only: bool) -> bool {
    let now = settings::now();
    let open = settings::log_words_since().is_some_and(|t| now.saturating_sub(t) < WORDS_WINDOW.as_secs());
    if !open && !check_only {
        settings::set_log_words_since(now);
        return true;
    }
    open
}

/// Обслуговування (раз на 10 хв, не з потоку хука): ротація логу й кінець вікна запису слів.
/// Повертає `true`, якщо щойно вимкнувся запис слів (щоб сказати про це користувачеві).
pub(crate) fn maintain() -> bool {
    let (rotated, words_off) = {
        let mut g = LOG.lock().unwrap_or_else(|e| e.into_inner());
        let Some(l) = g.as_mut() else { return false };
        let size = l.file.metadata().map(|m| m.len()).unwrap_or(0);
        let rotated = (size > ROTATE_BYTES || too_old(l.born)) && l.rotate();
        drop_stale_older(&l.path);
        let words_off = l.words && !words_window(true);
        if words_off {
            l.words = false;
        }
        (rotated, words_off)
    };
    if rotated {
        log_start(words_enabled(), "rotate");
    }
    if words_off {
        log_event("log_words", vec![("state", "off".into()), ("reason", "expired".into())]);
    }
    words_off
}

/// Чи пишуться зараз слова.
pub(crate) fn words_enabled() -> bool {
    with_log(|l| l.words).unwrap_or(false)
}

/// Файл логу, якщо його вже відкривали в цьому запуску.
pub(crate) fn path() -> Option<PathBuf> {
    PATH.lock().unwrap_or_else(|e| e.into_inner()).clone()
}

static OUT: OnceLock<Mutex<Sender<String>>> = OnceLock::new();

/// Запустити потік, який друкує рядки з черги. Після цього `say` ніколи не блокує того, хто її викликав.
pub(crate) fn start_console_thread() {
    let (tx, rx) = channel::<String>();
    if OUT.set(Mutex::new(tx)).is_ok() {
        std::thread::spawn(move || {
            for line in rx {
                println!("{line}");
            }
        });
    }
}

/// Рядок у консоль без ризику зависнути (див. пояснення на початку файлу).
pub(crate) fn say(line: impl Into<String>) {
    let line = line.into();
    match OUT.get() {
        Some(tx) => {
            let _ = tx.lock().unwrap_or_else(|e| e.into_inner()).send(line);
        }
        None => println!("{line}"),
    }
}
