use super::*;
use serde_json::json;

const SAMPLE: &str = include_str!("../../../../examples/normalizers/huawei-vrp.cfg");
const IF: &str = "ietf-interfaces:interfaces";
const NI: &str = "ietf-network-instance:network-instances";
const RT: &str = "ietf-routing:routing";
const V4: &str = "ietf-ipv4-unicast-routing:ipv4";

fn convert(content: &str) -> Result<Normalized> {
    let normalizer = bundled()
        .into_iter()
        .find(|(n, _)| n.id == "builtin.huawei-vrp")
        .unwrap()
        .0;
    normalize(&normalizer, "huawei", "huawei-vrp-running-config", content)
}

fn routes(data: &Value) -> &Value {
    &data[RT]["control-plane-protocols"]["control-plane-protocol"][0]["static-routes"][V4]["route"]
}

#[test]
fn v600_configuration_keeps_management_unbound_and_preserves_private_sections() {
    let result = convert(SAMPLE).unwrap();
    let rows = result.data[IF]["interface"].as_array().unwrap();
    assert_eq!(rows.len(), 12);
    let management = rows.iter().find(|r| r["name"] == "MEth0/0/0").unwrap();
    assert_eq!(management["type"], "iana-if-type:ethernetCsmacd");
    assert_eq!(
        management["ietf-ip:ipv4"]["address"],
        json!([{"ip":"172.21.1.69","prefix-length":24}])
    );
    assert!(
        management
            .get("ietf-network-instance:bind-ni-name")
            .is_none()
    );
    assert!(result.data.get(NI).is_none());
    assert_eq!(
        routes(&result.data),
        &json!([{"destination-prefix":"0.0.0.0/0", "next-hop":{"next-hop-address":"172.21.1.1"}}])
    );
    let extensions = result.extensions.as_ref().unwrap();
    assert_eq!(extensions.namespaces, ["vendor.huawei"]);
    let global = extensions
        .upserts
        .iter()
        .find(|e| e.id.entity_path.is_empty())
        .unwrap();
    let lines = global.data["lines"].as_array().unwrap();
    for line in [
        "aaa",
        "ssl policy default",
        "ssh server-source all-interface",
        "web-manager enable port 8443",
        " local-user operator password irreversible-cipher REDACTED",
        "ip vpn-instance _management_vpn_",
        " ipv4-family",
    ] {
        assert!(
            lines.contains(&json!(line)),
            "missing private statement: {line}"
        );
    }
    assert!(result.complete);
    assert_eq!(result.provenance.parser_id, "builtin.huawei-vrp");
    assert!(result.provenance.template_digest.is_some());
    assert_eq!(
        convert(SAMPLE.trim_end().trim_end_matches("return"))
            .unwrap()
            .data,
        result.data
    );
}

#[test]
fn explicit_vpn_bindings_ecmp_and_unsupported_route_alternatives_are_distinguished() {
    let content = "sysname edge\n#\nip vpn-instance blue\n description Tenant blue\n ipv4-family\n#\ninterface GE1/0/1\n description uplink\n ip binding vpn-instance blue\n shutdown\n ip address 192.0.2.1 24\n ip address 192.0.2.2 255.255.255.0 sub\n port link-type trunk\n#\nip route-static vpn-instance blue 0.0.0.0 0 192.0.2.254\nip route-static 198.51.100.1 24 192.0.2.2\nip route-static 198.51.100.0 24 192.0.2.3\nip route-static 203.0.113.0 24 192.0.2.2\nip route-static 203.0.113.0 24 192.0.2.3 preference 70\n";
    let result = convert(content).unwrap();
    let interface = &result.data[IF]["interface"][0];
    assert_eq!(interface["description"], "uplink");
    assert_eq!(interface["enabled"], false);
    assert_eq!(interface["ietf-network-instance:bind-ni-name"], "blue");
    assert_eq!(
        interface["ietf-ip:ipv4"]["ietf-network-instance:bind-ni-name"],
        "blue"
    );
    assert_eq!(
        interface["ietf-ip:ipv4"]["address"]
            .as_array()
            .unwrap()
            .len(),
        2
    );
    let global_routes = routes(&result.data).as_array().unwrap();
    assert_eq!(global_routes.len(), 1);
    assert_eq!(global_routes[0]["destination-prefix"], "198.51.100.0/24");
    assert_eq!(
        global_routes[0]["next-hop"]["next-hop-list"]["next-hop"]
            .as_array()
            .unwrap()
            .len(),
        2
    );
    assert_eq!(
        routes(&result.data[NI]["network-instance"][0]["vrf-root"])[0]["next-hop"]["next-hop-address"],
        "192.0.2.254"
    );
    let extensions = serde_json::to_string(&result.extensions).unwrap();
    assert!(extensions.contains("preference 70"));
    assert!(extensions.contains("port link-type trunk"));
    assert!(extensions.contains("255.255.255.0 sub"));
}

#[test]
fn invalid_or_ambiguous_baselines_fail_without_exposing_the_source() {
    for (index, content) in [
        "Error: Unrecognized command found at '^' position.",
        "sysname edge\n#\n",
        "sysname edge\n#\ninterface GE1/0/1\n#\ninterface GE1/0/1\n",
        "sysname edge\n#\ninterface GE1/0/1\n ip address 192.0.2.1 255.0.255.0\n",
        "sysname edge\n#\ninterface GE1/0/1\n ip address 192.0.2.999 24\n",
        "sysname edge\n#\ninterface GE1/0/1\n ip binding vpn-instance missing\n",
        "sysname edge\n#\ninterface GE1/0/1\n#\nip route-static vpn-instance missing 0.0.0.0 0 192.0.2.1\n",
        "sysname edge\n#\ninterface GE1/0/1\n#\nip route-static 0.0.0.0\n",
        "sysname edge\n#\ninterface GE1/0/1\n ip address 192.0.2.1 24\n ip address 192.0.2.1 24\n",
    ].into_iter().enumerate() {
        assert!(convert(content).is_err(), "invalid configuration accepted: case {index}");
    }
}
