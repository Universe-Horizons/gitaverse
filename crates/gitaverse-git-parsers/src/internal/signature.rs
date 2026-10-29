//! Date and signature helpers of the log parsers. Port of `internal/signature.ts`.

use gitaverse_domain::Signature;

/// True when `text` is 1 to 15 ASCII digits (`^\d{1,15}$`).
fn is_digits(text: &str) -> bool {
    (1..=15).contains(&text.len()) && text.bytes().all(|b| b.is_ascii_digit())
}

/// Parses non-negative Unix seconds; `None` unless the text is 1 to 15 digits.
pub(crate) fn parse_unix_seconds(text: &str) -> Option<i64> {
    if !is_digits(text) {
        return None;
    }
    text.parse().ok()
}

/// `+`/`-`, hours and minutes as minutes east of UTC.
fn offset(sign: u8, hh: &[u8], mm: &[u8]) -> Option<i32> {
    let two = |d: &[u8]| -> Option<i32> {
        match d {
            [a, b] if a.is_ascii_digit() && b.is_ascii_digit() => {
                Some(i32::from(a - b'0') * 10 + i32::from(b - b'0'))
            }
            _ => None,
        }
    };
    let minutes = two(hh)? * 60 + two(mm)?;
    match sign {
        b'+' => Some(minutes),
        b'-' => Some(-minutes),
        _ => None,
    }
}

/// UTC offset in minutes of a strict ISO 8601 date (`%aI`: `2024-01-02T03:04:05+01:30`): the
/// text ends with `±hh:mm`, `±hhmm` or `Z` (the TS pattern `(?:([+-])(\d{2}):?(\d{2})|Z)$`).
pub(crate) fn parse_iso_offset(iso: &str) -> Option<i32> {
    let b = iso.as_bytes();
    let n = b.len();
    // The leftmost match wins: `±hh:mm` (6 bytes) starts before `±hhmm` (5) and `Z` (1).
    if n >= 6
        && b.get(n - 3) == Some(&b':')
        && let (Some(&sign), Some(hh), Some(mm)) =
            (b.get(n - 6), b.get(n - 5..n - 3), b.get(n - 2..))
        && let Some(v) = offset(sign, hh, mm)
    {
        return Some(v);
    }
    if n >= 5
        && let (Some(&sign), Some(hh), Some(mm)) =
            (b.get(n - 5), b.get(n - 4..n - 2), b.get(n - 2..))
        && let Some(v) = offset(sign, hh, mm)
    {
        return Some(v);
    }
    if iso.ends_with('Z') {
        return Some(0);
    }
    None
}

/// A raw git date (`%(taggerdate:raw)`: `1700000000 +0130`) as Unix seconds and offset minutes.
pub(crate) fn parse_raw_date(text: &str) -> Option<(i64, i32)> {
    let (time, zone) = text.split_once(' ')?;
    let time = parse_unix_seconds(time)?;
    let z = zone.as_bytes();
    if z.len() != 5 {
        return None;
    }
    let minutes = offset(*z.first()?, z.get(1..3)?, z.get(3..5)?)?;
    Some((time, minutes))
}

/// Builds a signature from separately formatted fields; `None` when a date part is invalid.
pub(crate) fn make_signature(
    name: &str,
    email: &str,
    unix_seconds: &str,
    iso: &str,
) -> Option<Signature> {
    let time = parse_unix_seconds(unix_seconds)?;
    let offset_minutes = parse_iso_offset(iso)?;
    Some(Signature {
        name: name.to_owned(),
        email: email.to_owned(),
        time,
        offset_minutes,
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn parses_unix_seconds() {
        assert_eq!(parse_unix_seconds("0"), Some(0));
        assert_eq!(parse_unix_seconds("1700000000"), Some(1_700_000_000));
        assert_eq!(parse_unix_seconds(""), None);
        assert_eq!(parse_unix_seconds("-1"), None);
        assert_eq!(parse_unix_seconds("1.5"), None);
    }

    #[test]
    fn reads_the_offset_of_strict_iso_dates() {
        assert_eq!(parse_iso_offset("2024-01-02T03:04:05+01:30"), Some(90));
        assert_eq!(parse_iso_offset("2024-01-02T03:04:05-05:00"), Some(-300));
        assert_eq!(parse_iso_offset("2024-01-02T03:04:05+0130"), Some(90));
        assert_eq!(parse_iso_offset("2024-01-02T03:04:05Z"), Some(0));
        assert_eq!(parse_iso_offset("2024-01-02T03:04:05"), None);
        assert_eq!(parse_iso_offset(""), None);
    }

    #[test]
    fn parses_raw_dates() {
        assert_eq!(
            parse_raw_date("1700000000 +0130"),
            Some((1_700_000_000, 90))
        );
        assert_eq!(parse_raw_date("5 -1200"), Some((5, -720)));
        assert_eq!(parse_raw_date("1700000000"), None);
        assert_eq!(parse_raw_date("x +0000"), None);
        assert_eq!(parse_raw_date("5 +01x0"), None);
    }

    #[test]
    fn make_signature_combines_the_parts_or_returns_undefined() {
        assert_eq!(
            make_signature("A", "a@x", "10", "1970-01-01T00:00:10-02:00"),
            Some(Signature {
                name: "A".into(),
                email: "a@x".into(),
                time: 10,
                offset_minutes: -120,
            })
        );
        assert_eq!(
            make_signature("A", "a@x", "x", "1970-01-01T00:00:10Z"),
            None
        );
        assert_eq!(make_signature("A", "a@x", "10", "garbage"), None);
    }
}
