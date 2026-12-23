//! Формат файлів вивчених слів (`learned_en.txt`, `learned_uk.txt`) і злиття того, що в пам'яті, з тим, що
//! користувач міг змінити у файлі вручну. Без Windows — тестується на будь-якій ОС; файли читає й пише
//! програма (`learned.rs`).
//!
//! Рядок: `слово<TAB>2026-12-16` — дата, коли слово востаннє знадобилося. Старий формат — лише `слово`.

use std::collections::HashSet;

/// Ключ слова: малими, без розділових знаків по краях (`VRX` / `vrx,` -> `vrx`).
pub fn key_of(word: &str) -> String {
    word.trim_matches(|c: char| !c.is_alphanumeric()).to_lowercase()
}

/// Рядок файлу: `слово` або `слово<TAB>2026-12-16` (дата — день від 1970-01-01). Коментарі й порожні — `None`.
pub fn parse_line(line: &str) -> Option<(String, Option<i64>)> {
    let line = line.trim();
    if line.is_empty() || line.starts_with('#') {
        return None;
    }
    let mut parts = line.split('\t');
    let word = parts.next()?.trim().to_string();
    let used = parts.next().and_then(|d| parse_date(d.trim()));
    (!word.is_empty()).then_some((word, used))
}

/// Запис у пам'яті: ключ, слово як вивчили, день останнього вживання.
pub struct Remembered<'a> {
    pub key: &'a str,
    pub word: &'a str,
    pub used: i64,
}

/// Що записати у файл: слова з пам'яті, яких користувач не видалив з файлу (або вивчені в цьому запуску —
/// `fresh`), і слова, які він дописав у файл сам. Повертає (рядки файлу, ключі, які треба забути й у пам'яті).
/// `forgotten`: слова, які програма сама забула (давно не вживались) — їх з файлу прибираємо.
/// `file_exists`: файл є. Якщо його видалили зовсім — з пам'яті лишаються тільки щойно вивчені.
pub fn merge(
    memory: &[Remembered],
    fresh: &HashSet<String>,
    forgotten: &HashSet<String>,
    disk: &[(String, Option<i64>)],
    file_exists: bool,
    today: i64,
) -> (Vec<(String, i64)>, Vec<String>) {
    let disk_keys: HashSet<String> = disk.iter().map(|(w, _)| key_of(w)).collect();
    let mut lines = Vec::new();
    let mut dropped = Vec::new();
    for m in memory {
        if (file_exists && disk_keys.contains(m.key)) || fresh.contains(m.key) {
            lines.push((m.word.to_string(), m.used));
        } else {
            dropped.push(m.key.to_string());
        }
    }
    let mem_keys: HashSet<&str> = memory.iter().map(|m| m.key).collect();
    for (w, used) in disk {
        if !mem_keys.contains(key_of(w).as_str()) && !forgotten.contains(&key_of(w)) {
            lines.push((w.clone(), used.unwrap_or(today))); // дописане вручну
        }
    }
    lines.sort_by_key(|(w, _)| key_of(w));
    lines.dedup_by_key(|(w, _)| key_of(w));
    (lines, dropped)
}

// ── дати без зовнішніх бібліотек (алгоритм Говарда Хіннанта, григоріанський календар) ──

/// День від 1970-01-01 -> `2026-12-16`.
pub fn format_date(day: i64) -> String {
    let z = day + 719_468;
    let era = z.div_euclid(146_097);
    let doe = z.rem_euclid(146_097);
    let yoe = (doe - doe / 1460 + doe / 36_524 - doe / 146_096) / 365;
    let doy = doe - (365 * yoe + yoe / 4 - yoe / 100);
    let mp = (5 * doy + 2) / 153;
    let d = doy - (153 * mp + 2) / 5 + 1;
    let m = if mp < 10 { mp + 3 } else { mp - 9 };
    let y = yoe + era * 400 + i64::from(m <= 2);
    format!("{y:04}-{m:02}-{d:02}")
}

/// `2026-12-16` -> день від 1970-01-01.
pub fn parse_date(s: &str) -> Option<i64> {
    let mut it = s.splitn(3, '-');
    let y: i64 = it.next()?.parse().ok()?;
    let m: i64 = it.next()?.parse().ok()?;
    let d: i64 = it.next()?.parse().ok()?;
    if !(0..=9999).contains(&y) || !(1..=12).contains(&m) || !(1..=31).contains(&d) {
        return None;
    }
    let y = if m <= 2 { y - 1 } else { y };
    let era = y.div_euclid(400);
    let yoe = y.rem_euclid(400);
    let mp = if m > 2 { m - 3 } else { m + 9 };
    let doy = (153 * mp + 2) / 5 + d - 1;
    let doe = yoe * 365 + yoe / 4 - yoe / 100 + doy;
    Some(era * 146_097 + doe - 719_468)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn dates_round_trip() {
        assert_eq!(format_date(0), "1970-01-01");
        assert_eq!(parse_date("2026-12-16"), Some(20_803));
        assert_eq!(format_date(20_803), "2026-12-16");
        for day in [0, 59, 60, 11_016, 20_803, 30_000] {
            assert_eq!(parse_date(&format_date(day)), Some(day));
        }
        assert_eq!(parse_date("2026-13-01"), None);
        assert_eq!(parse_date("вчора"), None);
    }

    #[test]
    fn lines_with_and_without_dates() {
        assert_eq!(parse_line("VRX\t2026-12-16"), Some(("VRX".into(), Some(20_803))));
        assert_eq!(parse_line("qwen"), Some(("qwen".into(), None)));
        assert_eq!(parse_line("# коментар"), None);
        assert_eq!(parse_line("   "), None);
        assert_eq!(key_of("VRX,"), "vrx");
    }

    #[test]
    fn manual_edits_of_the_file_win() {
        let mem = [
            Remembered { key: "vrx", word: "VRX", used: 100 },
            Remembered { key: "worck", word: "worck", used: 90 }, // користувач видалив з файлу
            Remembered { key: "qwen", word: "qwen", used: 101 },  // щойно вивчене, у файлі ще нема
        ];
        let fresh: HashSet<String> = ["qwen".to_string()].into();
        let disk = vec![("VRX".to_string(), Some(80)), ("ollama".to_string(), None)]; // ollama дописав сам
        let (lines, dropped) = merge(&mem, &fresh, &HashSet::new(), &disk, true, 200);
        assert_eq!(lines, vec![("ollama".into(), 200), ("qwen".into(), 101), ("VRX".into(), 100)]);
        assert_eq!(dropped, vec!["worck".to_string()]);
        // файл видалили зовсім — лишаються лише щойно вивчені
        let (lines, dropped) = merge(&mem, &fresh, &HashSet::new(), &[], false, 200);
        assert_eq!(lines, vec![("qwen".into(), 101)]);
        assert_eq!(dropped.len(), 2);
        // забуте програмою (давно не вживалось) — з файлу теж геть
        let forgotten: HashSet<String> = ["ollama".to_string()].into();
        let (lines, _) = merge(&mem, &fresh, &forgotten, &disk, true, 200);
        assert_eq!(lines, vec![("qwen".into(), 101), ("VRX".into(), 100)]);
    }
}
