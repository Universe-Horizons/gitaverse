//! Parser for `gpg --with-colons` listings of secret keys (`doc/DETAILS` in the gpg sources).
//! Port of `packages/adapter-gpg/src/colons.ts`.
//!
//! Record layout used here (1-based fields, `:` separated):
//!
//! - `sec` / `ssb`: 2 validity, 3 length, 4 algorithm id, 5 long key id, 6 created, 7 expires,
//!   12 capabilities, 17 curve name;
//! - `fpr`: 10 fingerprint (belongs to the closest preceding `sec`/`ssb`);
//! - `uid`: 2 validity, 10 user id (`\xHH` escaped).
//!
//! Every other record type (`pub`, `sub`, `grp`, `tru`, `cfg`, `sig`, ...) is ignored.

use gitaverse_kernel::{AppError, ErrorCode, Message, Result};
use gitaverse_ports::{GpgKey, GpgValidity};

use crate::js::decode_utf8;

struct Builder {
    key_id: String,
    fingerprint: Option<String>,
    user_ids: Vec<String>,
    revoked_user_ids: Vec<String>,
    algorithm: String,
    created: i64,
    expires: Option<i64>,
    can_sign: bool,
    validity: GpgValidity,
}

#[derive(Clone, Copy, PartialEq, Eq)]
enum Section {
    Primary,
    Sub,
    Skip,
}

fn parse_error(line: usize, what: String) -> AppError {
    let line = u64::try_from(line).unwrap_or(u64::MAX);
    AppError::new(
        ErrorCode::ParseError,
        Message::new(
            "error.gpg.parse",
            "Unexpected gpg output (line {line}): {what}.",
        )
        .with_param("line", line)
        .with_param("what", what),
    )
    .with_detail("line", line)
}

fn is_hex_of_len(s: &str, min: usize, max: usize) -> bool {
    (min..=max).contains(&s.len()) && s.bytes().all(|b| b.is_ascii_hexdigit())
}

fn is_digits(s: &str) -> bool {
    !s.is_empty() && s.bytes().all(|b| b.is_ascii_digit())
}

fn hex_value(b: u8) -> Option<u8> {
    match b {
        b'0'..=b'9' => Some(b - b'0'),
        b'a'..=b'f' => Some(b - b'a' + 10),
        b'A'..=b'F' => Some(b - b'A' + 10),
        _ => None,
    }
}

/// Decodes the `\xHH` escapes gpg uses for `:`, `\` and control characters, then reads UTF-8
/// (lossily, like `TextDecoder`). Malformed escapes are kept verbatim.
pub(crate) fn unescape_colons(field: &str) -> String {
    if !field.contains("\\x") {
        return field.to_owned();
    }
    let raw = field.as_bytes();
    let mut bytes = Vec::with_capacity(raw.len());
    let mut i = 0;
    while let Some(&b) = raw.get(i) {
        if b == b'\\'
            && raw.get(i + 1) == Some(&b'x')
            && let (Some(hi), Some(lo)) = (
                raw.get(i + 2).copied().and_then(hex_value),
                raw.get(i + 3).copied().and_then(hex_value),
            )
        {
            bytes.push(hi * 16 + lo);
            i += 4;
            continue;
        }
        bytes.push(b);
        i += 1;
    }
    decode_utf8(&bytes)
}

fn validity_of(flag: Option<&str>) -> GpgValidity {
    match flag.and_then(|f| f.chars().next()) {
        Some('r') => GpgValidity::Revoked,
        Some('e') => GpgValidity::Expired,
        Some('i' | 'd') => GpgValidity::Invalid,
        Some('u' | 'f' | 'm' | 'n') => GpgValidity::Valid,
        _ => GpgValidity::Unknown,
    }
}

/// Days from 1970-01-01 to the given proleptic Gregorian date (month 1..=12).
fn days_from_civil(year: i64, month: i64, day: i64) -> i64 {
    let y = if month <= 2 { year - 1 } else { year };
    let era = y.div_euclid(400);
    let yoe = y - era * 400;
    let mp = (month + 9) % 12;
    let doy = (153 * mp + 2) / 5 + day - 1;
    let doe = yoe * 365 + yoe / 4 - yoe / 100 + doy;
    era * 146_097 + doe - 719_468
}

/// `Date.UTC(year, month0, day, hours, minutes, seconds) / 1000` for the integer arguments the
/// ISO form can hold: out-of-range parts carry over, and years 0 to 99 mean 1900 to 1999.
fn date_utc_seconds(parts: [i64; 6]) -> i64 {
    let [year, month, day, hours, minutes, seconds] = parts;
    let year = if (0..=99).contains(&year) {
        year + 1900
    } else {
        year
    };
    let months = year * 12 + (month - 1);
    let days = days_from_civil(months.div_euclid(12), months.rem_euclid(12) + 1, 1) + day - 1;
    days * 86_400 + hours * 3_600 + minutes * 60 + seconds
}

/// Epoch seconds, or the ISO form `YYYYMMDDTHHMMSS` (UTC) older gpg versions print.
fn parse_time(field: Option<&str>) -> Option<i64> {
    let field = field.filter(|f| !f.is_empty())?;
    if is_digits(field) {
        // A value beyond i64 has no `GpgKey` representation: it counts as unparsable.
        return field.parse().ok();
    }
    let b = field.as_bytes();
    if b.len() != 15 || b.get(8) != Some(&b'T') {
        return None;
    }
    let digits = |range: std::ops::Range<usize>| -> Option<i64> {
        field.get(range).filter(|s| is_digits(s))?.parse().ok()
    };
    Some(date_utc_seconds([
        digits(0..4)?,
        digits(4..6)?,
        digits(6..8)?,
        digits(9..11)?,
        digits(11..13)?,
        digits(13..15)?,
    ]))
}

fn algorithm_name(id: Option<&str>, length: Option<&str>, curve: Option<&str>) -> String {
    let bits = length.filter(|l| is_digits(l) && *l != "0").unwrap_or("");
    let c = curve.filter(|c| !c.is_empty()).map(str::to_lowercase);
    match id.unwrap_or("") {
        "1" | "2" | "3" => format!("rsa{bits}"),
        "16" | "20" => format!("elgamal{bits}"),
        "17" => format!("dsa{bits}"),
        "18" => c.unwrap_or_else(|| "ecdh".to_owned()),
        "19" => c.unwrap_or_else(|| "ecdsa".to_owned()),
        "22" => c.unwrap_or_else(|| "eddsa".to_owned()),
        _ => c.unwrap_or_else(|| format!("algo{}", id.unwrap_or("0"))),
    }
}

fn finish(b: Builder, line: usize) -> Result<GpgKey> {
    let Some(fingerprint) = b.fingerprint else {
        return Err(parse_error(
            line,
            format!("key {} has no fpr record", b.key_id),
        ));
    };
    Ok(GpgKey {
        key_id: b.key_id,
        fingerprint,
        // A revoked key has only revoked user ids; they are still the best label for it.
        user_ids: if b.user_ids.is_empty() {
            b.revoked_user_ids
        } else {
            b.user_ids
        },
        algorithm: b.algorithm,
        created: b.created,
        expires: b.expires,
        can_sign: b.can_sign,
        validity: b.validity,
    })
}

/// Parses the stdout of `gpg --with-colons --fixed-list-mode --fingerprint --list-secret-keys`.
///
/// - empty input yields an empty list; CRLF line ends are accepted;
/// - `can_sign` is true when the primary key or a usable (not revoked, expired or invalid)
///   subkey has the signing capability;
/// - revoked user ids are dropped unless every user id is revoked; gpg's order is kept;
/// - expired and revoked state is taken from gpg's validity flag, never recomputed from a
///   clock.
///
/// # Errors
///
/// `ParseError` for a malformed `sec` record or a key without fingerprint.
pub fn parse_colons(stdout: &str) -> Result<Vec<GpgKey>> {
    let mut keys = Vec::new();
    let mut current: Option<Builder> = None;
    let mut section = Section::Skip;
    let mut start_line = 0;

    let flush = |current: &mut Option<Builder>, keys: &mut Vec<GpgKey>, line: usize| {
        if let Some(b) = current.take() {
            keys.push(finish(b, line)?);
        }
        Ok::<(), AppError>(())
    };

    for (i, line) in stdout.split('\n').enumerate() {
        let text = line.strip_suffix('\r').unwrap_or(line);
        if text.is_empty() {
            continue;
        }
        let f: Vec<&str> = text.split(':').collect();
        let field = |n: usize| f.get(n).copied();
        match f.first().copied().unwrap_or("") {
            "sec" => {
                flush(&mut current, &mut keys, start_line)?;
                let key_id = field(4).unwrap_or("");
                let created = parse_time(field(5));
                if !is_hex_of_len(key_id, 8, 40) {
                    return Err(parse_error(i + 1, "bad key id in sec record".to_owned()));
                }
                let Some(created) = created else {
                    return Err(parse_error(
                        i + 1,
                        "bad creation time in sec record".to_owned(),
                    ));
                };
                current = Some(Builder {
                    key_id: key_id.to_ascii_uppercase(),
                    fingerprint: None,
                    user_ids: Vec::new(),
                    revoked_user_ids: Vec::new(),
                    algorithm: algorithm_name(field(3), field(2), field(16)),
                    created,
                    expires: parse_time(field(6)),
                    can_sign: field(11).unwrap_or("").contains('s'),
                    validity: validity_of(field(1)),
                });
                start_line = i + 1;
                section = Section::Primary;
            }
            "ssb" => {
                let Some(b) = current.as_mut() else { continue };
                section = Section::Sub;
                let usable = !matches!(
                    validity_of(field(1)),
                    GpgValidity::Revoked | GpgValidity::Expired | GpgValidity::Invalid
                );
                if usable && field(11).unwrap_or("").contains('s') {
                    b.can_sign = true;
                }
            }
            "fpr" => {
                // Only the primary key's fingerprint is kept; the first one wins.
                if let Some(b) = current.as_mut()
                    && section == Section::Primary
                    && b.fingerprint.is_none()
                {
                    let fpr = field(9).unwrap_or("");
                    if is_hex_of_len(fpr, 16, 64) {
                        b.fingerprint = Some(fpr.to_ascii_uppercase());
                    }
                }
            }
            "uid" => {
                let Some(b) = current.as_mut() else { continue };
                let raw = field(9).unwrap_or("");
                if raw.is_empty() {
                    continue;
                }
                let target = if validity_of(field(1)) == GpgValidity::Revoked {
                    &mut b.revoked_user_ids
                } else {
                    &mut b.user_ids
                };
                target.push(unescape_colons(raw));
            }
            "pub" => {
                flush(&mut current, &mut keys, start_line)?;
                section = Section::Skip;
            }
            _ => {}
        }
    }
    flush(&mut current, &mut keys, start_line)?;
    Ok(keys)
}

#[cfg(test)]
mod props;
#[cfg(test)]
mod tests;
