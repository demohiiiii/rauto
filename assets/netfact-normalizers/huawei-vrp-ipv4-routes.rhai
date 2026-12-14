// The strict template preserves the table header and reported path count.
fn normalize(input) {
    let total = -1;
    let table = false;
    let records = #{};
    for row in input.rows {
        if row.table != "" {
            if table || row.table != "Public" { throw "unexpected routing table"; }
            table = true;
            continue;
        }
        if row.total != "" {
            if total >= 0 { throw "duplicate route count"; }
            total = row.total.parse_int();
            continue;
        }
        if row.destination == "" || row.protocol == "" || row.next_hop == "" || row.interface == "" || row.preference == "" || row.cost == "" || row.state == "" {
            throw "incomplete routing entry";
        }
        let prefix = row.destination;
        if row.prefix_length != "" { prefix += "/" + row.prefix_length; }
        let parts = prefix.split("/");
        if parts.len != 2 { throw "missing IPv4 prefix length"; }
        prefix = ipv4_network(parts[0], parts[1]);
        ipv4_network(row.next_hop, "32");
        let key = "";
        for value in ["public", "ipv4", prefix, row.protocol, row.process_id, row.next_hop, row.interface] {
            key += value.len.to_string() + ":" + value;
        }
        if records.contains(key) { throw "duplicate routing path"; }
        records[key] = #{vrf: "public", address_family: "ipv4", prefix: prefix, protocol: row.protocol, process_id: row.process_id,
            next_hop: row.next_hop, interface: row.interface,
            preference: row.preference.parse_int(), cost: row.cost.parse_int(), state: row.state};
    }
    // A recognized zero count is required before an empty table can replace current data.
    if !table || total < 0 || records.len() != total { throw "routing table count mismatch"; }
    #{data: records}
}
