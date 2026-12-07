//! Date/time and duration parsing helpers shared by the script runtime and the crawler.

use chrono::{DateTime, Duration, NaiveDate, NaiveDateTime, TimeZone, Utc};

pub fn now() -> DateTime<Utc> {
    Utc::now()
}

pub fn fmt(dt: DateTime<Utc>) -> String {
    dt.to_rfc3339_opts(chrono::SecondsFormat::Secs, true)
}

pub fn now_str() -> String {
    fmt(now())
}

pub fn from_unix(secs: i64) -> Option<DateTime<Utc>> {
    // treat very large numbers as milliseconds
    if secs.abs() > 100_000_000_000 {
        Utc.timestamp_millis_opt(secs).single()
    } else {
        Utc.timestamp_opt(secs, 0).single()
    }
}

const NAIVE_DT_FORMATS: &[&str] = &[
    "%Y-%m-%d %H:%M:%S",
    "%Y-%m-%dT%H:%M:%S",
    "%Y-%m-%d %H:%M",
    "%Y-%m-%dT%H:%M",
    "%Y/%m/%d %H:%M:%S",
    "%Y/%m/%d %H:%M",
    "%d.%m.%Y %H:%M:%S",
    "%d.%m.%Y %H:%M",
    "%Y-%m-%d %H:%M:%S%.f",
    "%Y-%m-%dT%H:%M:%S%.f",
];

const NAIVE_DATE_FORMATS: &[&str] = &[
    "%Y-%m-%d",
    "%Y/%m/%d",
    "%d.%m.%Y",
    "%d/%m/%Y",
    "%B %d, %Y",
    "%b %d, %Y",
    "%d %B %Y",
    "%d %b %Y",
];

/// Parse a date/time in many common formats (RFC 3339, RFC 2822, ISO-like,
/// unix timestamps, relative expressions like "3 days ago").
pub fn parse_any(s: &str) -> Option<DateTime<Utc>> {
    let s = s.trim();
    if s.is_empty() {
        return None;
    }
    if let Ok(dt) = DateTime::parse_from_rfc3339(s) {
        return Some(dt.with_timezone(&Utc));
    }
    if let Ok(dt) = DateTime::parse_from_rfc2822(s) {
        return Some(dt.with_timezone(&Utc));
    }
    for f in [
        "%Y-%m-%dT%H:%M:%S%z",
        "%Y-%m-%d %H:%M:%S%z",
        "%Y-%m-%dT%H:%M:%S%.f%z",
        "%Y-%m-%d %H:%M:%S %z",
    ] {
        if let Ok(dt) = DateTime::parse_from_str(s, f) {
            return Some(dt.with_timezone(&Utc));
        }
    }
    for f in NAIVE_DT_FORMATS {
        if let Ok(dt) = NaiveDateTime::parse_from_str(s, f) {
            return Some(Utc.from_utc_datetime(&dt));
        }
    }
    for f in NAIVE_DATE_FORMATS {
        if let Ok(d) = NaiveDate::parse_from_str(s, f) {
            return Some(Utc.from_utc_datetime(&d.and_hms_opt(0, 0, 0)?));
        }
    }
    if let Ok(n) = s.parse::<i64>() {
        return from_unix(n);
    }
    parse_relative(s).or_else(|| parse_human(s))
}

/// Natural language dates via the `human-date-parser` crate, e.g. "last friday at 19:45",
/// "in 3 days", "15 days ago", "yesterday", "2022-11-07 13:25:30". Interpreted as UTC.
/// A bare date becomes midnight, a bare time means today.
pub fn parse_human(s: &str) -> Option<DateTime<Utc>> {
    use human_date_parser::ParseResult;
    let now = now().naive_utc();
    let naive = match human_date_parser::from_human_time(s.trim(), now).ok()? {
        ParseResult::DateTime(dt) => dt,
        ParseResult::Date(d) => d.and_hms_opt(0, 0, 0)?,
        ParseResult::Time(t) => now.date().and_time(t),
    };
    Some(Utc.from_utc_datetime(&naive))
}

/// Parse a chrono format string; naive values are interpreted as UTC.
pub fn parse_with_format(s: &str, format: &str) -> Option<DateTime<Utc>> {
    if let Ok(dt) = DateTime::parse_from_str(s, format) {
        return Some(dt.with_timezone(&Utc));
    }
    if let Ok(dt) = NaiveDateTime::parse_from_str(s, format) {
        return Some(Utc.from_utc_datetime(&dt));
    }
    if let Ok(d) = NaiveDate::parse_from_str(s, format) {
        return Some(Utc.from_utc_datetime(&d.and_hms_opt(0, 0, 0)?));
    }
    None
}

/// Parses relative expressions like "5 minutes ago", "an hour ago",
/// "yesterday", "2 weeks ago", "3d", "1 year ago".
pub fn parse_relative(s: &str) -> Option<DateTime<Utc>> {
    let lower = s.trim().to_lowercase();
    let now = now();
    match lower.as_str() {
        "now" | "just now" | "today" => return Some(now),
        "yesterday" => return Some(now - Duration::days(1)),
        _ => {}
    }
    let re = regex::Regex::new(
        r"^(?:(\d+)|an?|one)\s*(s|sec|secs|seconds?|m|min|mins|minutes?|h|hr|hrs|hours?|d|days?|w|wk|weeks?|mo|months?|y|yr|years?)\b(?:\s+ago)?$",
    )
    .ok()?;
    let caps = re.captures(&lower)?;
    let n: i64 = caps.get(1).map(|m| m.as_str().parse().unwrap_or(1)).unwrap_or(1);
    let unit = caps.get(2)?.as_str();
    let d = match unit {
        u if u.starts_with("mo") => Duration::days(30 * n),
        u if u.starts_with('s') => Duration::seconds(n),
        u if u.starts_with('m') => Duration::minutes(n),
        u if u.starts_with('h') => Duration::hours(n),
        u if u.starts_with('d') => Duration::days(n),
        u if u.starts_with('w') => Duration::weeks(n),
        u if u.starts_with('y') => Duration::days(365 * n),
        _ => return None,
    };
    Some(now - d)
}

/// Parse a duration into seconds: "1:02:03", "12:34", "PT1H2M3S", "1h 2m 3s", "90".
pub fn parse_duration(s: &str) -> Option<i64> {
    let s = s.trim();
    if s.is_empty() {
        return None;
    }
    if let Ok(n) = s.parse::<f64>() {
        return Some(n.round() as i64);
    }
    if s.contains(':') {
        let mut total: i64 = 0;
        for part in s.split(':') {
            total = total * 60 + part.trim().parse::<i64>().ok()?;
        }
        return Some(total);
    }
    let upper = s.to_uppercase();
    if let Some(rest) = upper.strip_prefix('P') {
        let re = regex::Regex::new(r"^(?:(\d+)D)?T?(?:(\d+)H)?(?:(\d+)M)?(?:(\d+(?:\.\d+)?)S)?$").ok()?;
        let c = re.captures(rest)?;
        let g = |i: usize| c.get(i).and_then(|m| m.as_str().parse::<f64>().ok()).unwrap_or(0.0);
        return Some((g(1) * 86400.0 + g(2) * 3600.0 + g(3) * 60.0 + g(4)).round() as i64);
    }
    let re = regex::Regex::new(r"(?i)(\d+)\s*(h|hours?|hrs?|m|mins?|minutes?|s|secs?|seconds?)").ok()?;
    let mut total = 0i64;
    let mut matched = false;
    for c in re.captures_iter(s) {
        matched = true;
        let n: i64 = c[1].parse().ok()?;
        let unit = c[2].to_lowercase();
        total += match unit.chars().next()? {
            'h' => n * 3600,
            'm' => n * 60,
            _ => n,
        };
    }
    matched.then_some(total)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn durations() {
        assert_eq!(parse_duration("1:02:03"), Some(3723));
        assert_eq!(parse_duration("12:34"), Some(754));
        assert_eq!(parse_duration("PT1H2M3S"), Some(3723));
        assert_eq!(parse_duration("PT45S"), Some(45));
        assert_eq!(parse_duration("1h 2m"), Some(3720));
        assert_eq!(parse_duration("90"), Some(90));
        assert_eq!(parse_duration("abc"), None);
    }

    #[test]
    fn dates() {
        assert_eq!(
            fmt(parse_any("2024-01-02T03:04:05+01:00").unwrap()),
            "2024-01-02T02:04:05Z"
        );
        assert_eq!(
            fmt(parse_any("Tue, 1 Jul 2003 10:52:37 +0200").unwrap()),
            "2003-07-01T08:52:37Z"
        );
        assert_eq!(fmt(parse_any("2024-05-06").unwrap()), "2024-05-06T00:00:00Z");
        assert_eq!(fmt(parse_any("1700000000").unwrap()), "2023-11-14T22:13:20Z");
        let rel = parse_any("3 days ago").unwrap();
        assert!((now() - rel).num_days() == 3);
        assert!(parse_any("an hour ago").is_some());
        assert!(parse_any("whenever").is_none());
        let fri = parse_any("last friday at 19:45").unwrap();
        assert_eq!(fri.format("%a %H:%M").to_string(), "Fri 19:45");
        assert!(fri < now() && (now() - fri).num_days() <= 7);
        let in3 = (parse_human("in 3 days").unwrap() - now()).num_hours();
        assert!((71..=72).contains(&in3), "{in3}");
        assert!(parse_human("not a date at all").is_none());
    }
}
