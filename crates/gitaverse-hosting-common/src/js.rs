//! JavaScript built-in semantics the TypeScript hosting adapters rely on.
//!
//! The adapters parse timestamps with `Date.parse`, header values with `Number(...)`, encode
//! path segments with `encodeURIComponent`, bound message lengths in UTF-16 code units
//! (`text.length`, `slice`) and decode bodies with `TextDecoder`. These functions reproduce
//! those built-ins (V8's behaviour, the engine of Node) for the inputs the APIs send, so the
//! Rust adapters produce the same records and errors.

/// The largest absolute time value of a JavaScript `Date`, in milliseconds (ECMA-262 §21.4.1.1).
pub const MAX_TIME_MS: i64 = 8_640_000_000_000_000;

/// JavaScript `Date.parse(text)`: milliseconds since the Unix epoch, or `None` where
/// JavaScript returns `NaN`.
///
/// Accepted, as V8 accepts them:
///
/// - The ECMAScript date-time string format: `YYYY`, `YYYY-MM`, `YYYY-MM-DD`, expanded years
///   (`+YYYYYY`, `-YYYYYY`), optionally followed by `THH:mm`, `THH:mm:ss` or
///   `THH:mm:ss.fff` and a zone (`Z` or `+HH:mm`/`-HH:mm`). Any number of fraction digits is
///   accepted and truncated to milliseconds (V8 allows more or fewer than three: Azure writes
///   seven, Bitbucket six). `24:00` is midnight at the end of the day. A day beyond the end of
///   the month rolls over into the next one (`2019-02-31` is 3 March), as in V8.
/// - The legacy forms V8 falls back to, as far as HTTP and the hosting APIs use them:
///   RFC 7231 IMF-fixdate (`Sun, 06 Nov 1994 08:49:37 GMT`), RFC 850
///   (`Sunday, 06-Nov-94 08:49:37 GMT`), asctime (`Sun Nov  6 08:49:37 1994`), RFC 2822 with a
///   numeric zone (`Tue, 1 Jul 2003 10:52:37 +0200`, also `+02`, `+2` and `+02:00`),
///   `Date.prototype.toString` output (`Wed Oct 21 2015 07:28:00 GMT+0200 (Central European
///   Summer Time)`), `Oct 21, 2015`, `12:28 PM`, and ISO dates continued in legacy mode
///   (`2024-03-05 10:20:30`, `2024-03-05 10:20:30 +0100`, `2024-3-5`) or with a lower-case `t`
///   or `z` or a colon-less offset (`2024-03-05T10:20:30+0100`). Month names match on their
///   first three letters; weekday names and other unknown words are ignored before the first
///   number and refused after it; two-digit years below 50 are 20xx and the others 19xx; the
///   zones `GMT`, `UTC`, `UT`, `Z` and the US zones `EST`, `EDT`, `CST`, `CDT`, `MST`, `MDT`,
///   `PST`, `PDT` are known; parenthesised comments are skipped.
///
/// Not supported (`None` where V8 may find a date): legacy strings without a month name that
/// are not `YYYY-M-D` (`-5`, `120`, `10/21/2015`), a lone hour without minutes, and non-ASCII
/// white space inside legacy strings. The adapters never pass such values: they read numbers
/// with [`number`] first, or check for letters before calling `Date.parse`.
///
/// Deviation: JavaScript reads a date-time without a zone (`2024-03-05T10:20:30`, asctime) in
/// the local time zone of the process. This function reads it as UTC, so results do not depend
/// on the machine. Every API the adapters call sends a zone.
pub fn date_parse(text: &str) -> Option<i64> {
    iso_date_time(text).or_else(|| match es_prefixed(text) {
        Prefixed::Parsed(result) => result,
        Prefixed::No => legacy_date(text, None),
    })
}

/// JavaScript `Number(text)` for a string: `None` where JavaScript returns `NaN`.
///
/// Leading and trailing JavaScript white space (including line terminators, no-break space,
/// the byte-order mark and the other `Zs` spaces) is ignored, the empty string is `0`,
/// `Infinity` may be signed, `0x`/`0o`/`0b` prefixes (unsigned) read hexadecimal, octal and
/// binary, and decimals follow the `StrDecimalLiteral` grammar (`1.`, `.5`, `1e3`). Numeric
/// separators (`1_000`), `inf` and `NaN` are `None`, as in JavaScript.
pub fn number(text: &str) -> Option<f64> {
    let s = text.trim_matches(is_js_whitespace);
    if s.is_empty() {
        return Some(0.0);
    }
    match s {
        "Infinity" | "+Infinity" => return Some(f64::INFINITY),
        "-Infinity" => return Some(f64::NEG_INFINITY),
        _ => {}
    }
    let bytes = s.as_bytes();
    if let [b'0', prefix, digits @ ..] = bytes {
        let radix = match prefix {
            b'x' | b'X' => Some(16),
            b'o' | b'O' => Some(8),
            b'b' | b'B' => Some(2),
            _ => None,
        };
        if let Some(radix) = radix {
            return radix_integer(digits, radix);
        }
    }
    is_decimal_literal(bytes)
        .then(|| s.parse::<f64>().ok())
        .flatten()
}

/// Whether `bytes` is a JavaScript `StrDecimalLiteral` (sign, digits, fraction, exponent).
fn is_decimal_literal(bytes: &[u8]) -> bool {
    let mut i = usize::from(matches!(bytes.first(), Some(b'+' | b'-')));
    let int_digits = count_digits(bytes.get(i..).unwrap_or_default());
    i += int_digits;
    let mut frac_digits = 0;
    if bytes.get(i) == Some(&b'.') {
        i += 1;
        frac_digits = count_digits(bytes.get(i..).unwrap_or_default());
        i += frac_digits;
    }
    if int_digits == 0 && frac_digits == 0 {
        return false;
    }
    if matches!(bytes.get(i), Some(b'e' | b'E')) {
        i += 1;
        if matches!(bytes.get(i), Some(b'+' | b'-')) {
            i += 1;
        }
        let exp_digits = count_digits(bytes.get(i..).unwrap_or_default());
        if exp_digits == 0 {
            return false;
        }
        i += exp_digits;
    }
    i == bytes.len()
}

fn count_digits(bytes: &[u8]) -> usize {
    bytes.iter().take_while(|b| b.is_ascii_digit()).count()
}

/// An unsigned integer in `radix`, rounded to the nearest `f64` like JavaScript.
fn radix_integer(digits: &[u8], radix: u32) -> Option<f64> {
    if digits.is_empty() {
        return None;
    }
    let mut exact: u128 = 0;
    let mut approx = 0.0_f64;
    let mut overflowed = false;
    for &b in digits {
        let d = char::from(b).to_digit(radix)?;
        if !overflowed {
            if let Some(v) = exact
                .checked_mul(u128::from(radix))
                .and_then(|v| v.checked_add(u128::from(d)))
            {
                exact = v;
            } else {
                overflowed = true;
                approx = u128_to_f64(exact);
            }
        }
        if overflowed {
            approx = approx * f64::from(radix) + f64::from(d);
        }
    }
    Some(if overflowed {
        approx
    } else {
        u128_to_f64(exact)
    })
}

/// `u128` to the nearest `f64` (the `as` cast rounds to nearest, ties to even).
#[expect(
    clippy::cast_precision_loss,
    reason = "rounding to the nearest f64 is exactly JavaScript's Number semantics"
)]
fn u128_to_f64(v: u128) -> f64 {
    v as f64
}

/// JavaScript `encodeURIComponent`: percent-encodes the UTF-8 bytes of every character except
/// `A-Z a-z 0-9 - _ . ! ~ * ' ( )`, with upper-case hex digits.
pub fn encode_uri_component(text: &str) -> String {
    let mut out = String::with_capacity(text.len());
    for &b in text.as_bytes() {
        if b.is_ascii_alphanumeric() || b"-_.!~*'()".contains(&b) {
            out.push(char::from(b));
        } else {
            push_percent(&mut out, b);
        }
    }
    out
}

/// JavaScript `decodeURIComponent`: `None` where JavaScript throws a `URIError`, that is a `%`
/// not followed by exactly two hexadecimal digits (`%+5`, `%zz`, a trailing `%`) or escapes
/// whose bytes are not valid UTF-8.
pub fn decode_uri_component(text: &str) -> Option<String> {
    let bytes = text.as_bytes();
    let mut out = Vec::with_capacity(bytes.len());
    let mut i = 0;
    while let Some(&b) = bytes.get(i) {
        if b == b'%' {
            let hi = hex_digit(*bytes.get(i + 1)?)?;
            let lo = hex_digit(*bytes.get(i + 2)?)?;
            out.push((hi << 4) | lo);
            i += 3;
        } else {
            out.push(b);
            i += 1;
        }
    }
    String::from_utf8(out).ok()
}

/// The value of one ASCII hexadecimal digit (no sign, unlike `u8::from_str_radix`).
fn hex_digit(b: u8) -> Option<u8> {
    match b {
        b'0'..=b'9' => Some(b - b'0'),
        b'a'..=b'f' => Some(b - b'a' + 10),
        b'A'..=b'F' => Some(b - b'A' + 10),
        _ => None,
    }
}

/// JavaScript `String.prototype.trim`: removes leading and trailing [`is_js_whitespace`].
pub fn trim(text: &str) -> &str {
    text.trim_matches(is_js_whitespace)
}

fn push_percent(out: &mut String, b: u8) {
    const HEX: &[u8; 16] = b"0123456789ABCDEF";
    out.push('%');
    out.push(char::from(HEX[usize::from(b >> 4)]));
    out.push(char::from(HEX[usize::from(b & 0x0f)]));
}

/// The JavaScript `length` of `text`: its number of UTF-16 code units.
pub fn utf16_len(text: &str) -> usize {
    text.chars().map(char::len_utf16).sum()
}

/// The longest prefix of `text` that is at most `max_units` UTF-16 code units long, without
/// splitting a character (TS `text.slice(0, max)` with the surrogate-pair guard of the
/// Bitbucket Data Center `truncate`). Where JavaScript's plain `slice` would cut a surrogate
/// pair in half and keep a lone high surrogate, this stops before the pair: Rust strings cannot
/// hold lone surrogates.
pub fn utf16_prefix(text: &str, max_units: usize) -> &str {
    let mut units = 0;
    for (index, c) in text.char_indices() {
        units += c.len_utf16();
        if units > max_units {
            return text.get(..index).unwrap_or(text);
        }
    }
    text
}

/// `new TextDecoder('utf-8').decode(bytes)`: lossy UTF-8 (each maximal invalid subsequence
/// becomes U+FFFD, as the WHATWG decoder does) with one leading byte-order mark removed.
pub fn decode_utf8(bytes: &[u8]) -> String {
    let without_bom = bytes.strip_prefix(b"\xEF\xBB\xBF").unwrap_or(bytes);
    String::from_utf8_lossy(without_bom).into_owned()
}

/// JavaScript `WhiteSpace` and `LineTerminator` (what `String.prototype.trim` and `Number`
/// strip).
pub fn is_js_whitespace(c: char) -> bool {
    matches!(
        c,
        '\t' | '\n' | '\u{b}' | '\u{c}' | '\r' | ' ' | '\u{a0}' | '\u{1680}' | '\u{2000}'
            ..='\u{200a}'
                | '\u{2028}'
                | '\u{2029}'
                | '\u{202f}'
                | '\u{205f}'
                | '\u{3000}'
                | '\u{feff}'
    )
}

// ---------------------------------------------------------------------------------------------
// Date.parse

/// Calendar fields of a parsed date, before validation.
#[derive(Debug, Clone, Copy, Default)]
struct Fields {
    year: i64,
    month: i64,
    day: i64,
    hour: i64,
    minute: i64,
    second: i64,
    millis: i64,
    /// Zone offset east of UTC in minutes; `None` is local time in JavaScript (UTC here).
    offset_minutes: Option<i64>,
}

impl Fields {
    /// V8's `DayComposer`/`TimeComposer` checks, then `MakeDate` and `TimeClip`.
    fn to_millis(self) -> Option<i64> {
        let valid_time = (0..=23).contains(&self.hour)
            && (0..=59).contains(&self.minute)
            && (0..=59).contains(&self.second)
            && (0..=999).contains(&self.millis);
        let end_of_day =
            self.hour == 24 && self.minute == 0 && self.second == 0 && self.millis == 0;
        if !(1..=12).contains(&self.month)
            || !(1..=31).contains(&self.day)
            || !(valid_time || end_of_day)
        {
            return None;
        }
        let days = days_from_civil(self.year, self.month, self.day);
        let ms = days
            .checked_mul(86_400_000)?
            .checked_add(self.hour * 3_600_000 + self.minute * 60_000 + self.second * 1000)?
            .checked_add(self.millis)?
            .checked_sub(self.offset_minutes.unwrap_or(0) * 60_000)?;
        (ms.abs() <= MAX_TIME_MS).then_some(ms)
    }
}

/// Days from 1970-01-01 to a proleptic Gregorian date; days beyond the end of the month roll
/// over (Howard Hinnant's `days_from_civil`).
fn days_from_civil(year: i64, month: i64, day: i64) -> i64 {
    let y = if month <= 2 { year - 1 } else { year };
    let era = y.div_euclid(400);
    let yoe = y - era * 400;
    let mp = (month + 9) % 12;
    let doy = (153 * mp + 2) / 5 + day - 1;
    let doe = yoe * 365 + yoe / 4 - yoe / 100 + doy;
    era * 146_097 + doe - 719_468
}

/// A byte cursor over an ASCII date string.
struct Cursor<'a> {
    bytes: &'a [u8],
    pos: usize,
}

impl<'a> Cursor<'a> {
    fn new(text: &'a str) -> Self {
        Self {
            bytes: text.as_bytes(),
            pos: 0,
        }
    }

    fn peek(&self) -> Option<u8> {
        self.bytes.get(self.pos).copied()
    }

    fn eat(&mut self, b: u8) -> bool {
        if self.peek() == Some(b) {
            self.pos += 1;
            true
        } else {
            false
        }
    }

    fn sign(&mut self) -> Option<i64> {
        match self.peek() {
            Some(b'+') => {
                self.pos += 1;
                Some(1)
            }
            Some(b'-') => {
                self.pos += 1;
                Some(-1)
            }
            _ => None,
        }
    }

    /// Exactly `n` ASCII digits.
    fn digits(&mut self, n: usize) -> Option<i64> {
        let slice = self.bytes.get(self.pos..self.pos + n)?;
        let mut value = 0_i64;
        for &b in slice {
            if !b.is_ascii_digit() {
                return None;
            }
            value = value * 10 + i64::from(b - b'0');
        }
        self.pos += n;
        Some(value)
    }

    /// One or more fraction digits, truncated to milliseconds.
    fn fraction_millis(&mut self) -> Option<i64> {
        let rest = self.bytes.get(self.pos..).unwrap_or_default();
        let n = count_digits(rest);
        if n == 0 {
            return None;
        }
        let mut millis = 0;
        for i in 0..3 {
            let digit = rest
                .get(i)
                .filter(|_| i < n)
                .map_or(0, |b| i64::from(b - b'0'));
            millis = millis * 10 + digit;
        }
        self.pos += n;
        Some(millis)
    }

    fn at_end(&self) -> bool {
        self.pos == self.bytes.len()
    }
}

/// The ECMAScript date-time string format (with V8's any-length fraction).
fn iso_date_time(text: &str) -> Option<i64> {
    let mut c = Cursor::new(text);
    let mut f = Fields {
        month: 1,
        day: 1,
        ..Fields::default()
    };
    f.year = match c.sign() {
        Some(sign) => {
            let y = c.digits(6)?;
            if sign < 0 && y == 0 {
                return None; // -000000 is not a year (ECMA-262 §21.4.1.32.1)
            }
            sign * y
        }
        None => c.digits(4)?,
    };
    if c.eat(b'-') {
        f.month = c.digits(2)?;
        if c.eat(b'-') {
            f.day = c.digits(2)?;
        }
    }
    if c.eat(b'T') {
        read_time(&mut c, &mut f)?;
        if c.eat(b'Z') {
            f.offset_minutes = Some(0);
        } else if let Some(sign) = c.sign() {
            let hours = c.digits(2)?;
            if !c.eat(b':') {
                return None;
            }
            let minutes = c.digits(2)?;
            f.offset_minutes = Some(zone_offset(sign, hours, minutes)?);
        }
    } else {
        // Date-only forms are UTC in JavaScript.
        f.offset_minutes = Some(0);
    }
    if !c.at_end() {
        return None;
    }
    f.to_millis()
}

/// `HH:mm[:ss[.fff]]` into `f`.
fn read_time(c: &mut Cursor<'_>, f: &mut Fields) -> Option<()> {
    f.hour = c.digits(2)?;
    if !c.eat(b':') {
        return None;
    }
    f.minute = c.digits(2)?;
    if c.eat(b':') {
        f.second = c.digits(2)?;
        if c.eat(b'.') {
            f.millis = c.fraction_millis()?;
        }
    }
    Some(())
}

fn zone_offset(sign: i64, hours: i64, minutes: i64) -> Option<i64> {
    ((0..=23).contains(&hours) && (0..=59).contains(&minutes))
        .then_some(sign * (hours * 60 + minutes))
}

/// A token of a legacy date string.
#[derive(Debug, Clone, PartialEq, Eq)]
enum Token {
    /// A run of letters, lower-cased.
    Word(String),
    /// A run of digits: value and length.
    Number(i64, usize),
    Colon,
    Dot,
    Plus,
    Minus,
}

fn tokenize(text: &str) -> Option<Vec<Token>> {
    let bytes = text.as_bytes();
    let mut out = Vec::new();
    let mut i = 0;
    while let Some(&b) = bytes.get(i) {
        match b {
            b'a'..=b'z' | b'A'..=b'Z' => {
                let start = i;
                while bytes.get(i).is_some_and(u8::is_ascii_alphabetic) {
                    i += 1;
                }
                out.push(Token::Word(text.get(start..i)?.to_ascii_lowercase()));
            }
            b'0'..=b'9' => {
                let start = i;
                while bytes.get(i).is_some_and(u8::is_ascii_digit) {
                    i += 1;
                }
                let digits = text.get(start..i)?;
                if digits.len() > 9 {
                    return None;
                }
                out.push(Token::Number(digits.parse().ok()?, digits.len()));
            }
            b'(' => {
                // A parenthesised comment (`(Central European Summer Time)`), as V8 skips it.
                let close = bytes.get(i..)?.iter().position(|&b| b == b')')?;
                i += close + 1;
            }
            b':' => {
                out.push(Token::Colon);
                i += 1;
            }
            b'.' => {
                out.push(Token::Dot);
                i += 1;
            }
            b'+' => {
                out.push(Token::Plus);
                i += 1;
            }
            b'-' => {
                out.push(Token::Minus);
                i += 1;
            }
            b',' | b' ' | b'\t' | b'\n' | b'\r' => i += 1,
            _ => return None,
        }
    }
    Some(out)
}

const MONTHS: [&str; 12] = [
    "jan", "feb", "mar", "apr", "may", "jun", "jul", "aug", "sep", "oct", "nov", "dec",
];

fn month_of(word: &str) -> Option<i64> {
    let prefix = word.get(..3)?;
    MONTHS
        .iter()
        .position(|m| *m == prefix)
        .and_then(|i| i64::try_from(i + 1).ok())
}

/// Offset in minutes of a zone name.
fn named_zone(word: &str) -> Option<i64> {
    Some(match word {
        "gmt" | "utc" | "ut" | "z" => 0,
        "edt" => -4 * 60,
        "est" | "cdt" => -5 * 60,
        "cst" | "mdt" => -6 * 60,
        "mst" | "pdt" => -7 * 60,
        "pst" => -8 * 60,
        _ => return None,
    })
}

/// Two-digit years as V8 reads them: 0 to 49 are 20xx, 50 to 99 are 19xx.
fn full_year(value: i64) -> i64 {
    match value {
        0..=49 => value + 2000,
        50..=99 => value + 1900,
        _ => value,
    }
}

/// V8 reads an ECMAScript date prefix first and hands the rest to its legacy parser: a date
/// followed by `T`/`t` must continue with an ECMAScript time and zone (lower-case `t` and `z`
/// and a colon-less `+hhmm` offset are accepted there), a date followed by white space
/// continues in legacy mode.
fn es_prefixed(text: &str) -> Prefixed {
    es_prefix_parse(text).unwrap_or(Prefixed::No)
}

/// What [`es_prefixed`] found.
enum Prefixed {
    /// `text` does not start with an ECMAScript date: the legacy parser reads it from the
    /// start.
    No,
    /// `text` starts with an ECMAScript date; this is the whole result.
    Parsed(Option<i64>),
}

/// [`es_prefixed`]; `None` is [`Prefixed::No`].
fn es_prefix_parse(text: &str) -> Option<Prefixed> {
    let mut c = Cursor::new(text);
    let mut f = Fields {
        month: 1,
        day: 1,
        ..Fields::default()
    };
    f.year = match c.sign() {
        Some(sign) => {
            let y = c.digits(6)?;
            if sign < 0 && y == 0 {
                return Some(Prefixed::Parsed(None));
            }
            sign * y
        }
        None => c.digits(4)?,
    };
    let mut full_date = false;
    if c.eat(b'-') {
        f.month = c.digits(2)?;
        if c.eat(b'-') {
            f.day = c.digits(2)?;
            full_date = true;
        }
    }
    match c.peek() {
        Some(b'T' | b't') => {
            c.pos += 1;
            Some(Prefixed::Parsed(es_time_and_zone(&mut c, f)))
        }
        // Only a complete `YYYY-MM-DD` continues in legacy mode; `2015 Oct 21` is read by the
        // legacy parser from the start.
        Some(b) if b.is_ascii_whitespace() && full_date => {
            let rest = text.get(c.pos..)?;
            Some(Prefixed::Parsed(legacy_date(rest, Some(f))))
        }
        _ => None,
    }
}

/// The time and zone after an ECMAScript date prefix and its `T`.
fn es_time_and_zone(c: &mut Cursor<'_>, mut f: Fields) -> Option<i64> {
    read_time(c, &mut f)?;
    if c.eat(b'Z') || c.eat(b'z') {
        f.offset_minutes = Some(0);
    } else if let Some(sign) = c.sign() {
        let hours = c.digits(2)?;
        c.eat(b':');
        let minutes = c.digits(2)?;
        f.offset_minutes = Some(zone_offset(sign, hours, minutes)?);
    }
    if !c.at_end() {
        return None;
    }
    f.to_millis()
}

/// V8's legacy date parser, for the forms listed on [`date_parse`]. `preset` is a date already
/// read by [`es_prefixed`]; then `text` may only add a time and a zone.
fn legacy_date(text: &str, preset: Option<Fields>) -> Option<i64> {
    let tokens = tokenize(text)?;
    let mut f = preset.unwrap_or_default();
    let mut month: Option<i64> = preset.map(|p| p.month);
    let mut numbers: Vec<i64> = Vec::new();
    let mut have_time = false;
    let mut numeric_date = preset.is_some();
    let mut seen_number = preset.is_some();
    let mut i = 0;
    while let Some(token) = tokens.get(i) {
        match token {
            Token::Word(word) => {
                if let Some(m) = month_of(word).filter(|_| month.is_none()) {
                    month = Some(m);
                } else if let Some(offset) = named_zone(word) {
                    f.offset_minutes = Some(offset);
                } else if have_time && (word == "am" || word == "pm") {
                    f.hour = match (word.as_str(), f.hour) {
                        ("am", 12) => 0,
                        ("pm", h) if h < 12 => h + 12,
                        (_, h) => h,
                    };
                } else if seen_number {
                    // V8 ignores unknown words (weekdays included) only before the first
                    // number.
                    return None;
                }
                i += 1;
            }
            Token::Number(value, len) => {
                seen_number = true;
                if tokens.get(i + 1) == Some(&Token::Colon) && !have_time {
                    // HH:mm[:ss[.fff]]
                    i = legacy_time(&tokens, i, &mut f)?;
                    have_time = true;
                } else if *len == 4
                    && numbers.is_empty()
                    && month.is_none()
                    && tokens.get(i + 1) == Some(&Token::Minus)
                {
                    // `YYYY-M-D`, one or two digits for month and day.
                    let (Some(Token::Number(m, _)), Some(Token::Minus), Some(Token::Number(d, _))) =
                        (tokens.get(i + 2), tokens.get(i + 3), tokens.get(i + 4))
                    else {
                        return None;
                    };
                    f.year = *value;
                    month = Some(*m);
                    f.day = *d;
                    numeric_date = true;
                    i += 5;
                } else if tokens.get(i + 1) == Some(&Token::Minus)
                    && matches!(tokens.get(i + 2), Some(Token::Word(_)))
                    && month.is_none()
                {
                    // RFC 850 `DD-Mon-YY`.
                    let (Some(Token::Word(word)), Some(Token::Minus), Some(Token::Number(y, _))) =
                        (tokens.get(i + 2), tokens.get(i + 3), tokens.get(i + 4))
                    else {
                        return None;
                    };
                    month = Some(month_of(word)?);
                    numbers.push(*value);
                    numbers.push(*y);
                    i += 5;
                } else {
                    numbers.push(*value);
                    i += 1;
                }
            }
            Token::Plus | Token::Minus if have_time || f.offset_minutes.is_some() => {
                let sign = if *token == Token::Plus { 1 } else { -1 };
                let base = f.offset_minutes.unwrap_or(0);
                let (offset, next) = numeric_zone(&tokens, i + 1, sign)?;
                f.offset_minutes = Some(base + offset);
                i = next;
            }
            _ => return None,
        }
    }
    f.month = month?;
    if numeric_date {
        if !numbers.is_empty() {
            return None;
        }
    } else {
        let [first, second] = numbers.as_slice() else {
            return None;
        };
        // A first number above 31 is the year (`2015 Oct 21`).
        let (day, year) = if *first > 31 {
            (*second, *first)
        } else {
            (*first, *second)
        };
        f.day = day;
        f.year = full_year(year);
    }
    f.to_millis()
}

/// Reads `HH:mm[:ss[.fff]]` starting at token `i`; returns the index after it.
fn legacy_time(tokens: &[Token], mut i: usize, f: &mut Fields) -> Option<usize> {
    let Some(Token::Number(hour, _)) = tokens.get(i) else {
        return None;
    };
    let (Some(Token::Colon), Some(Token::Number(minute, _))) =
        (tokens.get(i + 1), tokens.get(i + 2))
    else {
        return None;
    };
    f.hour = *hour;
    f.minute = *minute;
    i += 3;
    if tokens.get(i) == Some(&Token::Colon) {
        let Some(Token::Number(second, _)) = tokens.get(i + 1) else {
            return None;
        };
        f.second = *second;
        i += 2;
        if tokens.get(i) == Some(&Token::Dot) {
            let Some(Token::Number(fraction, len)) = tokens.get(i + 1) else {
                return None;
            };
            f.millis = match len {
                1 => fraction * 100,
                2 => fraction * 10,
                3 => *fraction,
                n => fraction / 10_i64.pow(u32::try_from(n - 3).ok()?),
            };
            i += 2;
        }
    }
    Some(i)
}

/// `+HHMM`, `+HH:MM` or `+H` after a sign at token `i`; returns the offset and the next index.
fn numeric_zone(tokens: &[Token], i: usize, sign: i64) -> Option<(i64, usize)> {
    let Some(Token::Number(value, len)) = tokens.get(i) else {
        return None;
    };
    if tokens.get(i + 1) == Some(&Token::Colon) {
        let Some(Token::Number(minutes, 2)) = tokens.get(i + 2) else {
            return None;
        };
        return Some((zone_offset(sign, *value, *minutes)?, i + 3));
    }
    let (hours, minutes) = if *len <= 2 {
        (*value, 0)
    } else {
        (*value / 100, *value % 100)
    };
    Some((zone_offset(sign, hours, minutes)?, i + 1))
}

#[cfg(test)]
mod tests;
