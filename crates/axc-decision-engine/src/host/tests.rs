use super::*;
use serde_json::json;
#[test]
fn defensive_helper_branches_are_total() {
    let mut issues = Vec::new();
    length_ok("", 1, 4, &[], &mut issues);
    assert_eq!(issues[0]["code"], "required");

    issues.clear();
    assert!(validate_type_descriptor(&json!({}), &[], &mut issues).is_none());
    assert!(!type_descriptor_valid(&json!([]), "unknown"));
    assert!(!descriptor_value_valid(&json!(1), &json!({})));
    assert!(shared_event_fields(&json!({}), &[]).is_empty());
    assert!(max_lag_limit(&json!({"kind": "unknown"})).is_none());

    let mut host = json!({"fields": {"kind": {"label": "Kind", "dataType": "enum"}}});
    let field = field_catalog_entry(&host, "kind");
    assert_eq!(field["dataType"], "enum");
    assert!(field.get("values").is_none());
    host["fields"]["kind"]["options"] = json!(["a"]);
    assert!(field_catalog_entry(&host, "kind").get("values").is_some());

    let definitions = json!([{"kind": "aggregate", "spec": {}}]);
    assert!(!available_inner(
        &host,
        &definitions,
        &json!({"kind": "aggregate"}),
        "event",
        &mut BTreeSet::new()
    ));
}

#[test]
fn catalog_preserves_enum_lookup_options() {
    let mut host: Value =
        serde_json::from_str(include_str!("../../../../fixtures/host.json")).unwrap();
    host["providers"]["risk_list"]["outputType"] =
        json!({"type": "enum", "options": ["safe", "risk"]});
    let definitions = json!([{"version": 1, "code": "enum_lookup", "name": "Enum", "description": "", "kind": "lookup", "spec": {"provider": "risk_list", "config": {"source": "manual"}, "key": "user_id", "onMissing": {"mode": "fail"}}}]);
    let catalog = build_catalog(&host, &definitions, "publish", &[]).unwrap();
    let field = catalog["fields"]
        .as_array()
        .unwrap()
        .iter()
        .find(|f| f["name"] == "enum_lookup")
        .unwrap();
    assert_eq!(
        field["values"],
        json!([{"value": "safe", "label": "safe"}, {"value": "risk", "label": "risk"}])
    );
    assert!(!variable_available(
        &host,
        &definitions,
        "missing",
        "publish"
    ));
    assert!(!variable_available(
        &host,
        &definitions,
        "enum_lookup",
        "missing"
    ));
    host["providers"]["risk_list"]["outputType"] = json!({"type": "enum"});
    assert!(validate_host(&host).iter().any(|i| i["code"] == "required"));
}

#[test]
fn cycle_visitor_handles_premarked_and_missing_nodes() {
    let mut graph = BTreeMap::new();
    graph.insert("a".to_owned(), vec!["missing".to_owned()]);
    let mut state = BTreeMap::new();
    let mut stack = Vec::new();
    let mut reported = BTreeSet::new();
    let mut issues = Vec::new();
    visit_cycles(
        "a",
        &graph,
        &mut state,
        &mut stack,
        &mut reported,
        &mut issues,
    );
    assert!(issues.is_empty());
    state.insert("a".to_owned(), 1);
    visit_cycles(
        "a",
        &graph,
        &mut state,
        &mut stack,
        &mut reported,
        &mut issues,
    );
}
fn host() -> Value {
    serde_json::from_str(include_str!("../../../../fixtures/host.json")).unwrap()
}

#[test]
fn remaining_host_error_branches() {
    let mut issues = Vec::new();
    assert!(validate_type_descriptor(&json!({"type":"bad"}), &[], &mut issues).is_none());
    for value in [json!({"count":1,"unit":"bad"}), json!({"count":1})] {
        issues.clear();
        assert!(validate_duration(&value, &[], &mut issues).is_none());
    }
    issues.clear();
    assert!(unit_value(&json!(1), &[], &mut issues).is_none());
    let mut h = host();
    h["aggregations"]["count"]
        .as_object_mut()
        .unwrap()
        .remove("label");
    h["aggregations"]["mystery"] =
        json!({"label":"x","targetTypes":[1],"unbounded":false,"output":"number"});
    h["providers"]["risk_list"]
        .as_object_mut()
        .unwrap()
        .remove("label");
    h["providers"]["score_source"]
        .as_object_mut()
        .unwrap()
        .remove("outputType");
    h["providers"]["risk_list"]["outputType"] =
        json!({"byConfigKey":"x","map":{},"default":{"type":"string"},"extra":1});
    h["expression"].as_object_mut().unwrap().remove("functions");
    h["labelRule"].as_object_mut().unwrap().remove("maxLength");
    assert!(!validate_host(&h).is_empty());
    assert!(!available_inner(
        &host(),
        &json!([]),
        &json!({"code":"x","kind":"other"}),
        "publish",
        &mut BTreeSet::new()
    ));
    assert!(max_lag_limit(&json!({"kind":"trend","spec":{"algorithm":"other"}})).is_none());
    assert!(
        max_lag_limit(&json!({"kind":"trend","spec":{"algorithm":"half","interval":null}}))
            .is_none()
    );
}
