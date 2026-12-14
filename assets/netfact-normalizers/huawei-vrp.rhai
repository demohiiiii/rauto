// Huawei section delimiters are authoritative even when CLI indentation varies.
fn words(line) {
    let fields = [];
    line.replace("\t", " ");
    for field in line.split(" ") {
        if field != "" { fields.push(field); }
    }
    fields
}
fn interface_type(name) {
    if name.starts_with("LoopBack") || name.starts_with("Loopback") { return "iana-if-type:softwareLoopback"; }
    if name.starts_with("Tunnel") { return "iana-if-type:tunnel"; }
    if name.starts_with("Eth-Trunk") { return "iana-if-type:ieee8023adLag"; }
    if name.starts_with("Vlanif") { return "iana-if-type:l3ipvlan"; }
    for prefix in ["MEth", "GE", "XGE", "Ethernet", "GigabitEthernet", "XGigabitEthernet", "10GE", "25GE", "40GE", "50GE", "100GE", "200GE", "400GE"] {
        if name.starts_with(prefix) { return "iana-if-type:ethernetCsmacd"; }
    }
    // NULL and unknown interface kinds retain their native name as evidence.
    "iana-if-type:other"
}
fn extension(container, list, name, lines) {
    let path = [];
    if name != "" {
        path = [#{name: container, keys: #{}}, #{name: list, keys: #{name: name}}];
    }
    #{id: #{namespace: "vendor.huawei", entity_path: path}, data: #{lines: lines}}
}
fn routing(routes) {
    #{ "control-plane-protocols": #{ "control-plane-protocol": [#{
        type: "ietf-routing:static", name: "static",
        "static-routes": #{ "ietf-ipv4-unicast-routing:ipv4": #{route: routes}}
    }]}}
}
fn normalize(input) {
    let interfaces = #{};
    let private_interfaces = #{};
    let vpns = #{};
    let private_vpns = #{};
    let routes = #{};
    let global = [];
    let current = "";
    let section = "";
    let hostname = "";
    for row in input.rows {
        let line = row.line;
        line.trim();
        if line == "" { continue; }
        if line == "#" || line == "return" {
            current = "";
            section = "";
            global.push(row.line);
            continue;
        }
        let fields = words(line);
        if fields[0] == "interface" && fields.len == 2 {
            current = fields[1];
            section = "interface";
            if interfaces.contains(current) { throw "duplicate interface"; }
            let kind = interface_type(current);
            interfaces[current] = #{name: current, type: kind, enabled: true};
            private_interfaces[current] = [];
            if kind == "iana-if-type:other" { private_interfaces[current].push(row.line); }
            continue;
        }
        if fields.len == 3 && fields[0] == "ip" && fields[1] == "vpn-instance" {
            current = fields[2];
            section = "vpn";
            if vpns.contains(current) { throw "duplicate VPN instance"; }
            vpns[current] = #{name: current, "vrf-root": #{}};
            private_vpns[current] = [row.line];
            continue;
        }
        if fields[0] == "sysname" && fields.len == 2 {
            if hostname != "" { throw "duplicate sysname"; }
            hostname = fields[1];
        }
        if section == "interface" {
            if line.starts_with("description ") {
                interfaces[current].description = line.sub_string(12);
                continue;
            }
            if line == "shutdown" || line == "undo shutdown" {
                interfaces[current].enabled = line == "undo shutdown";
                continue;
            }
            if fields.len == 4 && fields[0] == "ip" && fields[1] == "binding" && fields[2] == "vpn-instance" {
                if interfaces[current].contains("ietf-network-instance:bind-ni-name") { throw "duplicate VPN binding"; }
                interfaces[current]["ietf-network-instance:bind-ni-name"] = fields[3];
                continue;
            }
            if (fields.len == 4 || (fields.len == 5 && fields[4] == "sub")) && fields[0] == "ip" && fields[1] == "address" {
                // Validate addresses locally; YANG validation remains authoritative at publication.
                ipv4_network(fields[2], "32");
                let prefix = ipv4_network(fields[2], fields[3]).split("/")[1].parse_int();
                if !interfaces[current].contains("ietf-ip:ipv4") { interfaces[current]["ietf-ip:ipv4"] = #{address: []}; }
                for address in interfaces[current]["ietf-ip:ipv4"].address {
                    if address.ip == fields[2] { throw "duplicate IPv4 address"; }
                }
                interfaces[current]["ietf-ip:ipv4"].address.push(#{ip: fields[2], "prefix-length": prefix});
                if fields.len == 4 { continue; }
            }
            private_interfaces[current].push(row.line);
            continue;
        }
        if section == "vpn" {
            if line.starts_with("description ") { vpns[current].description = line.sub_string(12); }
            private_vpns[current].push(row.line);
            continue;
        }
        // Keep every static-route statement, including syntax not mapped below.
        global.push(row.line);
        if fields.len >= 2 && fields[0] == "ip" && fields[1] == "route-static" {
            let vpn = "";
            let offset = 2;
            if fields.len > 3 && fields[2] == "vpn-instance" { vpn = fields[3]; offset = 4; }
            if fields.len < offset + 3 { throw "incomplete IPv4 static route"; }
            let destination = ipv4_network(fields[offset], fields[offset + 1]);
            if !routes.contains(vpn) { routes[vpn] = #{}; }
            if !routes[vpn].contains(destination) { routes[vpn][destination] = #{hops: [], supported: true}; }
            if fields.len == offset + 3 && fields[offset + 2].contains(".") {
                let hop = fields[offset + 2];
                ipv4_network(hop, "32");
                if routes[vpn][destination].hops.contains(hop) { throw "duplicate static next hop"; }
                routes[vpn][destination].hops.push(hop);
            } else {
                // One unsupported alternative suppresses the entire prefix to avoid a false route.
                routes[vpn][destination].supported = false;
            }
        }
    }
    // Collection completion comes from rauto, not from a required trailing marker.
    if hostname == "" || interfaces.len() == 0 { throw "expected full Huawei running configuration"; }
    let data = #{};
    let interface_rows = [];
    let extensions = [];
    for name in interfaces.keys() {
        let item = interfaces[name];
        if item.contains("ietf-network-instance:bind-ni-name") {
            let vpn = item["ietf-network-instance:bind-ni-name"];
            if !vpns.contains(vpn) { throw "interface references missing VPN"; }
            // The mount contains the VPN-local view; root bindings retain physical identity.
            let mounted = item;
            mounted.remove("ietf-network-instance:bind-ni-name");
            if !vpns[vpn]["vrf-root"].contains("ietf-interfaces:interfaces") {
                vpns[vpn]["vrf-root"]["ietf-interfaces:interfaces"] = #{interface: []};
            }
            vpns[vpn]["vrf-root"]["ietf-interfaces:interfaces"].interface.push(mounted);
            if item.contains("ietf-ip:ipv4") { item["ietf-ip:ipv4"]["ietf-network-instance:bind-ni-name"] = vpn; }
        }
        interface_rows.push(item);
        if private_interfaces[name].len > 0 {
            extensions.push(extension("ietf-interfaces:interfaces", "interface", name, private_interfaces[name]));
        }
    }
    data["ietf-interfaces:interfaces"] = #{interface: interface_rows};
    for vpn in routes.keys() {
        if vpn != "" && !vpns.contains(vpn) { throw "route references missing VPN"; }
        let route_rows = [];
        for destination in routes[vpn].keys() {
            let group = routes[vpn][destination];
            if !group.supported { continue; }
            let next_hop = #{};
            if group.hops.len == 1 { next_hop = #{"next-hop-address": group.hops[0]}; }
            else {
                let hops = [];
                for i in 0..group.hops.len { hops.push(#{index: (i + 1).to_string(), "next-hop-address": group.hops[i]}); }
                next_hop = #{"next-hop-list": #{"next-hop": hops}};
            }
            route_rows.push(#{"destination-prefix": destination, "next-hop": next_hop});
        }
        if route_rows.len > 0 {
            if vpn == "" { data["ietf-routing:routing"] = routing(route_rows); }
            else { vpns[vpn]["vrf-root"]["ietf-routing:routing"] = routing(route_rows); }
        }
    }
    let vpn_rows = [];
    for name in vpns.keys() {
        if vpns[name]["vrf-root"].len() == 0 {
            // An empty non-presence mount cannot satisfy IETF's mandatory root-type choice.
            for line in private_vpns[name] { global.push(line); }
            global.push("#");
        } else {
            vpn_rows.push(vpns[name]);
            extensions.push(extension("ietf-network-instance:network-instances", "network-instance", name, private_vpns[name]));
        }
    }
    if vpn_rows.len > 0 { data["ietf-network-instance:network-instances"] = #{"network-instance": vpn_rows}; }
    if global.len > 0 { extensions.push(extension("", "", "", global)); }
    #{data: data, extensions: #{namespaces: ["vendor.huawei"], upserts: extensions, deletes: []}}
}
