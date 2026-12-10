//! Tones: every container kind, external category and element kind takes the tone the design
//! gives it, and the two orders hold the ten kinds once each.

#![allow(
    clippy::unwrap_used,
    clippy::expect_used,
    clippy::panic,
    reason = "test assertions and helpers outside #[test] functions"
)]

mod support;

use std::collections::BTreeSet;

use gitaverse_arch_model::{
    ContainerKind, ElementId, ExternalCategory, Tone, layer_tone, tone_of, tone_of_container,
    tone_of_external,
};

use support::{DEPLOY, api, db, rabbit, redis, s, s3, sendgrid, shop, stripe, web, worker};

#[test]
fn every_container_kind_has_its_tone() {
    let table = [
        (ContainerKind::WebApp, Tone::Frontend),
        (ContainerKind::Desktop, Tone::Frontend),
        (ContainerKind::Mobile, Tone::Frontend),
        (ContainerKind::Api, Tone::Service),
        (ContainerKind::Function, Tone::Service),
        (ContainerKind::Proxy, Tone::Service),
        (ContainerKind::Cli, Tone::Service),
        (ContainerKind::Worker, Tone::Worker),
        (ContainerKind::Job, Tone::Worker),
        (ContainerKind::Tool, Tone::Pipeline),
        (ContainerKind::Database, Tone::Database),
        (ContainerKind::Search, Tone::Database),
        (ContainerKind::Cache, Tone::Cache),
        (ContainerKind::Queue, Tone::Queue),
        (ContainerKind::ObjectStorage, Tone::Storage),
        (ContainerKind::Other, Tone::Neutral),
    ];
    assert_eq!(table.len(), 16, "every ContainerKind");
    for (kind, tone) in table {
        assert_eq!(tone_of_container(kind), tone, "{kind:?}");
    }
}

#[test]
fn every_external_category_has_its_tone() {
    let table = [
        (ExternalCategory::Database, Tone::Database),
        (ExternalCategory::Search, Tone::Database),
        (ExternalCategory::Cache, Tone::Cache),
        (ExternalCategory::Queue, Tone::Queue),
        (ExternalCategory::ObjectStorage, Tone::Storage),
        (ExternalCategory::Email, Tone::External),
        (ExternalCategory::Sms, Tone::External),
        (ExternalCategory::Payments, Tone::External),
        (ExternalCategory::Auth, Tone::External),
        (ExternalCategory::Cdn, Tone::External),
        (ExternalCategory::Dns, Tone::External),
        (ExternalCategory::Analytics, Tone::External),
        (ExternalCategory::Monitoring, Tone::External),
        (ExternalCategory::Ai, Tone::External),
        (ExternalCategory::Hosting, Tone::External),
        (ExternalCategory::Registry, Tone::External),
        (ExternalCategory::SourceHosting, Tone::External),
        (ExternalCategory::ThirdPartyApi, Tone::External),
        (ExternalCategory::LocalProgram, Tone::External),
        (ExternalCategory::OsService, Tone::External),
        (ExternalCategory::Other, Tone::External),
    ];
    assert_eq!(table.len(), 21, "every ExternalCategory");
    for (category, tone) in table {
        assert_eq!(tone_of_external(category), tone, "{category:?}");
    }
}

#[test]
fn kinds_and_layers_each_hold_the_ten_kinds_once() {
    let kinds: BTreeSet<Tone> = Tone::KINDS.into_iter().collect();
    let layers: BTreeSet<Tone> = Tone::LAYERS.into_iter().collect();
    assert_eq!(kinds.len(), 10);
    assert_eq!(kinds, layers);
    assert!(!kinds.contains(&Tone::Neutral));
    assert_eq!(
        Tone::KINDS,
        [
            Tone::Actor,
            Tone::Frontend,
            Tone::Service,
            Tone::Worker,
            Tone::Queue,
            Tone::Cache,
            Tone::Database,
            Tone::Storage,
            Tone::External,
            Tone::Pipeline,
        ]
    );
    assert_eq!(
        Tone::LAYERS,
        [
            Tone::Service,
            Tone::Cache,
            Tone::Queue,
            Tone::Storage,
            Tone::Database,
            Tone::External,
            Tone::Frontend,
            Tone::Worker,
            Tone::Pipeline,
            Tone::Actor,
        ]
    );
}

#[test]
fn layer_tones_follow_the_layer_order_then_turn_neutral() {
    assert_eq!(layer_tone(0), Tone::Service);
    assert_eq!(layer_tone(1), Tone::Cache);
    assert_eq!(layer_tone(9), Tone::Actor);
    assert_eq!(layer_tone(10), Tone::Neutral);
    assert_eq!(layer_tone(usize::MAX), Tone::Neutral);
    for (rank, tone) in Tone::LAYERS.into_iter().enumerate() {
        assert_eq!(layer_tone(rank), tone);
    }
}

#[test]
fn every_tone_has_its_label_word_and_name() {
    let table = [
        (Tone::Actor, "Actor", "actor", "actor"),
        (Tone::Frontend, "Frontend", "frontend", "frontend"),
        (Tone::Service, "Service or API", "service", "service"),
        (Tone::Worker, "Worker", "worker", "worker"),
        (Tone::Queue, "Queue", "queue", "queue"),
        (Tone::Cache, "Cache", "cache", "cache"),
        (Tone::Database, "Database", "database", "database"),
        (Tone::Storage, "Object storage", "object storage", "storage"),
        (
            Tone::External,
            "External API or SaaS",
            "external system",
            "external",
        ),
        (Tone::Pipeline, "CI pipeline", "pipeline", "pipeline"),
        (Tone::Neutral, "Other", "", "neutral"),
    ];
    for (tone, label, word, name) in table {
        assert_eq!(tone.label(), label);
        assert_eq!(tone.word(), word);
        assert_eq!(tone.name(), name);
        assert!(
            name.bytes()
                .all(|b| b.is_ascii_lowercase() || b.is_ascii_digit())
        );
    }
}

#[test]
fn every_element_of_the_shop_has_its_tone() {
    let model = shop();
    let table = [
        (ElementId::system(), Tone::Neutral),
        (ElementId::actor("user"), Tone::Actor),
        (ElementId::actor("developer"), Tone::Actor),
        (web(), Tone::Frontend),
        (api(), Tone::Service),
        (worker(), Tone::Worker),
        (rabbit(), Tone::Queue),
        (redis(), Tone::Cache),
        (db(), Tone::Database),
        (s3(), Tone::Storage),
        (stripe(), Tone::External),
        (sendgrid(), Tone::External),
        (ElementId::pipeline(DEPLOY), Tone::Pipeline),
        (ElementId::job(DEPLOY, "build"), Tone::Pipeline),
        (
            ElementId::entity("services/api/prisma", "Order"),
            Tone::Database,
        ),
        // The first layer of `layers` is "services/", the second "packages/".
        (ElementId::component_package("services/api"), Tone::Service),
        (ElementId::component_package("packages/shared"), Tone::Cache),
        (ElementId::component_package("tools/seed"), Tone::Neutral),
        (ElementId::environment("production"), Tone::Neutral),
        (ElementId::flow("checkout"), Tone::Neutral),
        (ElementId::config_key("DATABASE_URL"), Tone::Neutral),
        (model.relations[0].id.clone(), Tone::Neutral),
        // Ids the model does not hold.
        (ElementId::actor("operator"), Tone::Neutral),
        (ElementId::container("services/gone", "gone"), Tone::Neutral),
        (ElementId::external_product("nowhere"), Tone::Neutral),
        (ElementId::entity("x", "Y"), Tone::Neutral),
        (ElementId::pipeline("none.yml"), Tone::Neutral),
        (ElementId::job("none.yml", "x"), Tone::Neutral),
        (ElementId::component_package("nowhere"), Tone::Neutral),
    ];
    for (id, tone) in table {
        assert_eq!(tone_of(&model, &id), tone, "{id}");
    }
    let shown: BTreeSet<Tone> = model
        .containers
        .iter()
        .map(|c| tone_of(&model, &c.id))
        .chain(model.externals.iter().map(|e| tone_of(&model, &e.id)))
        .chain(model.actors.iter().map(|a| tone_of(&model, &a.id)))
        .chain(model.pipelines.iter().map(|p| tone_of(&model, &p.id)))
        .collect();
    assert_eq!(
        shown,
        Tone::KINDS.into_iter().collect(),
        "the shop shows all ten kinds"
    );
}

#[test]
fn a_component_takes_the_tone_of_its_layers_place() {
    let mut model = shop();
    model.layers = vec![s("packages/"), s("services/")];
    assert_eq!(
        tone_of(&model, &ElementId::component_package("packages/shared")),
        Tone::Service
    );
    assert_eq!(
        tone_of(&model, &ElementId::component_package("services/api")),
        Tone::Cache
    );
    model.layers.clear();
    assert_eq!(
        tone_of(&model, &ElementId::component_package("services/api")),
        Tone::Neutral,
        "a layer the model does not list has no colour"
    );
}
