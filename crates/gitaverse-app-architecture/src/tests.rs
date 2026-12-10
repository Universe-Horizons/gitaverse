//! The records that cross the API are serde records: a missing derive fails to compile here.

use serde::Serialize;
use serde::de::DeserializeOwned;

use super::*;

fn crosses_the_api<T: Serialize + DeserializeOwned>() {}

#[test]
fn the_records_of_the_api_serialise_and_deserialise() {
    crosses_the_api::<Phase>();
    crosses_the_api::<SavedFile>();
    crosses_the_api::<Discovered>();
    crosses_the_api::<ExportChoice>();
    crosses_the_api::<ExportChange>();
    crosses_the_api::<ExportFile>();
    crosses_the_api::<ExportPlan>();
    crosses_the_api::<Excerpt>();
}

#[test]
fn the_saved_model_lives_in_the_gitaverse_folder() {
    assert_eq!(SAVED_PATH, ".gitaverse/architecture.json");
}

#[test]
fn an_export_request_has_every_section_by_default() {
    let request = ExportRequest::default();
    assert_eq!(request.choice, None);
    assert_eq!(request.sections, model::ExportSections::default());
}
