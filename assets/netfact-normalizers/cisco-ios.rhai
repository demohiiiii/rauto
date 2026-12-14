// Map extracted interface fields; retain all unsupported configuration as private evidence.
fn interface_type(name) {
    if name.starts_with("Loopback") { return "iana-if-type:softwareLoopback"; }
    if name.starts_with("Tunnel") { return "iana-if-type:tunnel"; }
    if name.starts_with("Port-channel") { return "iana-if-type:ieee8023adLag"; }
    if name.starts_with("Vlan") { return "iana-if-type:l3ipvlan"; }
    for prefix in ["Ethernet", "FastEthernet", "GigabitEthernet", "TenGigabitEthernet", "TwentyFiveGigE", "FortyGigabitEthernet", "HundredGigE", "HundredGigabitEthernet", "MgmtEth"] {
        if name.starts_with(prefix) { return "iana-if-type:ethernetCsmacd"; }
    }
    throw "unsupported interface type";
}
fn extension(path, lines) {
    #{id: #{namespace: "vendor.cisco", entity_path: path}, data: #{lines: lines}}
}
fn normalize(input) {
    let interfaces = #{};
    let vendor_lines = #{};
    let global = [];
    let current = "";
    for row in input.rows {
        if row.interface != "" {
            current = row.interface;
            if interfaces.contains(current) { throw "duplicate interface"; }
            interfaces[current] = #{name: current, type: interface_type(current), enabled: true};
            vendor_lines[current] = [];
        } else if row.description != "" {
            if current == "" { throw "description outside interface"; }
            interfaces[current].description = row.description;
        } else if row.admin != "" {
            if current == "" { throw "admin status outside interface"; }
            interfaces[current].enabled = row.admin == "no shutdown";
        } else if row.ip != "" {
            if current == "" { throw "address outside interface"; }
            if !interfaces[current].contains("ietf-ip:ipv4") {
                interfaces[current]["ietf-ip:ipv4"] = #{address: []};
            }
            interfaces[current]["ietf-ip:ipv4"].address.push(#{ip: row.ip, "prefix-length": ipv4_prefix(row.mask)});
            let suffix = row.suffix;
            suffix.trim();
            if suffix != "" { vendor_lines[current].push("ip address " + row.ip + " " + row.mask + row.suffix); }
        } else {
            let statement = row.statement;
            statement.trim();
            if statement == "!" || statement == "end" { current = ""; continue; }
            if row.indent == "" { current = ""; }
            if current != "" { vendor_lines[current].push(row.indent + row.statement); }
            else if !statement.starts_with("Building configuration") && !statement.starts_with("Current configuration") { global.push(row.indent + row.statement); }
        }
    }
    let rows = [];
    let extensions = [];
    for name in interfaces.keys() {
        let data = interfaces[name];
        rows.push(data);
        if vendor_lines[name].len > 0 {
            extensions.push(extension([
                #{name: "ietf-interfaces:interfaces", keys: #{}},
                #{name: "interface", keys: #{name: name}}
            ], vendor_lines[name]));
        }
    }
    if global.len > 0 { extensions.push(extension([], global)); }
    #{data: #{"ietf-interfaces:interfaces": #{interface: rows}},
      extensions: #{namespaces: ["vendor.cisco"], upserts: extensions, deletes: []}}
}
