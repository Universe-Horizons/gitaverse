//! Validation of a [`GpgKeySpec`] and the gpg batch parameter file it renders to (the
//! `renderKeyParameters` of `packages/adapter-gpg/src/gpg-cli.ts`).

use gitaverse_kernel::{AppError, ErrorCode, Message, Result};
use gitaverse_ports::{GpgAlgorithm, GpgKeySpec};

use crate::js::{is_js_whitespace, js_trim};

/// Longest accepted expiry, in days (100 years).
const MAX_EXPIRY_DAYS: u32 = 36_500;

fn invalid(field: &'static str, why: &'static str) -> AppError {
    AppError::new(
        ErrorCode::InvalidArgument,
        Message::new(
            "error.gpg.invalidSpec",
            "Cannot create a key: {field} {why}.",
        )
        .with_param("field", field)
        .with_param("why", why),
    )
    .with_detail("field", field)
}

fn has_line_break(s: &str) -> bool {
    s.contains(['\r', '\n', '\0'])
}

/// `^[^\s@<>]+@[^\s@<>]+$`.
fn is_email(s: &str) -> bool {
    let plain = |part: &str| {
        !part.is_empty()
            && !part
                .chars()
                .any(|c| is_js_whitespace(c) || matches!(c, '@' | '<' | '>'))
    };
    s.split_once('@')
        .is_some_and(|(local, domain)| plain(local) && plain(domain))
}

/// Validates a key spec and renders the gpg batch parameter file, or the reason it is unusable.
/// The rendered text contains the passphrase: it is written to gpg's stdin and nowhere else.
pub(crate) fn render_key_parameters(spec: &GpgKeySpec) -> Result<String> {
    let name = js_trim(&spec.name);
    let email = js_trim(&spec.email);
    let comment = spec.comment.as_deref().map(js_trim);
    if name.is_empty() {
        return Err(invalid("name", "must not be empty"));
    }
    if email.is_empty() {
        return Err(invalid("email", "must not be empty"));
    }
    for (field, value) in [
        ("name", name),
        ("email", email),
        ("comment", comment.unwrap_or("")),
    ] {
        if has_line_break(value) {
            return Err(invalid(field, "must be a single line"));
        }
    }
    if !is_email(email) {
        return Err(invalid("email", "is not an email address"));
    }
    if name.contains(['<', '>', '(', ')']) {
        return Err(invalid("name", "must not contain <, >, ( or )"));
    }
    if comment.is_some_and(|c| c.contains(['(', ')'])) {
        return Err(invalid("comment", "must not contain ( or )"));
    }
    let days = spec.expires_in_days;
    if days.is_some_and(|d| !(1..=MAX_EXPIRY_DAYS).contains(&d)) {
        return Err(invalid(
            "expiresInDays",
            "must be a whole number of days between 1 and 36500",
        ));
    }
    let pass = spec
        .passphrase
        .as_ref()
        .map(gitaverse_kernel::Secret::expose);
    if let Some(p) = pass
        && (p.is_empty() || has_line_break(p) || p != js_trim(p))
    {
        return Err(invalid(
            "passphrase",
            "must be non-empty, single-line and without surrounding whitespace",
        ));
    }

    let mut lines: Vec<String> = Vec::new();
    match spec.algorithm {
        GpgAlgorithm::Ed25519 => lines.extend(
            [
                "Key-Type: EDDSA",
                "Key-Curve: ed25519",
                "Key-Usage: sign",
                "Subkey-Type: ECDH",
                "Subkey-Curve: cv25519",
                "Subkey-Usage: encrypt",
            ]
            .map(str::to_owned),
        ),
        GpgAlgorithm::Rsa3072 | GpgAlgorithm::Rsa4096 => {
            let bits = if spec.algorithm == GpgAlgorithm::Rsa3072 {
                "3072"
            } else {
                "4096"
            };
            lines.extend([
                "Key-Type: RSA".to_owned(),
                format!("Key-Length: {bits}"),
                "Key-Usage: sign".to_owned(),
                "Subkey-Type: RSA".to_owned(),
                format!("Subkey-Length: {bits}"),
                "Subkey-Usage: encrypt".to_owned(),
            ]);
        }
    }
    lines.push(format!("Name-Real: {name}"));
    if let Some(c) = comment.filter(|c| !c.is_empty()) {
        lines.push(format!("Name-Comment: {c}"));
    }
    lines.push(format!("Name-Email: {email}"));
    lines.push(match days {
        None => "Expire-Date: 0".to_owned(),
        Some(d) => format!("Expire-Date: {d}d"),
    });
    lines.push(match pass {
        None => "%no-protection".to_owned(),
        Some(p) => format!("Passphrase: {p}"),
    });
    lines.push("%commit".to_owned());
    lines.push(String::new());
    Ok(lines.join("\n"))
}

#[cfg(test)]
mod tests;
