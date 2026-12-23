//! Особистий словник, який програма поповнює сама: `%APPDATA%\layout-switcher\learned_en.txt` і `learned_uk.txt`.
//!
//! Слово потрапляє сюди, коли користувач переніс його в іншу розкладку подвійним Shift (а словники про нього
//! нічого не знали: назви, прізвища, терміни), або коли скасував подвійним Shift АВТОМАТИЧНЕ виправлення (тоді
//! запам'ятовується те, що він набрав, — і більше не виправляється). Що саме вчити, вирішує бібліотека
//! (`Dicts::learnable`, `Dicts::learnable_revert`); тут — файли, облік уживання й черги між потоками.
//!
//! Вивчене не лишається назавжди: поруч зі словом у файлі — дата, коли воно востаннє знадобилося (його набрали
//! чи програма його виправила). Слово, яке не траплялося `FORGET_AFTER_DAYS` днів, програма забуває сама:
//! так зникають випадково вивчені одруки (`worck`, `decktop`). Щойно вивчене слово можна забути з меню значка.
//!
//! Файли звичайні текстові: зайве слово можна видалити в Блокноті (діє після перезапуску програми). Програма,
//! записуючи файл, зважає на такі правки: слово, яке ви видалили, назад не повертається.
//! У потоці хука клавіатури нічого повільного не робимо: лише позначки в пам'яті (`touch`) і черги.

use std::collections::{HashMap, HashSet};
use std::io;
use std::path::PathBuf;
use std::sync::Mutex;

use layout_switcher::detect::Dicts;
use layout_switcher::keymap::{Key, Lang};
use layout_switcher::learnfile::{format_date, key_of, merge, parse_line, Remembered};
use layout_switcher::textfile;

use crate::logger::{self, log_event};
use crate::settings;

/// Слово, яке стільки днів не траплялося, забуваємо.
const FORGET_AFTER_DAYS: i64 = 90;

const HEADER: &str = "\
# Слова, які layout-switcher вивчив сам: ви вручну перенесли їх у цю розкладку подвійним Shift
# (або скасували ним автоматичне виправлення). Тепер вони виправляються (чи не чіпаються) автоматично.
# Після слова — дата, коли воно востаннє знадобилося; слово, не вживане 90 днів, програма забуває сама.
# Зайве слово можна просто видалити з файлу (разом із датою) — зміни діють після перезапуску програми.
";

struct Entry {
    /// Як слово записано (регістр — як вивчили).
    word: String,
    /// День (від 1970-01-01, UTC), коли слово востаннє знадобилося.
    used: i64,
}

#[derive(Default)]
struct Store {
    /// (мова, слово малими) -> запис
    entries: HashMap<(Lang, String), Entry>,
    /// Вивчені в цьому запуску: якщо їх нема у файлі, це не «користувач видалив», а «ще не записали».
    fresh: HashSet<(Lang, String)>,
    /// Останнє вивчене в цьому запуску — для пункту меню «Забути …».
    last: Option<(Lang, String)>,
    /// Що треба переписати на диску.
    dirty: HashSet<Lang>,
    /// Забуті програмою (давно не вживались): прибрати й з файлу.
    forgotten: HashSet<(Lang, String)>,
}

static STORE: Mutex<Option<Store>> = Mutex::new(None);
/// Слова з виправлення виділеного (фоновий потік): їх перевіряє й додає потік хука, коли до нього дійде черга.
static OFFERS: Mutex<Vec<(Vec<Key>, Lang)>> = Mutex::new(Vec::new());
/// Слова, які треба прибрати зі словників (меню значка): забирає потік хука.
static FORGETS: Mutex<Vec<(Lang, String)>> = Mutex::new(Vec::new());
/// Щоб два записи не переплутали файл.
static WRITE: Mutex<()> = Mutex::new(());

fn with_store<R>(f: impl FnOnce(&mut Store) -> R) -> R {
    let mut g = STORE.lock().unwrap_or_else(|e| e.into_inner());
    f(g.get_or_insert_with(Store::default))
}

fn dir() -> Option<PathBuf> {
    std::env::var_os("APPDATA").map(|d| PathBuf::from(d).join("layout-switcher"))
}

fn file(lang: Lang) -> Option<PathBuf> {
    let name = match lang {
        Lang::En => "learned_en.txt",
        Lang::Uk => "learned_uk.txt",
    };
    dir().map(|d| d.join(name))
}

fn today() -> i64 {
    (settings::now() / 86_400) as i64
}

/// Що зараз у файлі. `Ok(None)` — файлу нема; помилка — він є, але саме зараз не читається (його тримає інша програма).
fn read_file(lang: Lang) -> io::Result<Option<Vec<(String, Option<i64>)>>> {
    let Some(path) = file(lang) else { return Ok(None) };
    match textfile::read(&path) {
        Ok(text) => Ok(Some(text.lines().filter_map(parse_line).collect())),
        Err(e) if e.kind() == io::ErrorKind::NotFound => Ok(None),
        Err(e) => Err(e),
    }
}

/// Додати вивчені раніше слова до словників; не вживані `FORGET_AFTER_DAYS` днів — забути.
/// Повертає (англ., укр., забуто).
pub(crate) fn load_into(d: &mut Dicts) -> (usize, usize, usize) {
    let now = today();
    let mut counts = [0usize; 2];
    let mut forgotten = Vec::new();
    with_store(|s| {
        for (i, lang) in [Lang::En, Lang::Uk].into_iter().enumerate() {
            // Не прочитався — цього разу працюємо без нього: запис нижче (`flush`) його слів не зачепить.
            for (word, used) in read_file(lang).ok().flatten().unwrap_or_default() {
                let used = match used {
                    Some(day) => day,
                    None => {
                        s.dirty.insert(lang); // дописати дату (старий формат — без неї: рахуємо від сьогодні)
                        now
                    }
                };
                if now - used > FORGET_AFTER_DAYS {
                    s.dirty.insert(lang);
                    s.forgotten.insert((lang, key_of(&word)));
                    forgotten.push(word);
                    continue;
                }
                d.add_word(lang, &word);
                s.entries.insert((lang, key_of(&word)), Entry { word, used });
                counts[i] += 1;
            }
        }
    });
    if !forgotten.is_empty() {
        flush();
    }
    (counts[0], counts[1], forgotten.len())
}

/// Слово щойно вивчено: запам'ятати й записати у файл (у фоні).
pub(crate) fn save(lang: Lang, word: String) {
    with_store(|s| {
        let k = (lang, key_of(&word));
        s.fresh.insert(k.clone());
        s.forgotten.remove(&k);
        s.last = Some(k.clone());
        s.entries.insert(k, Entry { word, used: today() });
        s.dirty.insert(lang);
    });
    std::thread::spawn(flush);
}

/// Слово `text` (у мові `lang`) щойно набрано чи виправлено: якщо воно вивчене — позначити, що знадобилося.
/// З потоку хука: якщо сховище саме зайняте, просто пропускаємо (позначка раз на день, не критично).
pub(crate) fn touch(lang: Lang, text: &str) {
    let Ok(mut g) = STORE.try_lock() else { return };
    let Some(s) = g.as_mut() else { return };
    let now = today();
    if let Some(e) = s.entries.get_mut(&(lang, key_of(text))) {
        if e.used != now {
            e.used = now;
            s.dirty.insert(lang);
        }
    }
}

/// Записати змінене на диск (раз на 10 хв і перед виходом; не з потоку хука).
pub(crate) fn flush() {
    let _guard = WRITE.lock().unwrap_or_else(|e| e.into_inner());
    for lang in [Lang::En, Lang::Uk] {
        if !with_store(|s| s.dirty.remove(&lang)) {
            continue;
        }
        let Some(path) = file(lang) else { continue };
        // Що зараз у файлі: користувач міг щось видалити (тоді й ми забуваємо) або дописати (лишаємо).
        let on_disk = match read_file(lang) {
            Ok(d) => d,
            Err(e) => {
                // «Не читається» — не те саме, що «порожній»: запис зараз стер би все вивчене раніше.
                with_store(|s| s.dirty.insert(lang)); // спробуємо наступного разу
                log_event("learned_busy", vec![("lang", format!("{lang:?}")), ("error", e.to_string())]);
                continue;
            }
        };
        let exists = on_disk.is_some();
        let on_disk = on_disk.unwrap_or_default();
        let lines = with_store(|s| {
            let fresh: HashSet<String> = s.fresh.iter().filter(|(l, _)| *l == lang).map(|(_, k)| k.clone()).collect();
            let forgotten: HashSet<String> =
                s.forgotten.iter().filter(|(l, _)| *l == lang).map(|(_, k)| k.clone()).collect();
            let (lines, dropped) = {
                let memory: Vec<Remembered> = s
                    .entries
                    .iter()
                    .filter(|((l, _), _)| *l == lang)
                    .map(|((_, k), e)| Remembered { key: k, word: &e.word, used: e.used })
                    .collect();
                merge(&memory, &fresh, &forgotten, &on_disk, exists, today())
            };
            for k in dropped {
                s.entries.remove(&(lang, k));
            }
            lines
        });
        let mut text = String::from(HEADER);
        for (w, used) in lines {
            text.push_str(&format!("{w}\t{}\n", format_date(used)));
        }
        let written = textfile::write(&path, &text).is_ok();
        with_store(|s| {
            if written {
                s.forgotten.retain(|(l, _)| *l != lang); // з файлу їх прибрано; дописане вручну згодом — лишаємо
            } else {
                s.dirty.insert(lang); // спробуємо наступного разу
            }
        });
    }
}

/// Останнє слово, вивчене в цьому запуску, — для меню («Забути «VRX»»).
pub(crate) fn last() -> Option<String> {
    with_store(|s| s.last.as_ref().and_then(|k| s.entries.get(k)).map(|e| e.word.clone()))
}

/// Забути останнє вивчене слово: прибрати з файлу, а потік хука прибере його зі словників.
pub(crate) fn forget_last() -> Option<String> {
    let (lang, word) = with_store(|s| {
        let k = s.last.take()?;
        s.fresh.remove(&k);
        let e = s.entries.remove(&k)?;
        s.dirty.insert(k.0);
        let lang = k.0;
        s.forgotten.insert(k); // якщо файл зараз зайнятий, слово прибере наступний запис
        Some((lang, e.word))
    })?;
    remove_from_file(lang, &word);
    if let Ok(mut q) = FORGETS.lock() {
        q.push((lang, word.clone()));
    }
    let mut fields = vec![("lang", format!("{lang:?}")), ("how", "menu".to_string())];
    if logger::words_enabled() {
        fields.push(("word", word.clone()));
    }
    log_event("learned_forget", fields);
    Some(word)
}

fn remove_from_file(lang: Lang, word: &str) {
    let _guard = WRITE.lock().unwrap_or_else(|e| e.into_inner());
    let Some(path) = file(lang) else { return };
    let Ok(text) = textfile::read(&path) else { return };
    let k = key_of(word);
    let kept: Vec<&str> = text.lines().filter(|l| parse_line(l).is_none_or(|(w, _)| key_of(&w) != k)).collect();
    let _ = textfile::write(&path, &(kept.join("\n") + "\n"));
}

/// Забрати слова, які треба прибрати зі словників (з потоку хука: не чекаємо, якщо черга зайнята).
pub(crate) fn take_forgets() -> Vec<(Lang, String)> {
    match FORGETS.try_lock() {
        Ok(mut q) if !q.is_empty() => std::mem::take(&mut *q),
        _ => Vec::new(),
    }
}

/// Створити порожні файли (з поясненням), якщо їх ще нема, і повернути шлях до англійського — для «показати».
pub(crate) fn ensure_files() -> Option<PathBuf> {
    let _guard = WRITE.lock().unwrap_or_else(|e| e.into_inner());
    for lang in [Lang::En, Lang::Uk] {
        let path = file(lang)?;
        if !path.exists() {
            std::fs::create_dir_all(path.parent()?).ok()?;
            std::fs::write(&path, HEADER).ok()?;
        }
    }
    file(Lang::En)
}

/// Фоновий потік виправив виділене слово: запропонувати його потоку хука (той перевірить словниками).
pub(crate) fn offer(keys: Vec<Key>, lang: Lang) {
    if let Ok(mut q) = OFFERS.lock() {
        if q.len() < 32 {
            q.push((keys, lang));
        }
    }
}

/// Забрати запропоновані слова (з потоку хука: не чекаємо, якщо черга саме зайнята).
pub(crate) fn take_offers() -> Vec<(Vec<Key>, Lang)> {
    match OFFERS.try_lock() {
        Ok(mut q) if !q.is_empty() => std::mem::take(&mut *q),
        _ => Vec::new(),
    }
}
