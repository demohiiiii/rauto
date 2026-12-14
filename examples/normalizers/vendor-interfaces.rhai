// This synthetic fixture describes a complete configuration containing only interfaces.
fn normalize(input) {
    let interfaces = [];
    let extensions = [];
    for row in input.rows {
        interfaces.push(#{name: row.name, type: "iana-if-type:ethernetCsmacd", enabled: row.admin == "enable"});
        extensions.push(#{
            id: #{namespace: "vendor.example", entity_path: [
                #{name: "ietf-interfaces:interfaces", keys: #{}},
                #{name: "interface", keys: #{name: row.name}}
            ]},
            data: #{access: row.access.split(",")}
        });
    }
    #{data: #{"ietf-interfaces:interfaces": #{interface: interfaces}},
      extensions: #{namespaces: ["vendor.example"], upserts: extensions, deletes: []}}
}
