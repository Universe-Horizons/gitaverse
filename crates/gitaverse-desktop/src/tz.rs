//! The local time zone's offset from UTC, for the dates the views format
//! (`gitaverse_ui_model::demo::format_date_at`, `gitaverse_ui_panels::PanelClock`).
//!
//! TS formatted dates with the browser's local time zone. Rust's standard library has no time
//! zones and the standards forbid `unsafe` (so no `localtime_r`), so the desktop reads the zone
//! itself: the `TZ` variable (a POSIX rule such as `CET-1CEST,M3.5.0,M10.5.0/3`, or a zone name
//! or file) or `/etc/localtime`, both in the `TZif` format of RFC 8536 that Linux and macOS use.
//! Windows has no `TZif` database, so the offset there is 0 (UTC) until a Windows source is added.

use std::path::Path;

/// Seconds in a day.
const DAY: i64 = 86_400;

/// The local time zone, read once when the window opens: the graph asks for the offset of every
/// commit it shows.
#[derive(Debug, Clone)]
pub struct LocalZone(Option<Zone>);

#[derive(Debug, Clone, PartialEq, Eq)]
enum Zone {
    /// The bytes of a `TZif` file.
    File(Vec<u8>),
    Rule(PosixTz),
}

impl LocalZone {
    /// The zone of the `TZ` variable, else the system's; UTC when it cannot be read.
    pub fn read() -> Self {
        let tz = std::env::var("TZ").ok();
        Self(zone_for(tz.as_deref(), &|path| std::fs::read(path).ok()))
    }

    /// Minutes east of UTC at `ms` (milliseconds since the Unix epoch).
    pub fn offset_minutes(&self, ms: i64) -> i64 {
        self.0
            .as_ref()
            .and_then(|zone| zone.offset_at(ms.div_euclid(1000)))
            .map_or(0, |seconds| i64::from(seconds) / 60)
    }
}

impl Zone {
    /// The offset in seconds at `t` (seconds since the epoch).
    fn offset_at(&self, t: i64) -> Option<i32> {
        match self {
            Self::File(bytes) => tzif_offset(bytes, t),
            Self::Rule(rule) => Some(rule.offset_at(t)),
        }
    }
}

/// The zone of the `TZ` value `tz` (`None`: unset), reading zone files with `read`.
fn zone_for(tz: Option<&str>, read: &dyn Fn(&Path) -> Option<Vec<u8>>) -> Option<Zone> {
    let file = |path: &Path| read(path).map(Zone::File);
    let Some(tz) = tz else {
        return file(Path::new("/etc/localtime"));
    };
    // POSIX: `TZ=""` is UTC; a leading colon names a file.
    let tz = tz.strip_prefix(':').unwrap_or(tz);
    if tz.is_empty() {
        return Some(Zone::Rule(PosixTz { std: 0, dst: None }));
    }
    if Path::new(tz).is_absolute() {
        return file(Path::new(tz));
    }
    [
        "/usr/share/zoneinfo",
        "/usr/lib/zoneinfo",
        "/usr/share/lib/zoneinfo",
    ]
    .iter()
    .filter(|_| !tz.contains(".."))
    .find_map(|dir| file(&Path::new(dir).join(tz)))
    .or_else(|| PosixTz::parse(tz).map(Zone::Rule))
}

/// Big-endian readers over a byte slice.
struct Reader<'a> {
    bytes: &'a [u8],
    at: usize,
}

impl<'a> Reader<'a> {
    fn take(&mut self, n: usize) -> Option<&'a [u8]> {
        let end = self.at.checked_add(n)?;
        let slice = self.bytes.get(self.at..end)?;
        self.at = end;
        Some(slice)
    }

    fn u32(&mut self) -> Option<u32> {
        self.take(4)
            .and_then(|b| b.try_into().ok())
            .map(u32::from_be_bytes)
    }

    fn i32(&mut self) -> Option<i32> {
        self.take(4)
            .and_then(|b| b.try_into().ok())
            .map(i32::from_be_bytes)
    }

    fn i64(&mut self) -> Option<i64> {
        self.take(8)
            .and_then(|b| b.try_into().ok())
            .map(i64::from_be_bytes)
    }

    fn u8(&mut self) -> Option<u8> {
        self.take(1).map(|b| b[0])
    }
}

/// The counts of a `TZif` header.
struct Counts {
    isut: usize,
    isstd: usize,
    leap: usize,
    time: usize,
    types: usize,
    chars: usize,
}

fn header(r: &mut Reader<'_>) -> Option<(u8, Counts)> {
    if r.take(4)? != b"TZif" {
        return None;
    }
    let version = r.u8()?;
    r.take(15)?;
    let mut n = || r.u32().and_then(|v| usize::try_from(v).ok());
    Some((
        version,
        Counts {
            isut: n()?,
            isstd: n()?,
            leap: n()?,
            time: n()?,
            types: n()?,
            chars: n()?,
        },
    ))
}

/// The UTC offset in seconds at `t` from a `TZif` file (RFC 8536): the type of the last
/// transition at or before `t`; after the last transition, the footer's POSIX rule (version 2
/// and later); before the first, the first type.
fn tzif_offset(bytes: &[u8], t: i64) -> Option<i32> {
    let mut r = Reader { bytes, at: 0 };
    let (version, v1) = header(&mut r)?;
    // Version 1 data uses 32-bit times; later versions repeat the data with 64-bit times.
    let (wide, counts) = if version >= b'2' {
        let skip = v1.time * 5 + v1.types * 6 + v1.chars + v1.leap * 8 + v1.isstd + v1.isut;
        r.take(skip)?;
        let (_, counts) = header(&mut r)?;
        (true, counts)
    } else {
        (false, v1)
    };
    let mut times = Vec::with_capacity(counts.time);
    for _ in 0..counts.time {
        times.push(if wide { r.i64()? } else { i64::from(r.i32()?) });
    }
    let indices = r.take(counts.time)?.to_vec();
    let mut types = Vec::with_capacity(counts.types);
    for _ in 0..counts.types {
        let utoff = r.i32()?;
        r.take(2)?;
        types.push(utoff);
    }
    r.take(counts.chars + counts.leap * if wide { 12 } else { 8 } + counts.isstd + counts.isut)?;
    let footer = if wide {
        let rest = r.bytes.get(r.at..).unwrap_or_default();
        let text = std::str::from_utf8(rest).ok()?;
        text.strip_prefix('\n')
            .and_then(|s| s.split('\n').next())
            .filter(|s| !s.is_empty())
            .and_then(PosixTz::parse)
    } else {
        None
    };
    let last = times.iter().rposition(|&at| at <= t);
    match last {
        Some(i) if i + 1 == times.len() && footer.is_some() => footer.map(|f| f.offset_at(t)),
        Some(i) => types.get(usize::from(*indices.get(i)?)).copied(),
        None if times.is_empty() && footer.is_some() => footer.map(|f| f.offset_at(t)),
        None => types.first().copied(),
    }
}

/// When a daylight-saving period starts or ends (the POSIX `date[/time]` of a rule).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum RuleDate {
    /// `Jn`: day 1 to 365 of the year, February 29 never counted.
    Julian1(u16),
    /// `n`: day 0 to 365 of the year, February 29 counted.
    Julian0(u16),
    /// `Mm.w.d`: day `d` (0 is Sunday) of week `w` (5 is the last) of month `m`.
    Month { month: u8, week: u8, weekday: u8 },
}

/// A rule date with its local time of day in seconds.
type Transition = (RuleDate, i32);

/// A POSIX `TZ` rule: standard offset, and daylight saving with its start and end.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
struct PosixTz {
    /// Standard time, seconds east of UTC.
    std: i32,
    /// Daylight time: offset east of UTC, start and end.
    dst: Option<(i32, Transition, Transition)>,
}

/// Parses `[+-]hh[:mm[:ss]]` into seconds; returns them and the rest.
fn parse_hms(s: &str) -> Option<(i32, &str)> {
    let (sign, s) = match s.as_bytes().first()? {
        b'+' => (1, &s[1..]),
        b'-' => (-1, &s[1..]),
        _ => (1, s),
    };
    let mut total = 0_i32;
    let mut rest = s;
    for (i, scale) in [3600, 60, 1].into_iter().enumerate() {
        if i > 0 {
            match rest.strip_prefix(':') {
                Some(r) => rest = r,
                None => break,
            }
        }
        let digits = rest.bytes().take_while(u8::is_ascii_digit).count();
        if digits == 0 {
            return None;
        }
        let value: i32 = rest[..digits].parse().ok()?;
        total += value * scale;
        rest = &rest[digits..];
    }
    Some((sign * total, rest))
}

/// Parses a zone abbreviation (`CET`, `<+0330>`); returns the rest.
fn parse_name(s: &str) -> Option<&str> {
    if let Some(quoted) = s.strip_prefix('<') {
        let end = quoted.find('>')?;
        return Some(&quoted[end + 1..]);
    }
    let len = s.bytes().take_while(u8::is_ascii_alphabetic).count();
    (len >= 3).then(|| &s[len..])
}

fn parse_rule_date(s: &str) -> Option<(RuleDate, &str)> {
    let number = |s: &str| -> Option<(u16, usize)> {
        let digits = s.bytes().take_while(u8::is_ascii_digit).count();
        (digits > 0).then(|| s[..digits].parse().ok().map(|n| (n, digits)))?
    };
    if let Some(rest) = s.strip_prefix('J') {
        let (n, len) = number(rest)?;
        return (1..=365)
            .contains(&n)
            .then(|| (RuleDate::Julian1(n), &rest[len..]));
    }
    if let Some(rest) = s.strip_prefix('M') {
        let mut parts = [0_u8; 3];
        let mut rest = rest;
        for (i, part) in parts.iter_mut().enumerate() {
            if i > 0 {
                rest = rest.strip_prefix('.')?;
            }
            let (n, len) = number(rest)?;
            *part = u8::try_from(n).ok()?;
            rest = &rest[len..];
        }
        let [month, week, weekday] = parts;
        let valid = (1..=12).contains(&month) && (1..=5).contains(&week) && weekday <= 6;
        return valid.then_some((
            RuleDate::Month {
                month,
                week,
                weekday,
            },
            rest,
        ));
    }
    let (n, len) = number(s)?;
    (n <= 365).then(|| (RuleDate::Julian0(n), &s[len..]))
}

/// `date[/time]`; the time defaults to 02:00.
fn parse_transition(s: &str) -> Option<(Transition, &str)> {
    let (date, rest) = parse_rule_date(s)?;
    match rest.strip_prefix('/') {
        Some(time) => {
            let (seconds, rest) = parse_hms(time)?;
            Some(((date, seconds), rest))
        }
        None => Some(((date, 7200), rest)),
    }
}

impl PosixTz {
    fn parse(s: &str) -> Option<Self> {
        let rest = parse_name(s)?;
        let (std_west, rest) = parse_hms(rest)?;
        let std = -std_west;
        if rest.is_empty() {
            return Some(Self { std, dst: None });
        }
        let rest = parse_name(rest)?;
        let (dst, rest) = match parse_hms(rest) {
            Some((west, rest)) => (-west, rest),
            None => (std + 3600, rest),
        };
        // Without a rule, POSIX leaves the dates to the implementation; glibc uses the US rule.
        let rules = if rest.is_empty() {
            "M3.2.0,M11.1.0"
        } else {
            rest.strip_prefix(',')?
        };
        let (start, rules) = parse_transition(rules)?;
        let (end, rules) = parse_transition(rules.strip_prefix(',')?)?;
        rules.is_empty().then_some(Self {
            std,
            dst: Some((dst, start, end)),
        })
    }

    /// The offset in seconds at `t`.
    fn offset_at(self, t: i64) -> i32 {
        let Some((dst, (start_date, start_time), (end_date, end_time))) = self.dst else {
            return self.std;
        };
        let year = civil_from_days((t + i64::from(self.std)).div_euclid(DAY)).0;
        // Daylight time starts at a standard-time instant and ends at a daylight-time one.
        let start = day_of(year, start_date) * DAY + i64::from(start_time) - i64::from(self.std);
        let end = day_of(year, end_date) * DAY + i64::from(end_time) - i64::from(dst);
        let in_dst = if start <= end {
            start <= t && t < end
        } else {
            !(end <= t && t < start)
        };
        if in_dst { dst } else { self.std }
    }
}

fn is_leap(year: i64) -> bool {
    (year % 4 == 0 && year % 100 != 0) || year % 400 == 0
}

fn days_in_month(year: i64, month: u8) -> i64 {
    match month {
        2 if is_leap(year) => 29,
        2 => 28,
        4 | 6 | 9 | 11 => 30,
        _ => 31,
    }
}

/// Days since 1970-01-01 of a civil date (H. Hinnant's `days_from_civil`).
fn days_from_civil(year: i64, month: u8, day: i64) -> i64 {
    let m = i64::from(month);
    let y = if m <= 2 { year - 1 } else { year };
    let era = y.div_euclid(400);
    let yoe = y - era * 400;
    let mp = (m + 9) % 12;
    let doy = (153 * mp + 2) / 5 + day - 1;
    let doe = yoe * 365 + yoe / 4 - yoe / 100 + doy;
    era * 146_097 + doe - 719_468
}

/// The civil year, month and day of a day count since 1970-01-01.
fn civil_from_days(days: i64) -> (i64, u8, i64) {
    let z = days + 719_468;
    let era = z.div_euclid(146_097);
    let doe = z - era * 146_097;
    let yoe = (doe - doe / 1460 + doe / 36_524 - doe / 146_096) / 365;
    let doy = doe - (365 * yoe + yoe / 4 - yoe / 100);
    let mp = (5 * doy + 2) / 153;
    let day = doy - (153 * mp + 2) / 5 + 1;
    let month = if mp < 10 { mp + 3 } else { mp - 9 };
    let year = yoe + era * 400 + i64::from(month <= 2);
    (year, u8::try_from(month).unwrap_or(1), day)
}

/// The day (since 1970-01-01) a rule date falls on in `year`.
fn day_of(year: i64, date: RuleDate) -> i64 {
    let jan1 = days_from_civil(year, 1, 1);
    match date {
        RuleDate::Julian0(n) => jan1 + i64::from(n),
        RuleDate::Julian1(n) => {
            let n = i64::from(n);
            // February 29 is never counted: from March on, a leap year adds a day.
            jan1 + n - 1 + i64::from(is_leap(year) && n >= 60)
        }
        RuleDate::Month {
            month,
            week,
            weekday,
        } => {
            let first = days_from_civil(year, month, 1);
            // 1970-01-01 was a Thursday (4).
            let first_weekday = (first + 4).rem_euclid(7);
            let mut day =
                1 + (i64::from(weekday) - first_weekday).rem_euclid(7) + (i64::from(week) - 1) * 7;
            while day > days_in_month(year, month) {
                day -= 7;
            }
            first + day - 1
        }
    }
}

#[cfg(test)]
mod tests;
