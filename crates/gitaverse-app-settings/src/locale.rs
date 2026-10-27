//! Locale preferences (F-142): language resolution and date/time formatting from the
//! `locale.*` settings. Timestamps are milliseconds since the Unix epoch. Port of
//! `settings/locale.ts`.
//!
//! TypeScript used the JavaScript `Intl` API (ICU data). This crate has no ICU: language tags
//! are checked and canonicalised structurally (BCP 47 / UTS 35 syntax and casing, no alias
//! replacement), dates use built-in month names for English, German, French and Spanish (other
//! languages get numeric dates), relative times are English, and the local time zone is the
//! offset the host supplies ([`DateFormatter::with_local_offset`]). See `PARITY.md`.

use std::fmt;
use std::sync::Arc;

use gitaverse_ports::EnvPort;
use serde::{Deserialize, Serialize};

use crate::model::{LocaleDateFormat, LocaleTimeFormat, LocaleTimeZone};

/// The date and time preferences (TS `LocalePreferences`).
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct LocalePreferences {
    /// `system` or a BCP 47 tag.
    pub language: String,
    /// Date style.
    pub date_format: LocaleDateFormat,
    /// Hour cycle.
    pub time_format: LocaleTimeFormat,
    /// Local time or UTC.
    pub time_zone: LocaleTimeZone,
}

/// Fallback language when nothing else is known.
pub const FALLBACK_LANGUAGE: &str = "en";

fn is_alpha(s: &str) -> bool {
    s.bytes().all(|b| b.is_ascii_alphabetic())
}

fn is_digit(s: &str) -> bool {
    s.bytes().all(|b| b.is_ascii_digit())
}

fn is_alnum(s: &str) -> bool {
    s.bytes().all(|b| b.is_ascii_alphanumeric())
}

fn title_case(s: &str) -> String {
    let lower = s.to_ascii_lowercase();
    let mut chars = lower.chars();
    chars.next().map_or_else(String::new, |f| {
        f.to_ascii_uppercase().to_string() + chars.as_str()
    })
}

fn is_variant(s: &str) -> bool {
    is_alnum(s)
        && (matches!(s.len(), 5..=8)
            || (s.len() == 4 && s.as_bytes().first().is_some_and(u8::is_ascii_digit)))
}

/// The canonical form of a BCP 47 language tag (TS `Intl.getCanonicalLocales(tag)[0]`), or
/// `None` when the tag is not structurally valid. Casing is canonicalised (`en-us` becomes
/// `en-US`), variants are sorted and extensions ordered by singleton; aliases are not
/// replaced.
pub(crate) fn canonical_language(tag: &str) -> Option<String> {
    let subtags: Vec<&str> = tag.split('-').collect();
    if subtags
        .iter()
        .any(|s| s.is_empty() || s.len() > 8 || !is_alnum(s))
    {
        return None;
    }
    let mut it = subtags.into_iter().peekable();
    let language = it.next()?;
    if !(is_alpha(language) && matches!(language.len(), 2 | 3 | 5..=8)) {
        return None;
    }
    let mut out = vec![language.to_ascii_lowercase()];
    if let Some(s) = it.next_if(|s| s.len() == 4 && is_alpha(s)) {
        out.push(title_case(s));
    }
    if let Some(r) = it.next_if(|s| (s.len() == 2 && is_alpha(s)) || (s.len() == 3 && is_digit(s)))
    {
        out.push(r.to_ascii_uppercase());
    }
    let mut variants: Vec<String> = Vec::new();
    while let Some(v) = it.next_if(|s| is_variant(s)) {
        let v = v.to_ascii_lowercase();
        if variants.contains(&v) {
            return None;
        }
        variants.push(v);
    }
    variants.sort();
    out.extend(variants);
    let mut extensions: Vec<(String, Vec<String>)> = Vec::new();
    let mut private: Option<Vec<String>> = None;
    while let Some(singleton) = it.next() {
        if singleton.len() != 1 {
            return None;
        }
        let singleton = singleton.to_ascii_lowercase();
        if singleton == "x" {
            let rest: Vec<String> = it.by_ref().map(str::to_ascii_lowercase).collect();
            if rest.is_empty() {
                return None;
            }
            private = Some(rest);
            break;
        }
        if extensions.iter().any(|(s, _)| *s == singleton) {
            return None;
        }
        let mut parts = Vec::new();
        while let Some(p) = it.next_if(|s| s.len() >= 2) {
            parts.push(p.to_ascii_lowercase());
        }
        if parts.is_empty() {
            return None;
        }
        extensions.push((singleton, parts));
    }
    extensions.sort_by(|a, b| a.0.cmp(&b.0));
    for (s, parts) in extensions {
        out.push(s);
        out.extend(parts);
    }
    if let Some(rest) = private {
        out.push("x".to_owned());
        out.extend(rest);
    }
    Some(out.join("-"))
}

/// The language tag for `language`: a concrete tag is canonicalised (falling back to
/// [`FALLBACK_LANGUAGE`] when invalid); `system` reads `LC_ALL`, `LC_MESSAGES` and `LANG`
/// (`de_DE.UTF-8` becomes `de-DE`), ignoring `C` and `POSIX`.
pub fn resolve_language(language: &str, env: &dyn EnvPort) -> String {
    if language != "system" {
        return canonical_language(language).unwrap_or_else(|| FALLBACK_LANGUAGE.to_owned());
    }
    for name in ["LC_ALL", "LC_MESSAGES", "LANG"] {
        let Some(raw) = env.get(name) else {
            continue;
        };
        if raw.is_empty() || raw == "C" || raw == "POSIX" {
            continue;
        }
        let base = raw.split('.').next().unwrap_or("");
        let tag = base.split('@').next().unwrap_or("").replace('_', "-");
        if let Some(c) = canonical_language(&tag) {
            return c;
        }
    }
    FALLBACK_LANGUAGE.to_owned()
}

/// Days since 1970-01-01 to a proleptic Gregorian (year, month 1-12, day 1-31).
fn civil_from_days(days: i64) -> (i64, u32, u32) {
    let z = days + 719_468;
    let era = z.div_euclid(146_097);
    let doe = z.rem_euclid(146_097);
    let yoe = (doe - doe / 1460 + doe / 36_524 - doe / 146_096) / 365;
    let y = yoe + era * 400;
    let doy = doe - (365 * yoe + yoe / 4 - yoe / 100);
    let mp = (5 * doy + 2) / 153;
    let d = doy - (153 * mp + 2) / 5 + 1;
    let m = if mp < 10 { mp + 3 } else { mp - 9 };
    let year = if m <= 2 { y + 1 } else { y };
    (
        year,
        u32::try_from(m).unwrap_or(1),
        u32::try_from(d).unwrap_or(1),
    )
}

/// Broken-down time of a timestamp.
#[derive(Debug, Clone, Copy)]
struct Parts {
    year: i64,
    month: u32,
    day: u32,
    hour: u32,
    minute: u32,
}

fn parts_of(ms: i64) -> Parts {
    let days = ms.div_euclid(86_400_000);
    let in_day = ms.rem_euclid(86_400_000);
    let (year, month, day) = civil_from_days(days);
    let minutes = u32::try_from(in_day / 60_000).unwrap_or(0);
    Parts {
        year,
        month,
        day,
        hour: minutes / 60,
        minute: minutes % 60,
    }
}

const EN_MONTHS: [&str; 12] = [
    "Jan", "Feb", "Mar", "Apr", "May", "Jun", "Jul", "Aug", "Sep", "Oct", "Nov", "Dec",
];
const DE_MONTHS: [&str; 12] = [
    "Jan.", "Feb.", "März", "Apr.", "Mai", "Juni", "Juli", "Aug.", "Sept.", "Okt.", "Nov.", "Dez.",
];
const FR_MONTHS: [&str; 12] = [
    "janv.", "févr.", "mars", "avr.", "mai", "juin", "juil.", "août", "sept.", "oct.", "nov.",
    "déc.",
];
const ES_MONTHS: [&str; 12] = [
    "ene", "feb", "mar", "abr", "may", "jun", "jul", "ago", "sept", "oct", "nov", "dic",
];

/// The date and time conventions of a language.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Style {
    /// `Mar 5, 2026`, 12-hour clock.
    EnUs,
    /// `5 Mar 2026`, 24-hour clock (`en-GB` and other English regions).
    EnDayFirst,
    /// `5. März 2026`.
    De,
    /// `5 mars 2026`.
    Fr,
    /// `5 mar 2026`.
    Es,
    /// `2026-03-05`.
    Numeric,
}

fn style_of(language: &str) -> Style {
    let mut parts = language.split('-');
    let lang = parts.next().unwrap_or("").to_ascii_lowercase();
    let region = parts
        .find(|p| (p.len() == 2 && is_alpha(p)) || (p.len() == 3 && is_digit(p)))
        .map(str::to_ascii_uppercase);
    match lang.as_str() {
        "en" => match region.as_deref() {
            None | Some("US" | "CA" | "PH" | "AS" | "GU" | "MP" | "PR" | "UM" | "VI") => {
                Style::EnUs
            }
            Some(_) => Style::EnDayFirst,
        },
        "de" => Style::De,
        "fr" => Style::Fr,
        "es" => Style::Es,
        _ => Style::Numeric,
    }
}

fn month_name(style: Style, month: u32) -> &'static str {
    let i = usize::try_from(month.saturating_sub(1))
        .unwrap_or(0)
        .min(11);
    let table = match style {
        Style::De => &DE_MONTHS,
        Style::Fr => &FR_MONTHS,
        Style::Es => &ES_MONTHS,
        Style::EnUs | Style::EnDayFirst | Style::Numeric => &EN_MONTHS,
    };
    table.get(i).copied().unwrap_or("")
}

type LocalOffset = Arc<dyn Fn(i64) -> i32 + Send + Sync>;

/// Formats timestamps according to the preferences (TS `DateFormatter`). Build it with
/// [`create_date_formatter`].
#[derive(Clone)]
pub struct DateFormatter {
    prefs: LocalePreferences,
    style: Style,
    hour12: bool,
    local_offset: Option<LocalOffset>,
}

impl fmt::Debug for DateFormatter {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("DateFormatter")
            .field("prefs", &self.prefs)
            .field("hour12", &self.hour12)
            .finish_non_exhaustive()
    }
}

/// Builds a [`DateFormatter`]. `language` must already be resolved (see
/// [`resolve_language`]). `iso` prints `YYYY-MM-DD` and `YYYY-MM-DD HH:mm` in 24-hour time.
pub fn create_date_formatter(prefs: &LocalePreferences, language: &str) -> DateFormatter {
    let style = style_of(language);
    let hour12 = match prefs.time_format {
        LocaleTimeFormat::H12 => true,
        LocaleTimeFormat::H24 => false,
        LocaleTimeFormat::Locale => style == Style::EnUs,
    };
    DateFormatter {
        prefs: prefs.clone(),
        style,
        hour12,
        local_offset: None,
    }
}

const DAY: i64 = 86_400_000;

impl DateFormatter {
    /// Uses `offset` (minutes east of UTC at a UTC timestamp) for the `local` time zone. The
    /// core has no time-zone database, so without it `local` is UTC.
    #[must_use]
    pub fn with_local_offset(
        mut self,
        offset: impl Fn(i64) -> i32 + Send + Sync + 'static,
    ) -> Self {
        self.local_offset = Some(Arc::new(offset));
        self
    }

    fn parts(&self, ms: i64) -> Parts {
        let offset = match (self.prefs.time_zone, &self.local_offset) {
            (LocaleTimeZone::Local, Some(f)) => i64::from(f(ms)) * 60_000,
            _ => 0,
        };
        parts_of(ms.saturating_add(offset))
    }

    fn iso_date(p: Parts) -> String {
        format!("{}-{:02}-{:02}", p.year, p.month, p.day)
    }

    fn locale_date(&self, p: Parts) -> String {
        let month = month_name(self.style, p.month);
        match self.style {
            Style::EnUs => format!("{month} {}, {}", p.day, p.year),
            Style::EnDayFirst | Style::Fr | Style::Es => format!("{} {month} {}", p.day, p.year),
            Style::De => format!("{}. {month} {}", p.day, p.year),
            Style::Numeric => Self::iso_date(p),
        }
    }

    fn time(&self, p: Parts) -> String {
        if self.hour12 {
            let h = match p.hour % 12 {
                0 => 12,
                h => h,
            };
            let marker = if p.hour < 12 { "AM" } else { "PM" };
            // ICU separates the day period with a narrow no-break space.
            format!("{h}:{:02}\u{202f}{marker}", p.minute)
        } else if self.style == Style::Es {
            format!("{}:{:02}", p.hour, p.minute)
        } else {
            format!("{:02}:{:02}", p.hour, p.minute)
        }
    }

    /// The calendar date, e.g. `Jan 5, 2026` or `2026-01-05`.
    pub fn date(&self, ms: i64) -> String {
        let p = self.parts(ms);
        match self.prefs.date_format {
            LocaleDateFormat::Iso => Self::iso_date(p),
            LocaleDateFormat::Locale | LocaleDateFormat::Relative => self.locale_date(p),
        }
    }

    /// Date and time.
    pub fn date_time(&self, ms: i64) -> String {
        let p = self.parts(ms);
        match self.prefs.date_format {
            LocaleDateFormat::Iso => {
                format!("{} {:02}:{:02}", Self::iso_date(p), p.hour, p.minute)
            }
            LocaleDateFormat::Locale | LocaleDateFormat::Relative => {
                format!("{} {}", self.locale_date(p), self.time(p))
            }
        }
    }

    /// `3 hours ago` style text relative to `now_ms`; falls back to [`date_time`]
    /// (`Self::date_time`) beyond 30 days.
    pub fn relative(&self, ms: i64, now_ms: i64) -> String {
        let diff = ms.saturating_sub(now_ms);
        let abs = diff.unsigned_abs();
        if abs > 30 * DAY.unsigned_abs() {
            return self.date_time(ms);
        }
        let units: [(&str, i64); 4] = [
            ("day", DAY),
            ("hour", 3_600_000),
            ("minute", 60_000),
            ("second", 1000),
        ];
        for (unit, size) in units {
            if abs >= size.unsigned_abs() || unit == "second" {
                return relative_text(diff / size, unit);
            }
        }
        self.date_time(ms)
    }

    /// The date, or the relative text when the preference is `relative`.
    pub fn auto(&self, ms: i64, now_ms: i64) -> String {
        match self.prefs.date_format {
            LocaleDateFormat::Relative => self.relative(ms, now_ms),
            LocaleDateFormat::Locale | LocaleDateFormat::Iso => self.date(ms),
        }
    }
}

/// English `Intl.RelativeTimeFormat` with `numeric: 'auto'`.
fn relative_text(value: i64, unit: &str) -> String {
    match (unit, value) {
        ("second", 0) => return "now".to_owned(),
        ("minute", 0) => return "this minute".to_owned(),
        ("hour", 0) => return "this hour".to_owned(),
        ("day", 0) => return "today".to_owned(),
        ("day", -1) => return "yesterday".to_owned(),
        ("day", 1) => return "tomorrow".to_owned(),
        _ => {}
    }
    let n = value.unsigned_abs();
    let plural = if n == 1 { "" } else { "s" };
    if value < 0 {
        format!("{n} {unit}{plural} ago")
    } else {
        format!("in {n} {unit}{plural}")
    }
}

#[cfg(test)]
#[path = "locale_tests.rs"]
mod tests;
