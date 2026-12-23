//! Текстові файли, які людина може правити в Блокноті: вивчені слова, списки застосунків, свої словники.
//!
//! Самі ми пишемо в UTF-8, але Блокнот міг зберегти файл в «ANSI» (в українській Windows — Windows-1251) або в
//! UTF-16. Такий файл треба прочитати, а не вважати порожнім: наступний запис стер би все, що в ньому було.

use std::io;
use std::path::Path;

/// Прочитати файл. Помилка — лише коли його нема або він зараз недоступний (наприклад, зайнятий іншою програмою).
pub fn read(path: &Path) -> io::Result<String> {
    std::fs::read(path).map(decode)
}

/// Записати файл цілком: спершу в тимчасовий поруч, потім — на місце, щоб збій посеред запису не лишив огризка.
pub fn write(path: &Path, text: &str) -> io::Result<()> {
    if let Some(dir) = path.parent() {
        std::fs::create_dir_all(dir)?;
    }
    let mut tmp = path.as_os_str().to_owned();
    tmp.push(".tmp");
    let done = std::fs::write(&tmp, text).and_then(|()| std::fs::rename(&tmp, path));
    if done.is_err() {
        let _ = std::fs::remove_file(&tmp);
    }
    done
}

/// Байти файлу -> текст: UTF-8 (з позначкою BOM чи без), UTF-16 з BOM, інакше Windows-1251.
pub fn decode(bytes: Vec<u8>) -> String {
    match bytes.as_slice() {
        [0xEF, 0xBB, 0xBF, rest @ ..] => String::from_utf8_lossy(rest).into_owned(),
        [0xFF, 0xFE, rest @ ..] => utf16(rest, u16::from_le_bytes),
        [0xFE, 0xFF, rest @ ..] => utf16(rest, u16::from_be_bytes),
        _ => String::from_utf8(bytes).unwrap_or_else(|e| e.as_bytes().iter().map(|&b| cp1251(b)).collect()),
    }
}

fn utf16(bytes: &[u8], unit: fn([u8; 2]) -> u16) -> String {
    let units: Vec<u16> = bytes.chunks_exact(2).map(|p| unit([p[0], p[1]])).collect();
    String::from_utf16_lossy(&units)
}

/// Символ Windows-1251. Розписано те, що трапляється у словах і коментарях, решта — «невідомий символ».
fn cp1251(b: u8) -> char {
    match b {
        0x00..=0x7F => b as char,
        0xC0..=0xFF => char::from_u32(0x410 + u32::from(b - 0xC0)).unwrap_or('\u{FFFD}'),
        0xA5 => 'Ґ',
        0xB4 => 'ґ',
        0xAA => 'Є',
        0xBA => 'є',
        0xB2 => 'І',
        0xB3 => 'і',
        0xAF => 'Ї',
        0xBF => 'ї',
        0xA8 => 'Ё',
        0xB8 => 'ё',
        0x92 => '’',
        0xB9 => '№',
        0xAB => '«',
        0xBB => '»',
        0x85 => '…',
        0x96 => '–',
        0x97 => '—',
        0xA0 => ' ',
        _ => '\u{FFFD}',
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const TEXT: &str = "# Мої слова\r\nVRX\t2026-12-16\r\nҐанок їжа єнот і ’\r\n";

    #[test]
    fn notepad_encodings_give_the_same_text() {
        let utf8 = TEXT.as_bytes().to_vec();
        let bom = [&[0xEF, 0xBB, 0xBF], TEXT.as_bytes()].concat();
        let le: Vec<u8> = [0xFF, 0xFE].into_iter().chain(TEXT.encode_utf16().flat_map(u16::to_le_bytes)).collect();
        let be: Vec<u8> = [0xFE, 0xFF].into_iter().chain(TEXT.encode_utf16().flat_map(u16::to_be_bytes)).collect();
        let ansi: Vec<u8> = TEXT.chars().map(|c| (0..=255u8).find(|&b| cp1251(b) == c).expect("є в Windows-1251")).collect();
        for (name, bytes) in [("utf-8", utf8), ("utf-8 з BOM", bom), ("utf-16le", le), ("utf-16be", be), ("windows-1251", ansi)] {
            assert_eq!(decode(bytes), TEXT, "{name}");
        }
    }

    #[test]
    fn odd_bytes_do_not_panic() {
        assert_eq!(decode(Vec::new()), "");
        assert_eq!(decode(vec![0xFF, 0xFE]), "");
        assert_eq!(decode(vec![0xFF, 0xFE, 0x41, 0x00, 0x42]), "A"); // непарний хвіст відкидаємо
        for b in 0..=255u8 {
            decode(vec![b, 0x98, b]);
        }
    }

    #[test]
    fn write_replaces_the_file_and_leaves_nothing_behind() {
        let dir = std::env::temp_dir().join(format!("ls-textfile-{}", std::process::id()));
        let path = dir.join("learned_en.txt");
        write(&path, "one\n").unwrap();
        write(&path, "two\n").unwrap();
        assert_eq!(read(&path).unwrap(), "two\n");
        assert_eq!(std::fs::read_dir(&dir).unwrap().count(), 1);
        std::fs::remove_dir_all(&dir).unwrap();
        assert_eq!(read(&path).unwrap_err().kind(), io::ErrorKind::NotFound);
    }
}
