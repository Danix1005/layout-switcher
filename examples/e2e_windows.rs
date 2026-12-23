//! Наскрізна перевірка на справжній Windows: запускає програму, «набирає» на клавіатурі (`SendInput`) у власному
//! вікні й звіряє, що вийшло на екрані. Під Wine цього не зробиш: там нема другої розкладки.
//!
//! ```text
//! e2e_windows.exe тека\layout-switcher.exe
//! ```
//!
//! Проганяється на GitHub при кожному пуші й перед кожним випуском (`.github/workflows/e2e.yml`). На своєму комп'ютері —
//! теж можна: спершу вийти з програми, а ~2 хв перевірки не чіпати клавіатуру й мишку. Код виходу — скільки сценаріїв
//! не пройшло. Вивчені слова й список застосунків беруться з тимчасової теки, справжні не зачіпаються.

#[cfg(not(windows))]
fn main() {
    eprintln!("ця перевірка працює лише на Windows");
}

#[cfg(windows)]
fn main() {
    let args: Vec<String> = std::env::args().skip(1).collect();
    match args.first().map(String::as_str) {
        Some("--form") => form::run(&args[1], &args[2]),
        Some(exe) => std::process::exit(drive::run(std::path::Path::new(exe))),
        None => {
            eprintln!("e2e_windows.exe <шлях до layout-switcher.exe>");
            std::process::exit(2);
        }
    }
}

#[cfg(windows)]
fn wide(s: &str) -> Vec<u16> {
    s.encode_utf16().chain([0]).collect()
}

/// Вікно з полями, у яких «набирає» перевірка. Окремий процес: так програма бачить його як чужий застосунок, а ім'я exe
/// можна вибрати (`putty.exe` — термінал).
#[cfg(windows)]
mod form {
    use super::wide;
    use std::ptr::{null, null_mut};
    use windows_sys::Win32::Foundation::{HWND, LPARAM, LRESULT, WPARAM};
    use windows_sys::Win32::System::LibraryLoader::GetModuleHandleW;
    use windows_sys::Win32::UI::Input::KeyboardAndMouse::{GetKeyboardLayout, SetFocus};
    use windows_sys::Win32::UI::WindowsAndMessaging::*;

    pub const CLASS: &str = "LsE2eForm";
    pub const FIRST_ID: i32 = 100;
    /// Поля: звичайне, пароль, звичайне, звичайне з текстом. Tab переходить до наступного.
    const FIELDS: [(u32, &str); 4] = [(0, ""), (ES_PASSWORD as u32, ""), (0, ""), (0, "KEEP THIS")];

    unsafe extern "system" fn wndproc(h: HWND, m: u32, w: WPARAM, l: LPARAM) -> LRESULT {
        if m == WM_DESTROY {
            PostQuitMessage(0);
            return 0;
        }
        DefWindowProcW(h, m, w, l)
    }

    /// `title` — щоб знайти саме це вікно; `state` — файл, куди кожні 50 мс пишемо вміст полів і розкладку вікна.
    pub fn run(title: &str, state: &str) {
        unsafe {
            let inst = GetModuleHandleW(null());
            let class = wide(CLASS);
            let mut wc: WNDCLASSW = std::mem::zeroed();
            wc.lpfnWndProc = Some(wndproc);
            wc.hInstance = inst;
            wc.lpszClassName = class.as_ptr();
            wc.hbrBackground = 6 as _; // COLOR_WINDOW + 1
            RegisterClassW(&wc);
            let style = WS_OVERLAPPEDWINDOW | WS_VISIBLE;
            let h = CreateWindowExW(WS_EX_TOPMOST, class.as_ptr(), wide(title).as_ptr(), style, 60, 60, 620, 320, null_mut(), null_mut(), inst, null());
            let mut edits = Vec::new();
            for (i, (extra, text)) in FIELDS.into_iter().enumerate() {
                let style = WS_CHILD | WS_VISIBLE | WS_BORDER | WS_TABSTOP | ES_AUTOHSCROLL as u32 | extra;
                let (y, id) = (20 + 55 * i as i32, FIRST_ID + i as i32);
                edits.push(CreateWindowExW(0, wide("EDIT").as_ptr(), wide(text).as_ptr(), style, 20, y, 560, 30, h, id as usize as _, inst, null()));
            }
            SetFocus(edits[0]);
            SetTimer(h, 1, 50, None);
            let mut m: MSG = std::mem::zeroed();
            let mut last = String::new();
            while GetMessageW(&mut m, null_mut(), 0, 0) > 0 {
                if m.message == WM_TIMER {
                    let mut now = format!("{:08x}", GetKeyboardLayout(0) as usize as u32);
                    for &e in &edits {
                        let mut buf = [0u16; 512];
                        let n = GetWindowTextW(e, buf.as_mut_ptr(), buf.len() as i32).max(0) as usize;
                        now.push('\u{1f}');
                        now.push_str(&String::from_utf16_lossy(&buf[..n]));
                    }
                    if now != last && layout_switcher::textfile::write(std::path::Path::new(state), &now).is_ok() {
                        last = now;
                    }
                }
                if IsDialogMessageW(h, &m) == 0 {
                    TranslateMessage(&m);
                    DispatchMessageW(&m);
                }
            }
        }
    }
}

/// Керування: запуск програми, клавіатура, сценарії.
#[cfg(windows)]
mod drive {
    use super::{form, wide};
    use layout_switcher::keymap::{keys_for, Lang};
    use layout_switcher::textfile;
    use std::path::{Path, PathBuf};
    use std::process::{Child, Command};
    use std::ptr::{null, null_mut};
    use std::thread::sleep;
    use std::time::{Duration, Instant};
    use windows_sys::Win32::Foundation::{GetLastError, HWND, RECT};
    use windows_sys::Win32::UI::Input::KeyboardAndMouse::*;
    use windows_sys::Win32::UI::WindowsAndMessaging::*;

    type Check = Result<(), String>;
    const SPACE: u16 = VK_SPACE;
    const LSHIFT: u16 = VK_LSHIFT;

    fn ms(n: u64) {
        sleep(Duration::from_millis(n));
    }

    fn send(kind: INPUT) -> bool {
        unsafe { SendInput(1, &kind, std::mem::size_of::<INPUT>() as i32) == 1 }
    }

    fn key(vk: u16, up: bool) {
        let scan = unsafe { MapVirtualKeyW(vk.into(), 0) } as u16;
        let extended = matches!(vk, VK_LEFT | VK_RIGHT | VK_HOME | VK_END | VK_INSERT | VK_DELETE);
        let flags = if up { KEYEVENTF_KEYUP } else { 0 } | if extended { KEYEVENTF_EXTENDEDKEY } else { 0 };
        let ki = KEYBDINPUT { wVk: vk, wScan: scan, dwFlags: flags, time: 0, dwExtraInfo: 0 };
        send(INPUT { r#type: INPUT_KEYBOARD, Anonymous: INPUT_0 { ki } });
    }

    fn tap(vk: u16) {
        key(vk, false);
        ms(15);
        key(vk, true);
        ms(35);
    }

    /// Натиснути клавіші, на яких в англійській розкладці стоїть `text` (пробіл — теж).
    fn keys(text: &str) {
        for part in text.split_inclusive(' ') {
            let word = part.trim_end_matches(' ');
            for k in keys_for(word, Lang::En).expect("символи англійської розкладки") {
                if k.shift {
                    key(LSHIFT, false);
                    ms(10);
                }
                tap(k.vk as u16);
                if k.shift {
                    key(LSHIFT, true);
                    ms(10);
                }
            }
            if part.ends_with(' ') {
                tap(SPACE);
            }
        }
    }

    /// Подвійний лівий Shift; `hold` — клавіша, затиснута на цей час.
    fn double_shift(hold: Option<u16>) {
        ms(150);
        if let Some(vk) = hold {
            key(vk, false);
            ms(40);
        }
        for _ in 0..2 {
            key(LSHIFT, false);
            ms(40);
            key(LSHIFT, true);
            ms(80);
        }
        if let Some(vk) = hold {
            key(vk, true);
        }
        ms(500);
    }

    fn window_text(h: HWND) -> String {
        let mut b = [0u16; 200];
        let n = unsafe { GetWindowTextW(h, b.as_mut_ptr(), b.len() as i32) }.max(0) as usize;
        let mut c = [0u16; 200];
        let k = unsafe { GetClassNameW(h, c.as_mut_ptr(), c.len() as i32) }.max(0) as usize;
        format!("«{}» ({})", String::from_utf16_lossy(&b[..n]), String::from_utf16_lossy(&c[..k]))
    }

    /// Відкрите вікно з полями.
    struct Form {
        child: Child,
        hwnd: HWND,
        state: PathBuf,
    }

    impl Drop for Form {
        fn drop(&mut self) {
            let _ = self.child.kill();
            let _ = self.child.wait();
            ms(150);
        }
    }

    impl Form {
        fn field(&self, i: usize) -> String {
            textfile::read(&self.state).unwrap_or_default().split('\u{1f}').nth(i + 1).unwrap_or("").to_string()
        }

        /// Мова розкладки, увімкненої у вікні: молодше слово її номера.
        fn lang(&self) -> u32 {
            let s = textfile::read(&self.state).unwrap_or_default();
            u32::from_str_radix(s.split('\u{1f}').next().unwrap_or(""), 16).unwrap_or(0) & 0x3FF
        }

        /// Клацнути в поле — як людина: вікно стає переднім, а програма починає слово з чистого аркуша.
        fn click(&self, i: usize) -> Check {
            for attempt in 0..4 {
                unsafe {
                    let e = GetDlgItem(self.hwnd, form::FIRST_ID + i as i32);
                    let mut r: RECT = std::mem::zeroed();
                    GetWindowRect(e, &mut r);
                    SetCursorPos(r.right - 12, (r.top + r.bottom) / 2);
                    ms(30);
                    for flags in [MOUSEEVENTF_LEFTDOWN, MOUSEEVENTF_LEFTUP] {
                        let mi = MOUSEINPUT { dx: 0, dy: 0, mouseData: 0, dwFlags: flags, time: 0, dwExtraInfo: 0 };
                        if !send(INPUT { r#type: INPUT_MOUSE, Anonymous: INPUT_0 { mi } }) {
                            return Err(format!("SendInput не працює (помилка {})", GetLastError()));
                        }
                        ms(30);
                    }
                    ms(200);
                    if GetForegroundWindow() == self.hwnd {
                        ms(500); // програма встигає дізнатися, чи це поле пароля
                        return Ok(());
                    }
                    if attempt == 1 {
                        tap(VK_ESCAPE); // меню чи сповіщення поверх
                    }
                    SetForegroundWindow(self.hwnd);
                }
            }
            let fg = unsafe { GetForegroundWindow() };
            Err(format!("вікно перевірки не стало переднім; попереду {}", window_text(fg)))
        }

        fn set_layout(&self, hkl: isize) -> Check {
            unsafe {
                PostMessageW(GetDlgItem(self.hwnd, form::FIRST_ID), WM_INPUTLANGCHANGEREQUEST, 0, hkl);
            }
            self.expect_lang(hkl as u32 & 0x3FF)
        }

        fn expect_lang(&self, want: u32) -> Check {
            wait(|| self.lang() == want).then_some(()).ok_or_else(|| format!("розкладка вікна {:#x}, а мала б бути {want:#x}", self.lang()))
        }

        /// Дочекатися такого тексту в полі й переконатися, що він таким і лишився.
        fn expect(&self, i: usize, want: &str) -> Check {
            wait(|| self.field(i) == want);
            ms(250);
            let got = self.field(i);
            (got == want).then_some(()).ok_or_else(|| format!("поле {i}: «{got}», а мало б бути «{want}»"))
        }
    }

    fn wait(done: impl Fn() -> bool) -> bool {
        let t = Instant::now();
        while t.elapsed() < Duration::from_secs(4) {
            if done() {
                return true;
            }
            ms(40);
        }
        done()
    }

    /// Програма, яку перевіряємо.
    struct App {
        exe: PathBuf,
        log: PathBuf,
        tmp: PathBuf,
        en: isize,
        uk: isize,
        forms: std::cell::Cell<u32>,
    }

    impl App {
        fn command(&self, args: &[&str]) -> Command {
            let mut c = Command::new(&self.exe);
            c.args(args).env("APPDATA", self.tmp.join("appdata")).current_dir(self.exe.parent().unwrap());
            c
        }

        fn log_text(&self) -> String {
            textfile::read(&self.log).unwrap_or_default()
        }

        fn learned(&self) -> String {
            let dir = self.tmp.join("appdata").join("layout-switcher");
            let read = |f: &str| textfile::read(&dir.join(f)).unwrap_or_default();
            let all = read("learned_en.txt") + &read("learned_uk.txt");
            all.lines().filter(|l| !l.starts_with('#')).collect::<Vec<_>>().join("; ")
        }

        /// Нове вікно (`exe` — під яким ім'ям), розкладка й курсор у полі `i`.
        fn form(&self, exe: &str, hkl: isize, i: usize) -> Result<Form, String> {
            let n = self.forms.get() + 1;
            self.forms.set(n);
            let path = self.tmp.join(exe);
            if !path.exists() {
                std::fs::copy(std::env::current_exe().unwrap(), &path).map_err(|e| e.to_string())?;
            }
            let (title, state) = (format!("layout-switcher e2e {n}"), self.tmp.join(format!("form{n}.txt")));
            let child = Command::new(&path).arg("--form").arg(&title).arg(&state).spawn().map_err(|e| e.to_string())?;
            let mut f = Form { child, hwnd: null_mut(), state };
            let (class, name) = (wide(form::CLASS), wide(&title));
            let find = || unsafe { FindWindowW(class.as_ptr(), name.as_ptr()) };
            if !wait(|| !find().is_null() && f.state.exists()) {
                return Err("вікно перевірки не відкрилося".into());
            }
            f.hwnd = find();
            f.click(i)?;
            f.set_layout(hkl)?;
            f.click(i)?;
            Ok(f)
        }
    }

    fn set_clipboard(text: &str) {
        let _ = Command::new("powershell").args(["-NoProfile", "-Command", &format!("Set-Clipboard -Value '{text}'")]).status();
    }

    fn clipboard() -> String {
        let out = Command::new("powershell").args(["-NoProfile", "-Command", "Get-Clipboard"]).output();
        out.map(|o| String::from_utf8_lossy(&o.stdout).trim().to_string()).unwrap_or_default()
    }

    type Scenario = (&'static str, fn(&App) -> Check);

    const SCENARIOS: &[Scenario] = &[
        ("правильно набране не чіпаємо", |a| {
            let f = a.form("form.exe", a.en, 0)?;
            keys("hello world ");
            f.expect(0, "hello world ")
        }),
        ("українське слово в англійській розкладці: текст і розкладка", |a| {
            let f = a.form("form.exe", a.en, 0)?;
            keys("ghbdsn ");
            f.expect(0, "привіт ")?;
            f.expect_lang(0x22)?;
            keys("cdsn ");
            f.expect(0, "привіт світ ")
        }),
        ("англійське слово в українській розкладці: текст і розкладка", |a| {
            let f = a.form("form.exe", a.uk, 0)?;
            keys("hello ");
            f.expect(0, "hello ")?;
            f.expect_lang(0x09)?;
            keys("world ");
            f.expect(0, "hello world ")
        }),
        ("Enter теж завершує слово", |a| {
            let f = a.form("form.exe", a.en, 0)?;
            keys("ghbdsn");
            tap(VK_RETURN);
            f.expect(0, "привіт")
        }),
        ("подвійний Shift туди й назад", |a| {
            let f = a.form("form.exe", a.en, 0)?;
            keys("zyxqw");
            double_shift(None);
            f.expect(0, "янчйц")?;
            double_shift(None);
            f.expect(0, "zyxqw")
        }),
        ("подвійний Shift після пробілу", |a| {
            let f = a.form("form.exe", a.en, 0)?;
            keys("zyxqw ");
            double_shift(None);
            f.expect(0, "янчйц ")
        }),
        ("Ctrl затиснуто й двічі Shift — не виправлення", |a| {
            let f = a.form("form.exe", a.en, 0)?;
            keys("one zyxq");
            double_shift(Some(VK_LCONTROL));
            f.expect(0, "one zyxq")
        }),
        ("Alt затиснуто й двічі Shift — не виправлення", |a| {
            let f = a.form("form.exe", a.en, 0)?;
            keys("one zyxq");
            double_shift(Some(VK_LMENU));
            f.expect(0, "one zyxq")
        }),
        ("слово, Tab, подвійний Shift — наступне поле ціле", |a| {
            let f = a.form("form.exe", a.en, 2)?;
            keys("zyxqw");
            tap(VK_TAB);
            double_shift(None);
            f.expect(3, "KEEP THIS")?;
            f.expect(2, "zyxqw")
        }),
        ("поле пароля не виправляємо", |a| {
            let f = a.form("form.exe", a.en, 1)?;
            keys("ghbdsn");
            tap(VK_TAB);
            f.expect(1, "ghbdsn")
        }),
        ("пароль із подвійним Shift не запам'ятовуємо", |a| {
            let f = a.form("form.exe", a.en, 1)?;
            keys("zyxq");
            double_shift(None);
            keys("wvu");
            tap(VK_TAB);
            ms(600);
            keys("hello ");
            f.expect(2, "hello ")?;
            ms(500);
            let l = a.learned();
            l.is_empty().then_some(()).ok_or_else(|| format!("у вивчених словах: {l}"))
        }),
        ("перенесене слово запам'ятовуємо, далі воно виправляється саме", |a| {
            let f = a.form("form.exe", a.en, 0)?;
            keys("zyxq");
            double_shift(None);
            keys("wvu hello ");
            f.expect(0, "янчйцмг hello ")?;
            if !wait(|| a.learned().contains("янчйцмг")) {
                return Err(format!("слово не вивчено: {}", a.learned()));
            }
            drop(f);
            let f = a.form("form.exe", a.en, 0)?;
            keys("zyxqwvu ");
            f.expect(0, "янчйцмг ")
        }),
        ("виділений текст: переклад, а буфер обміну той самий", |a| {
            set_clipboard("my clipboard");
            let f = a.form("form.exe", a.en, 0)?;
            unsafe { SendMessageW(GetDlgItem(f.hwnd, form::FIRST_ID), WM_SETTEXT, 0, wide("ghbdsn cdsn").as_ptr() as isize) };
            f.expect(0, "ghbdsn cdsn")?;
            tap(VK_HOME);
            key(VK_LSHIFT, false);
            tap(VK_END);
            key(VK_LSHIFT, true);
            double_shift(None);
            f.expect(0, "привіт світ")?;
            ms(700);
            let c = clipboard();
            (c == "my clipboard").then_some(()).ok_or_else(|| format!("у буфері обміну «{c}»"))
        }),
        ("термінал: єдине слово рядка й Enter може бути паролем", |a| {
            let f = a.form("putty.exe", a.en, 0)?;
            keys("ghbdsn");
            tap(VK_RETURN);
            ms(400);
            f.expect(0, "ghbdsn")
        }),
        ("термінал: речення виправляємо", |a| {
            let f = a.form("putty.exe", a.en, 0)?;
            keys("ghbdsn cdsn");
            tap(VK_RETURN);
            f.expect(0, "привіт світ")
        }),
        ("пауза й відновлення", |a| {
            let code = |arg: &str| a.command(&[arg]).status().ok().and_then(|s| s.code());
            if code("--pause") != Some(0) {
                return Err("--pause не спрацював".into());
            }
            let typed = a.form("form.exe", a.en, 0).and_then(|f| {
                keys("ghbdsn ");
                f.expect(0, "ghbdsn ")
            });
            if code("--resume") != Some(0) {
                return Err("--resume не спрацював".into());
            }
            typed?;
            let f = a.form("form.exe", a.en, 0)?;
            keys("ghbdsn ");
            f.expect(0, "привіт ")
        }),
    ];

    fn layout(id: &str) -> isize {
        unsafe { LoadKeyboardLayoutW(wide(id).as_ptr(), KLF_NOTELLSHELL | KLF_SUBSTITUTE_OK) as isize }
    }

    fn layouts() -> String {
        let mut l = [null_mut(); 32];
        let n = unsafe { GetKeyboardLayoutList(l.len() as i32, l.as_mut_ptr()) }.max(0) as usize;
        l[..n].iter().map(|h| format!("{:08x}", *h as usize as u32)).collect::<Vec<_>>().join(", ")
    }

    pub fn run(exe: &Path) -> i32 {
        let exe = std::fs::canonicalize(exe).unwrap_or_else(|e| panic!("{}: {e}", exe.display()));
        // `\\?\C:\…` деякі програми не розуміють — прибираємо цей префікс.
        let exe = PathBuf::from(exe.to_string_lossy().trim_start_matches(r"\\?\").to_string());
        unsafe {
            if !FindWindowW(wide("LayoutSwitcherTray").as_ptr(), null()).is_null() {
                eprintln!("layout-switcher уже запущено: вийдіть із нього (меню значка → Вийти) і повторіть");
                return 2;
            }
        }
        let (en, uk) = (layout("00000409"), layout("00000422"));
        println!("розкладки: en={en:08x} uk={uk:08x}; у системі: {}", layouts());
        println!("переднє вікно: {}", window_text(unsafe { GetForegroundWindow() }));

        let tmp = std::env::temp_dir().join(format!("ls-e2e-{}", std::process::id()));
        std::fs::create_dir_all(tmp.join("appdata")).expect("тимчасова тека");
        let log = exe.with_file_name("layout-switcher.log");
        let _ = std::fs::remove_file(&log);
        let app = App { exe, log, tmp, en, uk, forms: Default::default() };

        let mut child = app.command(&["--log-words", "--injected=accept", "--quiet"]).spawn().expect("запуск програми");
        let ready = wait(|| app.log_text().contains("\tstart\t")) || wait(|| app.log_text().contains("\tstart\t"));
        if !ready {
            println!("::error::програма не запустилася (код {:?}). Лог: {}", child.try_wait(), app.log_text());
            let _ = child.kill();
            return 1;
        }
        println!("{}", app.log_text().lines().find(|l| l.contains("\tstart\t")).unwrap_or("").replace('\t', " "));

        let mut failed = 0;
        for (name, scenario) in SCENARIOS {
            let mark = app.log_text().len();
            let mut result = scenario(&app);
            if let Err(e) = &result {
                println!("::warning::«{name}» — не з першої спроби: {e}");
                ms(1500);
                result = scenario(&app);
            }
            match result {
                Ok(()) => println!("OK       {name}"),
                Err(e) => {
                    failed += 1;
                    println!("::error::{name}: {e}");
                    for l in app.log_text().get(mark..).unwrap_or("").lines() {
                        println!("         {}", l.replace('\t', " "));
                    }
                }
            }
        }

        // Програма жива, без паніки, і виходить за командою.
        let alive = matches!(child.try_wait(), Ok(None));
        let panics: Vec<String> = app.log_text().lines().filter(|l| l.contains("\tpanic\t")).map(str::to_string).collect();
        let exit = app.command(&["--exit"]).status().ok().and_then(|s| s.code());
        let gone = wait(|| unsafe { FindWindowW(wide("LayoutSwitcherTray").as_ptr(), null()).is_null() });
        let code = child.wait().ok().and_then(|s| s.code());
        let unsigned = app.command(&[&format!("--check-signature={}", app.exe.display())]).status().ok().and_then(|s| s.code());
        for (name, ok) in [
            ("програма дожила до кінця".to_string(), alive),
            (format!("без паніки {panics:?}"), panics.is_empty()),
            (format!("вихід за командою (код {exit:?}, програма {code:?})"), exit == Some(0) && gone && code == Some(0)),
            (format!("перевірка підпису відповідає (код {unsigned:?})"), matches!(unsigned, Some(0 | 3))),
        ] {
            println!("{}{name}", if ok { "OK       " } else { "::error::" });
            failed += i32::from(!ok);
        }
        let _ = std::fs::remove_dir_all(&app.tmp);
        println!("{}", if failed == 0 { "усе пройшло".to_string() } else { format!("не пройшло: {failed}") });
        failed
    }
}
