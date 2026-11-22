//! A card's metadata: `<!-- key: value -->` lines among its last lines, beside its
//! tags. Markdown viewers hide them, and they don't count toward the card's id.
//!
//! amgi writes `added`, when it created the card, as `2026-11-13T20:41:12+05:00`.

/// When amgi created the card, as `format_time` writes it.
pub const ADDED: &str = "added";

/// The key and value of a metadata line, such as `<!-- added: 2026-11-13 -->`. Keys
/// are lowercase letters, digits, `-` and `_`.
pub fn line(line: &str) -> Option<(String, String)> {
    let inner = line.trim().strip_prefix("<!--")?.strip_suffix("-->")?;
    let (key, value) = inner.split_once(':')?;
    let (key, value) = (key.trim(), value.trim());
    let key_ok = !key.is_empty() && key.chars().all(|c| c.is_ascii_lowercase() || c.is_ascii_digit() || c == '-' || c == '_');
    (key_ok && !value.is_empty() && !value.contains("--")).then(|| (key.to_string(), value.to_string()))
}

/// `key` and `value` as a metadata line, without a newline.
pub fn write(key: &str, value: &str) -> String {
    format!("<!-- {key}: {value} -->")
}

/// Unix seconds as local time `offset` seconds east of UTC, such as
/// `2026-11-13T20:41:12+05:00`.
pub fn format_time(secs: i64, offset: i64) -> String {
    let local = secs + offset;
    let (y, m, d) = civil(local.div_euclid(86_400));
    let t = local.rem_euclid(86_400);
    let zone = if offset == 0 {
        "Z".to_string()
    } else {
        let sign = if offset < 0 { '-' } else { '+' };
        format!("{sign}{:02}:{:02}", offset.abs() / 3600, offset.abs() % 3600 / 60)
    };
    format!("{y:04}-{m:02}-{d:02}T{:02}:{:02}:{:02}{zone}", t / 3600, t % 3600 / 60, t % 60)
}

/// Unix seconds from `2026-11-13`, `2026-11-13T20:41`, or either with seconds and a
/// zone, `Z` or `+05:00`. Without a zone, the time is taken as UTC.
pub fn parse_time(s: &str) -> Option<i64> {
    let s = s.trim();
    let (date, time) = s.split_once(['T', ' ']).unwrap_or((s, ""));
    let mut parts = date.splitn(3, '-').map(|p| p.parse::<i64>().ok());
    let (y, m, d) = (parts.next()??, parts.next()??, parts.next()??);
    if date.len() != 10 || !(1..=12).contains(&m) || !(1..=31).contains(&d) {
        return None;
    }
    let (clock, offset) = match time.find(['Z', '+', '-']) {
        Some(at) => (&time[..at], zone(&time[at..])?),
        None => (time, 0),
    };
    let mut secs = 0;
    if !clock.is_empty() {
        let fields: Vec<i64> = clock.split(':').map(|p| p.parse().ok()).collect::<Option<_>>()?;
        let [h, min, sec] = match fields[..] {
            [h, min] => [h, min, 0],
            [h, min, sec] => [h, min, sec],
            _ => return None,
        };
        if h > 23 || min > 59 || sec > 60 {
            return None;
        }
        secs = h * 3600 + min * 60 + sec;
    }
    Some(days(y, m, d) * 86_400 + secs - offset)
}

/// Seconds east of UTC from `Z`, `+05:00` or `-0330`.
fn zone(s: &str) -> Option<i64> {
    if s == "Z" {
        return Some(0);
    }
    let sign = if s.starts_with('-') { -1 } else { 1 };
    let digits: String = s[1..].chars().filter(|c| *c != ':').collect();
    if digits.len() != 4 || !digits.chars().all(|c| c.is_ascii_digit()) {
        return None;
    }
    let (h, m): (i64, i64) = (digits[..2].parse().ok()?, digits[2..].parse().ok()?);
    Some(sign * (h * 3600 + m * 60))
}

/// Days since 1970-01-01 of a date, from Howard Hinnant's `days_from_civil`.
fn days(y: i64, m: i64, d: i64) -> i64 {
    let y = if m <= 2 { y - 1 } else { y };
    let era = y.div_euclid(400);
    let yoe = y - era * 400;
    let doy = (153 * (if m > 2 { m - 3 } else { m + 9 }) + 2) / 5 + d - 1;
    let doe = yoe * 365 + yoe / 4 - yoe / 100 + doy;
    era * 146_097 + doe - 719_468
}

/// The date of a day since 1970-01-01, from Howard Hinnant's `civil_from_days`.
fn civil(z: i64) -> (i64, i64, i64) {
    let z = z + 719_468;
    let era = z.div_euclid(146_097);
    let doe = z - era * 146_097;
    let yoe = (doe - doe / 1460 + doe / 36_524 - doe / 146_096) / 365;
    let doy = doe - (365 * yoe + yoe / 4 - yoe / 100);
    let mp = (5 * doy + 2) / 153;
    let d = doy - (153 * mp + 2) / 5 + 1;
    let m = if mp < 10 { mp + 3 } else { mp - 9 };
    (if m <= 2 { yoe + era * 400 + 1 } else { yoe + era * 400 }, m, d)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn lines() {
        assert_eq!(line("<!-- added: 2026-11-13 -->"), Some(("added".into(), "2026-11-13".into())));
        assert_eq!(line("  <!--source:yomitan-->  "), Some(("source".into(), "yomitan".into())));
        assert_eq!(line("<!-- a comment -->"), None);
        assert_eq!(line("<!-- Added: x -->"), None);
        assert_eq!(line("<!-- added: -->"), None);
        assert_eq!(line("<!-- added: x --> more"), None);
        assert_eq!(line(&write("added", "x")), Some(("added".into(), "x".into())));
    }

    #[test]
    fn times_round_trip() {
        let t = 1_794_588_072; // 2026-11-13T16:41:12Z
        assert_eq!(format_time(t, 0), "2026-11-13T16:41:12Z");
        assert_eq!(format_time(t, 5 * 3600), "2026-11-13T21:41:12+05:00");
        assert_eq!(format_time(t, -(3 * 3600 + 1800)), "2026-11-13T13:11:12-03:30");
        for offset in [0, 5 * 3600, -(3 * 3600 + 1800)] {
            assert_eq!(parse_time(&format_time(t, offset)), Some(t));
        }
        assert_eq!(format_time(0, 0), "1970-01-01T00:00:00Z");
        assert_eq!(parse_time("2024-02-29"), Some(1_709_164_800));
        assert_eq!(parse_time("2026-11-13 16:41"), Some(t - 12));
        assert_eq!(parse_time("2026-13-01"), None);
        assert_eq!(parse_time("yesterday"), None);
        assert_eq!(parse_time("2026-11-13T25:00"), None);
    }
}
