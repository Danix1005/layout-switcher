//! Наскрізна перевірка на справжній Windows: запускає програму, «набирає» на клавіатурі (`SendInput`) у власному
//! вікні й звіряє, що вийшло на екрані. Під Wine цього не зробиш: там нема другої розкладки.
//!
//! ```text
//! e2e_windows.exe тека\layout-switcher.exe [тека-з-файлами-для-оновлення]
//! ```
//!
//! Проганяється на GitHub при кожному пуші й перед кожним випуском (`.github/workflows/windows.yml`). На своєму
//! комп'ютері — теж можна: спершу вийти з програми, а ~2 хв перевірки не чіпати клавіатуру й мишку. Код виходу — скільки
//! сценаріїв не пройшло. Вивчені слова й список застосунків беруться з тимчасової теки, справжні не зачіпаються.
//!
//! Друга тека — для перевірки оновлень (див. `updates`): збірка з `--features update-test` і її підписані копії.

#[cfg(not(windows))]
fn main() {
    eprintln!("ця перевірка працює лише на Windows");
}

#[cfg(windows)]
fn main() {
    let args: Vec<String> = std::env::args().skip(1).collect();
    match args.first().map(String::as_str) {
        Some("--form") => form::run(&args[1], &args[2]),
        Some(exe) => {
            let mut failed = drive::run(std::path::Path::new(exe));
            if let (Some(dir), true) = (args.get(1), failed != drive::REFUSED) {
                failed += updates::run(std::path::Path::new(dir));
            }
            println!("{}", if failed == 0 { "УСЕ ПРОЙШЛО".to_string() } else { format!("НЕ ПРОЙШЛО: {failed}") });
            std::process::exit(failed);
        }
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
    /// «Українська мова + клавіатура США»: індикатор показує УКР, а друкується англійською (її додає RDP).
    const ODD_LAYOUT: u32 = 0x0409_0422;
    /// Код «перевірку не починали» (програму вже запущено).
    pub const REFUSED: i32 = 200;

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

    fn mouse_click() -> Check {
        ms(30);
        for flags in [MOUSEEVENTF_LEFTDOWN, MOUSEEVENTF_LEFTUP] {
            let mi = MOUSEINPUT { dx: 0, dy: 0, mouseData: 0, dwFlags: flags, time: 0, dwExtraInfo: 0 };
            if !send(INPUT { r#type: INPUT_MOUSE, Anonymous: INPUT_0 { mi } }) {
                return Err(format!("SendInput не працює (помилка {})", unsafe { GetLastError() }));
            }
            ms(30);
        }
        Ok(())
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

        /// Розкладка, увімкнена у вікні (HKL).
        fn layout(&self) -> u32 {
            let s = textfile::read(&self.state).unwrap_or_default();
            u32::from_str_radix(s.split('\u{1f}').next().unwrap_or(""), 16).unwrap_or(0)
        }

        /// Клацнути в поле — як людина: вікно стає переднім, а програма починає слово з чистого аркуша.
        fn click(&self, i: usize) -> Check {
            for attempt in 0..4 {
                unsafe {
                    let e = GetDlgItem(self.hwnd, form::FIRST_ID + i as i32);
                    let mut r: RECT = std::mem::zeroed();
                    GetWindowRect(e, &mut r);
                    SetCursorPos(r.right - 12, (r.top + r.bottom) / 2);
                    mouse_click()?;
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
            self.expect_layout(hkl)
        }

        fn expect_layout(&self, hkl: isize) -> Check {
            let want = hkl as u32;
            wait(|| self.layout() == want).then_some(()).ok_or_else(|| format!("розкладка вікна {:08x}, а мала б бути {want:08x}", self.layout()))
        }

        /// Дочекатися такого тексту в полі й переконатися, що він таким і лишився.
        fn expect(&self, i: usize, want: &str) -> Check {
            wait(|| self.field(i) == want);
            ms(250);
            let got = self.field(i);
            (got == want).then_some(()).ok_or_else(|| format!("поле {i}: «{got}», а мало б бути «{want}»"))
        }
    }

    fn wait(mut done: impl FnMut() -> bool) -> bool {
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
        installed: Vec<u32>,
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

        fn learned_file(&self, name: &str) -> PathBuf {
            self.tmp.join("appdata").join("layout-switcher").join(name)
        }

        fn learned(&self) -> String {
            let read = |f: &str| textfile::read(&self.learned_file(f)).unwrap_or_default();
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

    /// Сторінка з двома полями на все вікно: угорі звичайне, внизу — пароль. Вміст полів — у заголовку вікна.
    const PAGE: &str = r#"<!doctype html><meta charset="utf-8"><title>LsE2e||</title>
<style>*{margin:0;border:0;box-sizing:border-box}input{display:block;width:100vw;height:50vh;font:24px sans-serif;border:2px solid #888}</style>
<input id="a" autocomplete="off"><input id="b" type="password" autocomplete="new-password">
<script>const show=()=>document.title='LsE2e|'+a.value+'|'+b.value;a.oninput=b.oninput=show;setInterval(show,100)</script>"#;

    /// Справжній Chrome або Edge: поле пароля там видно лише через UI Automation, а текст живе не у вікнах Windows.
    struct Browser {
        child: Child,
        hwnd: HWND,
    }

    impl Drop for Browser {
        fn drop(&mut self) {
            unsafe { PostMessageW(self.hwnd, WM_CLOSE, 0, 0) };
            ms(700);
            let _ = self.child.kill();
            let _ = self.child.wait();
        }
    }

    unsafe extern "system" fn find_page(h: HWND, out: isize) -> i32 {
        if window_text(h).starts_with("«LsE2e|") {
            *(out as *mut HWND) = h;
            return 0;
        }
        1
    }

    impl Browser {
        fn open(a: &App) -> Result<Option<Browser>, String> {
            let dirs = ["ProgramFiles", "ProgramFiles(x86)"].iter().filter_map(std::env::var_os).map(PathBuf::from);
            let exes = [r"Google\Chrome\Application\chrome.exe", r"Microsoft\Edge\Application\msedge.exe"];
            let Some(exe) = dirs.flat_map(|d| exes.map(|e| d.join(e))).find(|p| p.exists()) else { return Ok(None) };
            let page = a.tmp.join("page.html");
            textfile::write(&page, PAGE).map_err(|e| e.to_string())?;
            let n = a.forms.get() + 1;
            a.forms.set(n);
            let child = Command::new(&exe)
                .arg(format!("--app=file:///{}", page.display().to_string().replace('\\', "/")))
                .arg(format!("--user-data-dir={}", a.tmp.join(format!("browser{n}")).display()))
                .args(["--no-first-run", "--no-default-browser-check", "--disable-extensions", "--disable-sync"])
                .args(["--window-position=40,40", "--window-size=700,500"])
                .spawn()
                .map_err(|e| e.to_string())?;
            let mut hwnd: HWND = null_mut();
            let mut found = false;
            for _ in 0..5 {
                found = found || wait(|| unsafe {
                    EnumWindows(Some(find_page), &mut hwnd as *mut HWND as isize);
                    !hwnd.is_null()
                });
            }
            let b = Browser { child, hwnd };
            if !found {
                return Err("вікно браузера не відкрилося".into());
            }
            unsafe { SetWindowPos(hwnd, HWND_TOPMOST, 0, 0, 0, 0, SWP_NOMOVE | SWP_NOSIZE) };
            ms(1500);
            println!("         {}: {}", exe.file_name().unwrap().to_string_lossy(), window_text(hwnd));
            Ok(Some(b))
        }

        /// Клацнути на стільки чвертей висоти вікна нижче верху: 1 — перше поле, 3 — пароль.
        fn click(&self, quarter: i32) -> Check {
            for _ in 0..4 {
                unsafe {
                    let mut r: RECT = std::mem::zeroed();
                    GetWindowRect(self.hwnd, &mut r);
                    SetCursorPos((r.left + r.right) / 2, r.top + (r.bottom - r.top) * quarter / 4);
                    mouse_click()?;
                    ms(900); // перший запит до браузера про доступність буває повільним
                    if GetForegroundWindow() == self.hwnd {
                        return Ok(());
                    }
                    SetForegroundWindow(self.hwnd);
                }
            }
            Err(format!("браузер не став переднім; попереду {}", window_text(unsafe { GetForegroundWindow() })))
        }

        fn english(&self, a: &App) -> Check {
            unsafe {
                PostMessageW(self.hwnd, WM_INPUTLANGCHANGEREQUEST, 0, a.en);
                let tid = GetWindowThreadProcessId(self.hwnd, null_mut());
                wait(|| GetKeyboardLayout(tid) as isize == a.en).then_some(()).ok_or_else(|| "браузер не перемкнув розкладку".to_string())
            }
        }

        fn expect(&self, text: &str, password: &str) -> Check {
            let want = format!("«LsE2e|{text}|{password}");
            let ok = || window_text(self.hwnd).starts_with(&want);
            wait(ok);
            ms(400);
            ok().then_some(()).ok_or_else(|| format!("у браузері {}, а мало б бути «{text}» і «{password}»", window_text(self.hwnd)))
        }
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
            f.expect_layout(a.uk)?;
            keys("cdsn ");
            f.expect(0, "привіт світ ")
        }),
        ("англійське слово в українській розкладці: текст і розкладка", |a| {
            let f = a.form("form.exe", a.uk, 0)?;
            keys("hello ");
            f.expect(0, "hello ")?;
            f.expect_layout(a.en)?;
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
        ("вивчені слова не губляться: файл в ANSI, файл зайнятий", |a| {
            use std::os::windows::fs::OpenOptionsExt;
            let file = a.learned_file("learned_uk.txt");
            // Початки слів різні: початок уже вивченого слова програма виправила б сама, без подвійного Shift.
            let learn = |head: &str| {
                let f = a.form("form.exe", a.en, 0)?;
                keys(head);
                double_shift(None);
                keys("wvf hello ");
                f.expect_layout(a.en)
            };
            // Слово, дописане в Блокноті й збережене в «ANSI» (Windows-1251): «мійтермін»
            let ansi = b"\xEC\xB3\xE9\xF2\xE5\xF0\xEC\xB3\xED\r\n";
            std::fs::create_dir_all(file.parent().unwrap()).map_err(|e| e.to_string())?;
            std::fs::write(&file, ansi).map_err(|e| e.to_string())?;
            learn("vxzq")?;
            let has = |w: &str| a.learned().contains(w);
            if !wait(|| has("мчяйцма")) || !has("мійтермін") {
                return Err(format!("після ANSI у файлі: {}", a.learned()));
            }
            // Інша програма тримає файл — писати не можна, але й стерти нічого не можна
            let lock = std::fs::OpenOptions::new().read(true).share_mode(0).open(&file).map_err(|e| e.to_string())?;
            learn("bxzq")?;
            ms(500);
            drop(lock);
            learn("jxzq")?; // заразом записується й відкладене
            (wait(|| has("очяйцма")) && has("ичяйцма") && has("мчяйцма") && has("мійтермін"))
                .then_some(())
                .ok_or_else(|| format!("після зайнятого файлу: {}", a.learned()))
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
        ("«українська + клавіатура США»: набирати можна, перемикати на неї — ні", |a| {
            if !a.installed.contains(&ODD_LAYOUT) {
                println!("         (такої розкладки в системі нема — пропускаю)");
                return Ok(());
            }
            let f = a.form("form.exe", ODD_LAYOUT as i32 as isize, 0)?;
            keys("hello ");
            f.expect(0, "hello ")?;
            f.set_layout(a.uk)?;
            f.click(0)?;
            keys("world ");
            f.expect(0, "hello world ")?;
            f.expect_layout(a.en)
        }),
        ("браузер: текст виправляємо, пароль — ні", |a| {
            let Some(b) = Browser::open(a)? else {
                println!("         (браузера нема — пропускаю)");
                return Ok(());
            };
            b.click(1)?;
            b.english(a)?;
            keys("ghbdsn ");
            b.expect("привіт ", "")?;
            b.click(3)?;
            b.english(a)?;
            keys("ghbdsn");
            tap(VK_TAB);
            b.expect("привіт ", "ghbdsn")
        }),
        ("браузер: пароль із подвійним Shift не запам'ятовуємо", |a| {
            let Some(b) = Browser::open(a)? else {
                println!("         (браузера нема — пропускаю)");
                return Ok(());
            };
            b.click(3)?;
            b.english(a)?;
            keys("qxzj");
            double_shift(None);
            keys("wkv");
            key(LSHIFT, false); // Shift+Tab — назад, у звичайне поле
            tap(VK_TAB);
            key(LSHIFT, true);
            ms(700);
            keys("hello ");
            b.expect("hello ", "йчяоцлм")?;
            ms(500);
            let l = a.learned();
            (!l.contains("йчяоцлм")).then_some(()).ok_or_else(|| format!("у вивчених словах: {l}"))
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

    /// Розкладки, увімкнені в системі.
    fn layouts() -> Vec<u32> {
        let mut l = [null_mut(); 32];
        let n = unsafe { GetKeyboardLayoutList(l.len() as i32, l.as_mut_ptr()) }.max(0) as usize;
        l[..n].iter().map(|h| *h as usize as u32).collect()
    }

    pub fn run(exe: &Path) -> i32 {
        let exe = std::fs::canonicalize(exe).unwrap_or_else(|e| panic!("{}: {e}", exe.display()));
        // `\\?\C:\…` деякі програми не розуміють — прибираємо цей префікс.
        let exe = PathBuf::from(exe.to_string_lossy().trim_start_matches(r"\\?\").to_string());
        unsafe {
            if !FindWindowW(wide("LayoutSwitcherTray").as_ptr(), null()).is_null() {
                eprintln!("layout-switcher уже запущено: вийдіть із нього (меню значка → Вийти) і повторіть");
                return REFUSED;
            }
        }
        let installed = layouts();
        // Молодше слово — мова, старше — клавіатура; «українська + клавіатура США» — не те, що нам треба.
        let find = |lang: u32| installed.iter().find(|&&h| h & 0x3FF == lang && h != ODD_LAYOUT).map(|&h| h as i32 as isize);
        let (Some(en), Some(uk)) = (find(0x09), find(0x22)) else {
            println!("::error::потрібні англійська й українська розкладки, а в системі {installed:08x?}");
            return 1;
        };
        println!("розкладки: en={:08x} uk={:08x}; у системі: {installed:08x?}", en as u32, uk as u32);
        println!("переднє вікно: {}", window_text(unsafe { GetForegroundWindow() }));

        let tmp = std::env::temp_dir().join(format!("ls-e2e-{}", std::process::id()));
        std::fs::create_dir_all(tmp.join("appdata")).expect("тимчасова тека");
        let log = exe.with_file_name("layout-switcher.log");
        let _ = std::fs::remove_file(&log);
        let app = App { exe, log, tmp, en, uk, installed, forms: Default::default() };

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
        failed
    }
}

/// Повний цикл оновлення з локального сервера: завантажити, перевірити, підмінити exe, перезапуститися. Зламане оновлення
/// наступним оновленням уже не виправиш, тож це перевіряємо перед кожним випуском.
///
/// У теці: `layout-switcher.exe` (збірка з `--features update-test`) і `dict`; необов'язково — той самий exe,
/// підписаний трьома тестовими сертифікатами: `a.exe` і `a2.exe` (одна компанія, різні сертифікати), `b.exe` (інша).
#[cfg(windows)]
mod updates {
    use super::wide;
    use layout_switcher::{sha256, textfile};
    use std::io::{Read, Write};
    use std::net::TcpListener;
    use std::path::Path;
    use std::process::Command;
    use std::ptr::null;
    use std::sync::atomic::{AtomicU32, Ordering};
    use std::sync::{Arc, Mutex};
    use std::time::{Duration, Instant};
    use windows_sys::Win32::UI::WindowsAndMessaging::{FindWindowW, PostMessageW, WM_COMMAND};

    /// Пункти меню значка (див. `src/tray.rs`).
    const CHECK: usize = 1030;
    const INSTALL: usize = 1032;

    type Files = Arc<Mutex<Vec<(&'static str, Vec<u8>)>>>;

    fn serve(files: Files) -> u16 {
        let l = TcpListener::bind("127.0.0.1:0").expect("локальний сервер");
        let port = l.local_addr().unwrap().port();
        std::thread::spawn(move || {
            for mut s in l.incoming().flatten() {
                let mut req = Vec::new();
                let mut buf = [0u8; 2048];
                while !req.windows(4).any(|w| w == b"\r\n\r\n") {
                    match s.read(&mut buf) {
                        Ok(n) if n > 0 => req.extend_from_slice(&buf[..n]),
                        _ => break,
                    }
                }
                let path = String::from_utf8_lossy(&req).split(' ').nth(1).unwrap_or("").to_string();
                let body = files.lock().unwrap().iter().find(|(n, _)| path == format!("/{n}")).map(|(_, b)| b.clone());
                let (status, body) = body.map_or(("404 Not Found", Vec::new()), |b| ("200 OK", b));
                let _ = write!(s, "HTTP/1.1 {status}\r\nContent-Length: {}\r\nConnection: close\r\n\r\n", body.len());
                let _ = s.write_all(&body);
            }
        });
        port
    }

    fn wait(secs: u64, done: impl Fn() -> bool) -> bool {
        let t = Instant::now();
        while t.elapsed() < Duration::from_secs(secs) {
            if done() {
                return true;
            }
            std::thread::sleep(Duration::from_millis(100));
        }
        done()
    }

    fn tray() -> *mut core::ffi::c_void {
        unsafe { FindWindowW(wide("LayoutSwitcherTray").as_ptr(), null()) }
    }

    /// Оновити копію `current` до релізу `tag`, у якому лежить `release`. Повертає лог програми.
    fn update(dir: &Path, current: &str, release: &str, tag: &str, port: u16, files: &Files) -> Result<String, String> {
        static N: AtomicU32 = AtomicU32::new(0);
        let n = N.fetch_add(1, Ordering::Relaxed); // щоразу нова тека: попередню копію Windows відпускає не одразу
        let app = std::env::temp_dir().join(format!("ls-e2e-update-{}-{n}", std::process::id()));
        std::fs::create_dir_all(app.join("dict")).map_err(|e| e.to_string())?;
        for f in std::fs::read_dir(dir.join("dict")).map_err(|e| e.to_string())?.flatten() {
            std::fs::copy(f.path(), app.join("dict").join(f.file_name())).map_err(|e| e.to_string())?;
        }
        let exe = app.join("layout-switcher.exe");
        std::fs::copy(dir.join(current), &exe).map_err(|e| format!("{current}: {e}"))?;
        let new = std::fs::read(dir.join(release)).map_err(|e| format!("{release}: {e}"))?;
        let sums = format!("{}  layout-switcher.exe\n", sha256::to_hex(&sha256::digest(&new)));
        let url = format!("http://127.0.0.1:{port}");
        let json = format!(
            r#"{{"tag_name":"{tag}","html_url":"{url}/page","body":"e2e","assets":[{{"name":"layout-switcher.exe","size":{},"browser_download_url":"{url}/layout-switcher.exe"}},{{"name":"SHA256SUMS","size":{},"browser_download_url":"{url}/SHA256SUMS"}}]}}"#,
            new.len(),
            sums.len()
        );
        *files.lock().unwrap() = vec![("latest", json.into_bytes()), ("layout-switcher.exe", new), ("SHA256SUMS", sums.into_bytes())];

        let log = app.join("layout-switcher.log");
        let read = || textfile::read(&log).unwrap_or_default();
        let mut child = Command::new(&exe)
            .args(["--log", "--quiet"])
            .current_dir(&app)
            .env("APPDATA", app.join("appdata"))
            .env("LS_UPDATE_API", format!("{url}/latest"))
            .env("LS_UPDATE_VERSION", "0.0.1")
            .env("LS_UPDATE_AUTOYES", "1")
            .env("LS_UPDATE_DELAY", "3600")
            .spawn()
            .map_err(|e| e.to_string())?;
        let done = || {
            let l = read();
            l.contains("stage=install\tresult=error") || l.matches("\tstart\t").count() > 1 || l.contains("stage=rollback")
        };
        let steps = wait(20, || read().contains("\tstart\t") && !tray().is_null())
            && unsafe { PostMessageW(tray(), WM_COMMAND, CHECK, 0) } != 0
            && wait(20, || read().contains("stage=check\tresult=available"))
            && unsafe { PostMessageW(tray(), WM_COMMAND, INSTALL, 0) } != 0
            && wait(60, done);
        std::thread::sleep(Duration::from_millis(1500));
        let text = read();
        let _ = Command::new(&exe).arg("--exit").status();
        wait(10, || tray().is_null());
        let _ = child.kill(); // вікно з помилкою оновлення лишилося б відкритим
        let _ = child.wait();
        std::thread::sleep(Duration::from_millis(700));
        let leftovers: Vec<String> = std::fs::read_dir(&app)
            .map(|d| d.flatten().map(|f| f.file_name().to_string_lossy().to_string()).filter(|n| n.contains(".exe.")).collect())
            .unwrap_or_default();
        let _ = std::fs::remove_dir_all(&app);
        if !steps {
            return Err(format!("оновлення не дійшло до кінця:\n{text}"));
        }
        Ok(format!("{text}\nleftovers={leftovers:?}\n"))
    }

    pub fn run(dir: &Path) -> i32 {
        let files: Files = Default::default();
        let port = serve(files.clone());
        let v = format!("v{}", env!("CARGO_PKG_VERSION"));
        let (plain, a, a2, b) = ("layout-switcher.exe", "a.exe", "a2.exe", "b.exe");
        // (що перевіряємо, хто працює, що лежить у релізі, тег релізу, що має бути в лозі; None — оновлення пройшло)
        let cases: [(&str, &str, &str, &str, Option<&str>); 6] = [
            ("оновлення без підпису", plain, plain, &v, None),
            ("під новим номером — інша версія", plain, plain, "v9.9.9", Some("всередині файлу")),
            ("оновлення з підписом тієї самої компанії (новий сертифікат)", a, a2, &v, None),
            ("підписана інша версія під новим номером", a, a2, "v9.9.9", Some("всередині файлу")),
            ("підписала інша компанія", a, b, &v, Some("інша компанія")),
            ("нова версія без підпису, а ця підписана", a, plain, &v, Some("не має цифрового підпису")),
        ];
        let mut failed = 0;
        for (name, current, release, tag, refusal) in cases {
            if !dir.join(current).exists() || !dir.join(release).exists() {
                println!("--       {name}: нема {current} або {release} — пропускаю");
                continue;
            }
            let result = update(dir, current, release, tag, port, &files).and_then(|log| {
                let ok = match refusal {
                    None => log.contains("result=restart") && log.matches("\tstart\t").count() == 2 && log.contains("leftovers=[]"),
                    Some(why) => log.contains(why) && !log.contains("result=restart") && log.contains("leftovers=[]"),
                };
                ok.then_some(()).ok_or(log)
            });
            match result {
                Ok(()) => println!("OK       {name}"),
                Err(e) => {
                    failed += 1;
                    println!("::error::{name}\n{}", e.replace('\t', " "));
                }
            }
        }
        failed
    }
}
