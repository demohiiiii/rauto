use super::*;

fn convert(text: &str) -> Result<Normalized> {
    let normalizer = bundled()
        .into_iter()
        .find(|(n, _)| n.id == "builtin.huawei-vrp-ipv4-routes")
        .unwrap()
        .0;
    normalize(&normalizer, "huawei", "huawei-vrp-ipv4-routes", text)
}
fn header(count: usize) -> String {
    format!("Routing Table : Public\nDestinations : 1 Routes : {count}\n")
}
fn path(next_hop: &str) -> String {
    format!(
        "Destination: 192.0.2.0/24\nProtocol: Static Process ID: 0\nPreference: 60 Cost: 0\nNextHop: {next_hop} Neighbour: 0.0.0.0\nState: Active Adv Age: 1h\nRelayNextHop: 0.0.0.0 Interface: GE1/0/1\n"
    )
}
#[test]
fn routes_keep_ecmp_paths_and_stable_keys_without_age_churn() {
    let source = header(2) + path("172.21.1.1").as_str() + path("172.21.1.2").as_str();
    let result = convert(&source).unwrap();
    assert!(result.complete);
    assert_eq!(result.dataset_id.as_deref(), Some("routing.ipv4"));
    assert_eq!(result.data.as_object().unwrap().len(), 2);
    assert!(result.extensions.is_none());
    assert_eq!(
        result.data,
        convert(&source.replace("Age: 1h", "Age: 2h")).unwrap().data
    );
    for row in result.data.as_object().unwrap().values() {
        assert_eq!(row["vrf"], "public");
        assert_eq!(row["address_family"], "ipv4");
        assert_eq!(row["prefix"], "192.0.2.0/24");
        assert_eq!(row["preference"], 60);
    }
}
#[test]
fn only_recognized_empty_tables_clear_the_dataset() {
    assert_eq!(convert(&header(0)).unwrap().data, serde_json::json!({}));
    for source in [
        header(1),
        "Error: command failed\n".into(),
        header(0) + "unexpected line\n",
        header(1) + "Destination: 192.0.2.0/24\n",
        header(0).replace("Public", "private"),
        header(2) + path("172.21.1.1").as_str() + path("172.21.1.1").as_str(),
    ] {
        assert!(convert(&source).is_err(), "must reject: {source}");
    }
}
