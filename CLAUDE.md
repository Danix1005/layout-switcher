# layout-switcher — нотатки для Claude Code

Автоперемикач розкладки EN↔UK для Windows на Rust (трей, низькорівневий хук клавіатури, SendInput). Автор — Bohdan
(GitHub Danix1005), спілкуємось українською. Інтерфейс, коментарі, README, CHANGELOG і коміти — українською.
Докладно: `README.md` (усе про роботу, лог, меню, випуск) і `CHANGELOG.md` (що й чому змінювалось у кожній версії).

## Будова
- `src/detect.rs` — детектор (словники en/uk, `uk_forms.fst`, явні слова: ІТ, імена, особисті, вивчені; `early_fix` —
  виправлення посеред слова). `src/engine.rs` — стан набору й рішення. `src/keymap.rs`, `src/win.rs` — розкладки
  (мова визначається за символом клавіші F через `ToUnicodeEx`, запасний шлях — за ідентифікатором мови).
- `src/learned.rs` + `src/learnfile.rs` — вивчені слова (`%APPDATA%\layout-switcher\learned_*.txt`, забування через 90 днів).
- `src/logger.rs` — діагностичний лог (`--log`, `--log-words`), ротація, вікно слів 7 днів. `src/privacy.rs` — що не писати.
- `src/update.rs`, `src/updater.rs` — оновлення з GitHub Releases (`releases/latest`, SHA256SUMS, відкат);
  `src/signature.rs` — підпис нової версії (WinVerifyTrust; та сама компанія, що підписала копію, яка працює).
- `dict/` — словники; `en_it.txt` і `en_names.txt` вшиті в exe (`include_str!`). Нові терміни перевіряти
  `cargo run --release --example terms -- файл.txt` і `--example audit` (не має псувати правильно набрані укр. слова).
- `examples/` — `replay` (прогнати записаний лог через поточний детектор), `simulate`, `simulate_early`, `audit*`.

## Збірка й тести (Windows)
- `cargo build --release`, `cargo test --release --lib` (139 тестів). Потрібні Rust (rustup) і MSVC Build Tools.
- CI (`.github/workflows/ci.yml`) і реліз збираються на Ubuntu під `x86_64-pc-windows-gnu`.
- Урок 0.9.6: зміни у визначенні розкладок перевіряти на справжній Windows і завжди лишати запасний шлях —
  0.9.6 після оновлення не запускалась (виправлено в 0.9.7 разом з автоматичним відкатом оновлення).

## Випуск
1. Підняти `version` у `Cargo.toml` (і `Cargo.lock`), додати `## X.Y.Z` у `CHANGELOG.md` (текст стане описом релізу;
   `[full-package]`, якщо змінились великі словники), оновити версію в README й `package/ЧИТАЙ.txt`.
2. Пуш у `main` → `release.yml` збирає й викладає **чернетку** `vX.Y.Z` (програма чернеток не бачить). Пуш без зміни
   версії нічого не випускає. Теги вручну не пушити — тег створює публікація.
3. Підпис і публікація: `powershell -ExecutionPolicy Bypass -File tools\sign-release.ps1` (`-DryRun` — підписати лише
   локальну копію). Сертифікат DigiCert на токені SafeNet eToken; **PIN вводить тільки Bohdan у вікні SafeNet** — ніколи
   не просити й не набирати його. Токен може бути в іншому ПК (RDP зі «Смарт-картками»). Готовність ПК —
   `tools\check-sign-env.ps1` (звіт `tools\sign-check.txt`), протокол підпису — `tools\sign-release.log`.
   Фоновий `tools\sign-watch.ps1` (ставить `tools\install-sign-watch.ps1`) сам пропонує підписати нову чернетку.
   Скрипт сам перевіряє походження чернетки (`gh attestation verify`) і те, що підписана програма визнає свій підпис.
   Без підпису не публікувати: копії від 0.9.10 такий реліз не поставлять.
4. Після публікації перевірити: `releases/latest` = нова версія, `SHA256SUMS` збігаються, exe підписаний.

## PowerShell-скрипти (`tools\*.ps1`)
- Мають працювати у Windows PowerShell 5.1: файл UTF-8 **з BOM** і CRLF (інакше кирилиця ламається), у аргументах
  зовнішніх програм (`gh --jq`) без подвійних лапок, stderr зовнішніх програм не перехоплювати при
  `$ErrorActionPreference = "Stop"`.

## Логи й приватність
- Лог із `--log-words` може містити паролі, імена й листування. Аналізувати можна, але слова, імена й інші особисті
  дані з логів не переносити в код, словники, README, CHANGELOG чи коміти (репозиторій публічний).
