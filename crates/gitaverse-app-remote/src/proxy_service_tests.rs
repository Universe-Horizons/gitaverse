//! Port of the pure half of `remote/proxy-service.test.ts` (URL and settings validation, the
//! per-command settings); the configuration reads and writes are in `tests/proxy_lfs.rs`.

use std::path::PathBuf;

use super::*;

fn settings(url: Option<&str>, no_proxy: Option<&str>, ca_info: Option<&str>) -> ProxySettings {
    ProxySettings {
        url: url.map(str::to_owned),
        no_proxy: no_proxy.map(str::to_owned),
        ca_info: ca_info.map(PathBuf::from),
    }
}

#[test]
fn is_valid_proxy_url_accepts_proxy_urls() {
    for url in [
        "http://proxy.test",
        "http://proxy.test:3128",
        "https://proxy.example.com:443/",
        "socks5://127.0.0.1:1080",
        "socks5h://proxy.test:1080",
        "socks4a://p.test:1",
        "http://[::1]:8080",
        "http://proxy-1.corp.test:65535",
    ] {
        assert!(is_valid_proxy_url(url), "{url}");
    }
}

#[test]
fn is_valid_proxy_url_refuses_everything_else() {
    for url in [
        "http://user:fake-pass@proxy.test:3128",
        "http://user@proxy.test",
        "ftp://proxy.test",
        "proxy.test:3128",
        "http://proxy.test:0",
        "http://proxy.test:65536",
        "http://proxy.test:99999",
        "http://proxy.test/path",
        "http://proxy.test?q=1",
        "http://pro xy.test",
        "http://proxy.test\n",
        "-http://proxy.test",
        "",
    ] {
        assert!(!is_valid_proxy_url(url), "{url:?}");
    }
}

#[test]
fn validate_proxy_settings_accepts_a_complete_setting() {
    assert!(
        validate_proxy_settings(&settings(
            Some("http://proxy.test:3128"),
            Some("localhost,127.0.0.1,.corp.test"),
            Some("/etc/ssl/corp.pem"),
        ))
        .is_ok()
    );
    assert!(validate_proxy_settings(&settings(None, None, Some("C:\\certs\\corp.pem"))).is_ok());
    assert!(
        validate_proxy_settings(&settings(None, None, Some("\\\\server\\share\\ca.pem"))).is_ok()
    );
}

#[test]
fn validate_proxy_settings_refuses_invalid_values() {
    for (s, what) in [
        (settings(Some("http://u:p@proxy.test"), None, None), "url"),
        (settings(None, Some("a;rm -rf /"), None), "noProxy"),
        (settings(None, None, Some("relative/ca.pem")), "caInfo"),
        (settings(None, None, Some("/etc/ca\u{0}.pem")), "caInfo"),
        (settings(None, None, Some("")), "caInfo"),
    ] {
        let e = validate_proxy_settings(&s).unwrap_err();
        assert_eq!(e.code(), ErrorCode::InvalidArgument);
        assert_eq!(e.details().get("what").and_then(|v| v.as_str()), Some(what));
    }
}

#[test]
fn configure_sets_replaces_and_clears_the_per_command_settings() {
    let p = ProxyService::new();
    assert_eq!(p.current(), None);
    let proxy = settings(Some("http://proxy.test:3128"), None, None);
    p.configure(Some(&proxy)).unwrap();
    assert_eq!(p.current(), Some(proxy.clone()));
    assert!(
        p.configure(Some(&settings(Some("http://u:p@x.test"), None, None)))
            .is_err()
    );
    assert_eq!(p.current(), Some(proxy));
    p.configure(Some(&ProxySettings::default())).unwrap();
    assert_eq!(p.current(), None);
    p.configure(Some(&settings(None, None, Some("/ca.pem"))))
        .unwrap();
    p.configure(None).unwrap();
    assert_eq!(p.current(), None);
}
