//! Element ids: the constructors of every kind, encoding, cuts, parsing and Mermaid ids.

#![allow(
    clippy::unwrap_used,
    clippy::expect_used,
    clippy::panic,
    reason = "test assertions and helpers outside #[test] functions"
)]

use gitaverse_arch_model::{
    CUT_KEY_LEN, ElementId, ElementKind, MAX_KEY_LEN, RelationKind, mermaid_id,
};

#[test]
fn every_constructor_gives_the_example_of_the_design() {
    let cases = [
        (ElementId::system(), "sys:system", ElementKind::System),
        (ElementId::actor("user"), "act:user", ElementKind::Actor),
        (
            ElementId::actor("developer"),
            "act:developer",
            ElementKind::Actor,
        ),
        (
            ElementId::actor("operator"),
            "act:operator",
            ElementKind::Actor,
        ),
        (
            ElementId::actor("scheduler"),
            "act:scheduler",
            ElementKind::Actor,
        ),
        (
            ElementId::external_product("stripe"),
            "ext:stripe",
            ElementKind::External,
        ),
        (
            ElementId::external_product("sendgrid"),
            "ext:sendgrid",
            ElementKind::External,
        ),
        (
            ElementId::external_product("anthropic-api"),
            "ext:anthropic-api",
            ElementKind::External,
        ),
        (
            ElementId::external_host("api.partner.example"),
            "ext:host/api.partner.example",
            ElementKind::External,
        ),
        (
            ElementId::container("services/api", "api"),
            "ctr:services/api#api",
            ElementKind::Container,
        ),
        (
            ElementId::container("crates/gitaverse-desktop", "gitaverse"),
            "ctr:crates/gitaverse-desktop#gitaverse",
            ElementKind::Container,
        ),
        (
            ElementId::container("compose", "db"),
            "ctr:compose#db",
            ElementKind::Container,
        ),
        (
            ElementId::container("k8s", "ingress"),
            "ctr:k8s#ingress",
            ElementKind::Container,
        ),
        (
            ElementId::container("", "shop"),
            "ctr:.#shop",
            ElementKind::Container,
        ),
        (
            ElementId::component_package("crates/gitaverse-kernel"),
            "cmp:crates/gitaverse-kernel",
            ElementKind::Component,
        ),
        (
            ElementId::component_package("packages/shared"),
            "cmp:packages/shared",
            ElementKind::Component,
        ),
        (
            ElementId::component_module("services/api", "src/routes"),
            "cmp:services/api//src/routes",
            ElementKind::Component,
        ),
        (
            ElementId::entity("services/api/prisma", "Order"),
            "ent:services/api/prisma#order",
            ElementKind::Entity,
        ),
        (
            ElementId::environment("local"),
            "env:local",
            ElementKind::Environment,
        ),
        (
            ElementId::environment("production"),
            "env:production",
            ElementKind::Environment,
        ),
        (
            ElementId::pipeline(".github/workflows/deploy.yml"),
            "pipe:.github/workflows/deploy.yml",
            ElementKind::Pipeline,
        ),
        (
            ElementId::job(".github/workflows/deploy.yml", "build"),
            "job:.github/workflows/deploy.yml#build",
            ElementKind::Job,
        ),
        (
            ElementId::flow("deploy/.github/workflows/deploy.yml"),
            "flow:deploy/.github/workflows/deploy.yml",
            ElementKind::Flow,
        ),
        (
            ElementId::flow("checkout"),
            "flow:checkout",
            ElementKind::Flow,
        ),
        (
            ElementId::config_key("DATABASE_URL"),
            "cfg:DATABASE_URL",
            ElementKind::ConfigKey,
        ),
    ];
    for (id, text, kind) in cases {
        assert_eq!(id.as_str(), text);
        assert_eq!(id.kind(), kind, "{text}");
        assert_eq!(ElementId::parse(text), Some(id.clone()), "{text}");
        assert_eq!(id.to_string(), text);
        assert_eq!(format!("{id:?}"), text);
    }
}

#[test]
fn a_relation_id_holds_two_whole_ids() {
    let api = ElementId::container("services/api", "api");
    let stripe = ElementId::external_product("stripe");
    let calls = ElementId::relation(&api, &stripe, RelationKind::Calls, None);
    assert_eq!(calls.as_str(), "rel:ctr:services/api#api->ext:stripe#calls");
    assert_eq!(calls.kind(), ElementKind::Relation);
    assert_eq!(calls.key(), "ctr:services/api#api->ext:stripe#calls");
    let reads = ElementId::relation(
        &api,
        &ElementId::container("compose", "db"),
        RelationKind::ReadsWrites,
        Some("orders table"),
    );
    assert_eq!(
        reads.as_str(),
        "rel:ctr:services/api#api->ctr:compose#db#readsWrites#orders%20table"
    );
    for id in [&calls, &reads] {
        assert_eq!(ElementId::parse(id.as_str()).as_ref(), Some(id));
    }
    for bad in [
        "rel:ctr:services/api#api",
        "rel:ctr:services/api#api->ext:stripe",
        "rel:ctr:services/api#api->ext:stripe#flies",
        "rel:nope:x->ext:stripe#calls",
        "rel:ctr:a#a->rel:ctr:b#b#calls",
        "rel:ctr:a#a->ext:stripe#calls#",
    ] {
        assert_eq!(ElementId::parse(bad), None, "{bad}");
    }
}

#[test]
fn a_part_percent_encodes_what_is_not_kept() {
    assert_eq!(
        ElementId::container("services/my api", "a#b").as_str(),
        "ctr:services/my%20api#a%23b"
    );
    assert_eq!(
        ElementId::environment("pré:prod>~%").as_str(),
        "env:pr%C3%A9%3Aprod%3E%7E%25"
    );
    assert_eq!(
        ElementId::component_package("packages/@scope/pkg+1.0_x").as_str(),
        "cmp:packages/@scope/pkg+1.0_x"
    );
    for id in [
        ElementId::container("services/my api", "a#b"),
        ElementId::environment("pré:prod>~%"),
    ] {
        assert_eq!(ElementId::parse(id.as_str()), Some(id.clone()));
    }
}

#[test]
fn a_long_key_is_cut_with_its_hash() {
    let short = "a".repeat(MAX_KEY_LEN);
    assert_eq!(ElementId::flow(&short).key(), short);
    let long = "a".repeat(MAX_KEY_LEN + 1);
    let id = ElementId::flow(&long);
    let key = id.key();
    assert_eq!(key.len(), CUT_KEY_LEN + 9);
    assert!(key.starts_with(&"a".repeat(CUT_KEY_LEN)));
    let (head, hash) = key.split_once('~').unwrap();
    assert_eq!(head.len(), CUT_KEY_LEN);
    assert_eq!(hash.len(), 8);
    assert!(hash.bytes().all(|b| b.is_ascii_hexdigit()));
    // The hash is of the whole key, so two long keys with the same start differ.
    let other = ElementId::flow(&format!("{}b", "a".repeat(MAX_KEY_LEN)));
    assert_ne!(id, other);
    assert_eq!(other.key().get(..CUT_KEY_LEN), id.key().get(..CUT_KEY_LEN));
    assert_eq!(ElementId::parse(id.as_str()), Some(id.clone()));
    // The cut never splits an escape.
    let escapes = format!("a{}", "é".repeat(60));
    let cut = ElementId::flow(&escapes);
    let (head, _) = cut.key().split_once('~').unwrap();
    assert_eq!(head.len(), CUT_KEY_LEN - 2);
    assert!(head.ends_with("%C3"), "{head}");
    assert_eq!(ElementId::parse(cut.as_str()), Some(cut.clone()));
    // A long relation key is cut too and still parses.
    let a = ElementId::container(&"x/".repeat(40), "a");
    let b = ElementId::container(&"y/".repeat(40), "b");
    let rel = ElementId::relation(&a, &b, RelationKind::Calls, None);
    assert_eq!(rel.key().len(), CUT_KEY_LEN + 9);
    assert_eq!(ElementId::parse(rel.as_str()), Some(rel.clone()));
}

#[test]
fn parse_refuses_unknown_prefixes_empty_keys_and_other_characters() {
    for bad in [
        "",
        "system",
        "sys",
        "sys:",
        "nope:x",
        "SYS:system",
        ":x",
        "ctr:services api#api",
        "ctr:a:b",
        "ctr:a>b",
        "env:50%",
        "env:%zz",
        "env:a~b",
        "env:abc~1234567",
        "env:abc~1234567G",
        "env:é",
        "env:a\nb",
        "ext:host/a b",
    ] {
        assert_eq!(ElementId::parse(bad), None, "{bad:?}");
    }
    let too_long = format!("env:{}", "a".repeat(MAX_KEY_LEN + 1));
    assert_eq!(ElementId::parse(&too_long), None);
}

#[test]
fn ids_serialise_as_strings_and_deserialise_through_parse() {
    let id = ElementId::container("services/api", "api");
    let json = serde_json::to_string(&id).unwrap();
    assert_eq!(json, "\"ctr:services/api#api\"");
    assert_eq!(serde_json::from_str::<ElementId>(&json).unwrap(), id);
    assert!(serde_json::from_str::<ElementId>("\"nope:x\"").is_err());
    assert!(ElementId::actor("developer") < ElementId::actor("user"));
}

#[test]
fn mermaid_ids_keep_only_letters_and_digits() {
    let cases = [
        (
            ElementId::container("services/api", "api"),
            "ctr_services_api_api",
        ),
        (ElementId::system(), "sys_system"),
        (ElementId::config_key("DATABASE_URL"), "cfg_DATABASE_URL"),
        (
            ElementId::relation(
                &ElementId::container("services/api", "api"),
                &ElementId::external_product("stripe"),
                RelationKind::Calls,
                None,
            ),
            "rel_ctr_services_api_api__ext_stripe_calls",
        ),
    ];
    for (id, mermaid) in cases {
        assert_eq!(mermaid_id(&id), mermaid);
    }
}

#[test]
fn every_kind_has_its_prefix() {
    for kind in ElementKind::ALL {
        assert_eq!(ElementKind::from_prefix(kind.prefix()), Some(kind));
    }
    assert_eq!(ElementKind::from_prefix("nope"), None);
    for kind in RelationKind::ALL {
        assert_eq!(RelationKind::from_name(kind.name()), Some(kind));
        assert_eq!(
            serde_json::to_value(kind).unwrap().as_str(),
            Some(kind.name())
        );
    }
}
