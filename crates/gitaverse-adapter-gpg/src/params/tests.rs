//! Port of the `renderKeyParameters` cases of `gpg-cli.test.ts`.

use gitaverse_kernel::{ErrorCode, Secret};
use gitaverse_ports::{GpgAlgorithm, GpgKeySpec};

use super::render_key_parameters;

fn base() -> GpgKeySpec {
    GpgKeySpec {
        name: "Ann".to_owned(),
        email: "ann@example.org".to_owned(),
        ..GpgKeySpec::default()
    }
}

fn render(spec: &GpgKeySpec) -> String {
    match render_key_parameters(spec) {
        Ok(text) => text,
        Err(e) => panic!("expected Ok, got {:?}", e.code()),
    }
}

fn code(spec: &GpgKeySpec) -> ErrorCode {
    match render_key_parameters(spec) {
        Ok(_) => panic!("expected Err"),
        Err(e) => e.code(),
    }
}

#[test]
fn renders_an_ed25519_key_with_an_encryption_subkey_by_default() {
    assert_eq!(
        render(&base()),
        [
            "Key-Type: EDDSA",
            "Key-Curve: ed25519",
            "Key-Usage: sign",
            "Subkey-Type: ECDH",
            "Subkey-Curve: cv25519",
            "Subkey-Usage: encrypt",
            "Name-Real: Ann",
            "Name-Email: ann@example.org",
            "Expire-Date: 0",
            "%no-protection",
            "%commit",
            "",
        ]
        .join("\n")
    );
}

#[test]
fn renders_rsa_algorithms() {
    for (algorithm, bits) in [
        (GpgAlgorithm::Rsa3072, "3072"),
        (GpgAlgorithm::Rsa4096, "4096"),
    ] {
        let text = render(&GpgKeySpec {
            algorithm,
            ..base()
        });
        assert!(text.contains("Key-Type: RSA\n"));
        assert!(text.contains(&format!("Key-Length: {bits}\n")));
        assert!(text.contains(&format!("Subkey-Length: {bits}\n")));
    }
}

#[test]
fn renders_the_expiry_in_days_null_and_absent_mean_never() {
    let with = |d: Option<u32>| {
        render(&GpgKeySpec {
            expires_in_days: d,
            ..base()
        })
    };
    assert!(with(Some(365)).contains("Expire-Date: 365d\n"));
    assert!(with(None).contains("Expire-Date: 0\n"));
}

#[test]
fn rejects_bad_expiry_values() {
    // -1, 1.5, NaN and Infinity have no `u32` representation.
    for d in [0, 36_501, u32::MAX] {
        let spec = GpgKeySpec {
            expires_in_days: Some(d),
            ..base()
        };
        assert_eq!(code(&spec), ErrorCode::InvalidArgument, "{d}");
    }
    let edge = GpgKeySpec {
        expires_in_days: Some(36_500),
        ..base()
    };
    assert!(render(&edge).contains("Expire-Date: 36500d\n"));
}

#[test]
fn keeps_unicode_and_spaces_in_names_and_trims_surrounding_whitespace() {
    let text = render(&GpgKeySpec {
        name: "  Álvaro  Núñez ".to_owned(),
        email: " a@b.org ".to_owned(),
        comment: Some(" ünï ".to_owned()),
        ..GpgKeySpec::default()
    });
    assert!(text.contains("Name-Real: Álvaro  Núñez\n"));
    assert!(text.contains("Name-Comment: ünï\n"));
    assert!(text.contains("Name-Email: a@b.org\n"));
}

#[test]
fn omits_an_empty_comment() {
    let text = render(&GpgKeySpec {
        comment: Some("   ".to_owned()),
        ..base()
    });
    assert!(!text.contains("Name-Comment"));
}

#[test]
fn rejects_parameter_injection_through_any_field() {
    for bad in ["x\ny", "x\ry", "x\0y"] {
        let specs = [
            GpgKeySpec {
                name: bad.to_owned(),
                ..base()
            },
            GpgKeySpec {
                comment: Some(bad.to_owned()),
                ..base()
            },
            GpgKeySpec {
                name: "A".to_owned(),
                email: format!("{bad}@b.org"),
                ..GpgKeySpec::default()
            },
            GpgKeySpec {
                passphrase: Some(Secret::new(bad)),
                ..base()
            },
        ];
        for spec in &specs {
            assert_eq!(code(spec), ErrorCode::InvalidArgument, "{bad:?}");
        }
    }
    let parens = GpgKeySpec {
        comment: Some("a (b)".to_owned()),
        ..base()
    };
    assert_eq!(code(&parens), ErrorCode::InvalidArgument);
}

#[test]
fn rejects_empty_and_whitespace_padded_passphrases_gpg_would_silently_trim_them() {
    for p in ["", " x", "x ", "\tx"] {
        let spec = GpgKeySpec {
            passphrase: Some(Secret::new(p)),
            ..base()
        };
        assert_eq!(code(&spec), ErrorCode::InvalidArgument, "{p:?}");
    }
    let ok = GpgKeySpec {
        passphrase: Some(Secret::new("a b:c%d")),
        ..base()
    };
    assert!(render(&ok).contains("Passphrase: a b:c%d\n"));
}

// `rejects an unknown algorithm` is waived: `GpgAlgorithm` is a closed enum, so no unknown
// algorithm can be passed. This checks the error shape of the field errors instead.
#[test]
fn invalid_spec_errors_name_the_field() {
    let e = render_key_parameters(&GpgKeySpec {
        email: "not-an-email".to_owned(),
        ..base()
    })
    .unwrap_err();
    assert_eq!(e.message().key, "error.gpg.invalidSpec");
    assert_eq!(
        e.details().get("field").and_then(|v| v.as_str()),
        Some("email")
    );
    assert!(!e.is_retryable());
}
