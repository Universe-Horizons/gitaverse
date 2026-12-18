use super::*;

fn yaml_root(text: &str) -> Arc<Node> {
    yaml::parse(text).unwrap().remove(0)
}

#[test]
fn a_tagged_value_is_no_literal() {
    let root = yaml_root("a: postgres\nb: !Ref Engine\nc: !Sub \"${Engine}\"\n");
    assert_eq!(literal(root.get("a")), Some("postgres"));
    assert_eq!(literal(root.get("b")), None);
    assert_eq!(literal(root.get("c")), None);
    assert_eq!(literal(root.get("d")), None);
}

#[test]
fn json_intrinsic_functions_are_tagged_like_their_short_forms() {
    let text = "{\n  \"Resources\": {\n    \"Db\": {\n      \"Type\": \"AWS::RDS::DBInstance\",\n      \"Properties\": {\n        \"Engine\": { \"Ref\": \"EngineParam\" },\n        \"Name\": { \"Fn::Sub\": \"x\" },\n        \"Port\": 5432\n      }\n    }\n  }\n}\n";
    let doc = json_doc::parse(text).unwrap();
    let root = from_json(&doc, &doc.value, &mut Vec::new());
    let resources = root.get("Resources").unwrap();
    assert!(is_template(resources));
    let db = resources.entry("Db").unwrap();
    assert_eq!(db.lines(), (3, 10));
    let properties = db.value.get("Properties").unwrap();
    assert_eq!(literal(properties.get("Engine")), None);
    assert_eq!(
        properties.get("Engine").unwrap().tag.as_deref(),
        Some("!Ref")
    );
    assert_eq!(
        properties.get("Name").unwrap().tag.as_deref(),
        Some("!Fn::Sub")
    );
    assert_eq!(literal(properties.get("Port")), Some("5432"));
    assert_eq!(literal(db.value.get("Type")), Some("AWS::RDS::DBInstance"));
}

#[test]
fn a_template_needs_an_aws_resource_type() {
    assert!(!is_template(&yaml_root("A:\n  Type: Custom::Thing\n")));
    assert!(!is_template(&yaml_root("A:\n  Type: !Ref T\n")));
    assert!(!is_template(&yaml_root("A: 1\n")));
    assert!(is_template(&yaml_root("A:\n  Type: AWS::SNS::Topic\n")));
}

#[test]
fn only_the_names_of_environment_variables_are_read() {
    let props = yaml_root(
        "Environment:\n  Variables:\n    TABLE: !Ref Orders\n    API_KEY: placeholder-value\n    not a name: x\n",
    );
    let names = variables(&props);
    let names: Vec<&str> = names.iter().map(|n| &**n).collect();
    assert_eq!(names, ["TABLE", "API_KEY"]);
}
