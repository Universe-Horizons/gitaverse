//! Web platform pieces the adapters build requests with: `URLSearchParams`, WHATWG origins,
//! base64 (`btoa`) and `Authorization` header values.

use gitaverse_kernel::Secret;
use url::Url;

/// `new URLSearchParams(pairs).toString()`: `application/x-www-form-urlencoded` serialisation
/// (WHATWG URL §5.2), so spaces become `+` and only `A-Z a-z 0-9 * - . _` stay unencoded. An
/// empty list gives the empty string.
pub fn search_params<'a>(pairs: impl IntoIterator<Item = (&'a str, &'a str)>) -> String {
    url::form_urlencoded::Serializer::new(String::new())
        .extend_pairs(pairs)
        .finish()
}

/// `new URL(url).origin` (WHATWG ASCII serialisation: scheme, host and non-default port), or
/// `None` when `url` does not parse. Opaque origins serialise as `"null"`, as in JavaScript.
pub fn origin(url: &str) -> Option<String> {
    Url::parse(url)
        .ok()
        .map(|u| u.origin().ascii_serialization())
}

/// Whether `a` and `b` parse and have the same origin (TS `new URL(a).origin ===
/// new URL(b).origin`, which the adapters check before sending a token to a redirect target).
pub fn same_origin(a: &str, b: &str) -> bool {
    matches!((origin(a), origin(b)), (Some(x), Some(y)) if x == y)
}

/// Standard base64 with padding (RFC 4648 §4), the `btoa` of the TS adapters applied to the
/// UTF-8 bytes of a string.
pub fn base64(bytes: &[u8]) -> String {
    const ALPHABET: &[u8; 64] = b"ABCDEFGHIJKLMNOPQRSTUVWXYZabcdefghijklmnopqrstuvwxyz0123456789+/";
    let mut out = String::with_capacity(bytes.len().div_ceil(3) * 4);
    for chunk in bytes.chunks(3) {
        let b0 = chunk.first().copied().unwrap_or(0);
        let b1 = chunk.get(1).copied();
        let b2 = chunk.get(2).copied();
        let n = (usize::from(b0) << 16)
            | (usize::from(b1.unwrap_or(0)) << 8)
            | usize::from(b2.unwrap_or(0));
        let sextet = |shift: u32| char::from(ALPHABET[(n >> shift) & 63]);
        out.push(sextet(18));
        out.push(sextet(12));
        out.push(if b1.is_some() { sextet(6) } else { '=' });
        out.push(if b2.is_some() { sextet(0) } else { '=' });
    }
    out
}

/// `Basic <base64(credentials)>` as a [`Secret`], for a `user:password` (or `:token`) string
/// (TS Bitbucket Cloud and Azure `authorization`).
pub fn basic_authorization(credentials: &str) -> Secret {
    Secret::new(format!("Basic {}", base64(credentials.as_bytes())))
}

/// `<scheme> <token>` as a [`Secret`] (`Bearer` for GitHub, GitLab and OAuth tokens, `token`
/// for Gitea).
pub fn token_authorization(scheme: &str, token: &str) -> Secret {
    Secret::new(format!("{scheme} {token}"))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn search_params_serialise_like_url_search_params() {
        assert_eq!(
            search_params([("q", "a b*c-d._e~f+g/h&i=j é"), ("x", "")]),
            "q=a+b*c-d._e%7Ef%2Bg%2Fh%26i%3Dj+%C3%A9&x="
        );
        assert_eq!(search_params([]), "");
        assert_eq!(search_params([("a b", "1"), ("a b", "2")]), "a+b=1&a+b=2");
    }

    #[test]
    fn origins_follow_whatwg() {
        assert_eq!(
            origin("https://API.github.com:443/x?y").as_deref(),
            Some("https://api.github.com")
        );
        assert_eq!(origin("http://h:8080/").as_deref(), Some("http://h:8080"));
        assert_eq!(origin("mailto:x@y").as_deref(), Some("null"));
        assert_eq!(origin("not a url"), None);
        assert!(same_origin("https://h/a", "https://h:443/b"));
        assert!(same_origin("https://u:p@h/a", "https://h/b"));
        assert!(!same_origin("https://h/a", "http://h/a"));
        assert!(!same_origin("https://h/a", "https://h.evil/a"));
        assert!(!same_origin("https://h/a", "::"));
    }

    #[test]
    fn base64_matches_btoa() {
        assert_eq!(base64(b""), "");
        assert_eq!(base64(b"f"), "Zg==");
        assert_eq!(base64(b"fo"), "Zm8=");
        assert_eq!(base64(b"foo"), "Zm9v");
        assert_eq!(base64(b"foob"), "Zm9vYg==");
        assert_eq!(base64("user:pässwörd".as_bytes()), "dXNlcjpww6Rzc3fDtnJk");
        assert_eq!(base64(&[0xff, 0xfe, 0xfd]), "//79");
    }

    #[test]
    fn authorization_values_are_secrets() {
        let basic = basic_authorization(":pat-value-123");
        assert_eq!(basic.expose(), "Basic OnBhdC12YWx1ZS0xMjM=");
        assert_eq!(format!("{basic:?}"), "Secret(***)");
        assert_eq!(token_authorization("Bearer", "t0k").expose(), "Bearer t0k");
        assert_eq!(token_authorization("token", "t0k").expose(), "token t0k");
    }
}
