//! Where a Claktory on a host may connect (interface 10, M10-1): the
//! internet, the one resolver the host names, and the organization's
//! Claktories' addresses (its `directory`), and nothing else private,
//! link-local or on the host itself. The rules live in the member's own
//! network namespace, held by its network's container, loaded before the
//! member starts and read back, so nothing in the member, which holds no
//! capability, can change them, and it never runs without them.

use std::net::{IpAddr, SocketAddr};
use std::path::Path;

/// nftables' table for a member's rules, in its own namespace.
pub const TABLE: &str = "claktory";

/// IPv4 ranges a member never reaches, besides the host's own addresses
/// and the organization's private subnet.
const DROPPED_V4: &[&str] = &[
    "0.0.0.0/8",
    "10.0.0.0/8",
    "100.64.0.0/10",
    "127.0.0.0/8",
    "169.254.0.0/16",
    "172.16.0.0/12",
    "192.0.0.0/24",
    "192.168.0.0/16",
    "198.18.0.0/15",
    "224.0.0.0/4",
    "240.0.0.0/4",
];

/// IPv6 ranges a member never reaches: loopback off its own, unique and
/// link-local, multicast, a mapped IPv4 (which could name a private one),
/// NAT64, 6to4 and the old site-local.
const DROPPED_V6: &[&str] = &[
    "::1/128",
    "fc00::/7",
    "fe80::/10",
    "ff00::/8",
    "::ffff:0:0/96",
    "64:ff9b::/96",
    "64:ff9b:1::/48",
    "2002::/16",
    "fec0::/10",
];

/// The ports the host gives its members, inclusive: only a directory
/// entry on one of them is let through, so an organization's Claktory
/// can't open a database on the private network by naming it.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Ports {
    pub first: u16,
    pub last: u16,
}

impl Ports {
    pub fn holds(self, port: u16) -> bool {
        (self.first..=self.last).contains(&port)
    }
}

/// What a member's rules are made from.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Egress {
    /// The one resolver members ask, on port 53, UDP and TCP.
    pub resolver: IpAddr,
    /// The organization's Claktories' addresses, as its directory says.
    pub directory: Vec<SocketAddr>,
    /// Every address the host has, public ones included, each with its
    /// network's prefix length.
    pub host: Vec<(IpAddr, u8)>,
    /// The ports of the members this host runs: a directory entry on one
    /// of the host's own addresses is let through only on one of them.
    pub own_ports: Vec<u16>,
    /// The organization's private network, as the host's settings name it.
    pub private: Option<(IpAddr, u8)>,
    pub ports: Ports,
}

/// The directory entries let through: those on a member's port only, and
/// on one of the host's own addresses only on its own members' ports.
pub fn admitted(egress: &Egress) -> Vec<SocketAddr> {
    let own = |ip: IpAddr| egress.host.iter().any(|&(host, prefix)| ours(ip, host, prefix));
    let mut admitted: Vec<SocketAddr> = egress
        .directory
        .iter()
        .copied()
        .filter(|entry| egress.ports.holds(entry.port()) && (!own(entry.ip()) || egress.own_ports.contains(&entry.port())))
        .collect();
    admitted.sort();
    admitted.dedup();
    admitted
}

/// The nft script that makes a member's table afresh in one transaction:
/// the table is declared, deleted and made again, so a change of
/// directory swaps it whole, never leaving it half made.
pub fn script(egress: &Egress) -> String {
    let mut rules = vec![
        "oifname \"lo\" accept".to_owned(),
        "ct state established,related accept".to_owned(),
    ];
    let family = |ip: IpAddr| if ip.is_ipv4() { "ip" } else { "ip6" };
    let resolver = egress.resolver;
    for protocol in ["udp", "tcp"] {
        rules.push(format!("{} daddr {resolver} {protocol} dport 53 accept", family(resolver)));
    }
    for entry in admitted(egress) {
        let ip = entry.ip();
        rules.push(format!("meta l4proto {{ tcp, udp }} {} daddr {ip} th dport {} accept", family(ip), entry.port()));
    }
    // An IPv6 address's whole network, since the host's addresses there
    // change (temporary ones every day); an IPv4 one alone.
    let mut host: Vec<String> = egress
        .host
        .iter()
        .map(|&(ip, prefix)| match ip {
            IpAddr::V4(_) => format!("ip daddr {ip}"),
            IpAddr::V6(_) => format!("ip6 daddr {}", network(ip, prefix)),
        })
        .collect();
    host.sort();
    host.dedup();
    for daddr in host {
        rules.push(format!("{daddr} drop"));
    }
    if let Some((ip, prefix)) = egress.private {
        rules.push(format!("{} daddr {} drop", family(ip), network(ip, prefix)));
    }
    for range in DROPPED_V4 {
        rules.push(format!("ip daddr {range} drop"));
    }
    for range in DROPPED_V6 {
        rules.push(format!("ip6 daddr {range} drop"));
    }
    let mut script = format!("table inet {TABLE} {{}}\ndelete table inet {TABLE}\ntable inet {TABLE} {{\n  chain output {{\n    type filter hook output priority 0; policy accept;\n");
    for rule in &rules {
        script.push_str("    ");
        script.push_str(rule);
        script.push('\n');
    }
    script.push_str("  }\n}\n");
    script
}

/// How many rules `script` puts in the chain, which the table read back
/// must hold.
pub fn rule_count(egress: &Egress) -> usize {
    script(egress).lines().filter(|line| line.ends_with(" accept") || line.ends_with(" drop")).count()
}

/// Whether `ip` is one of the host's: its IPv4 address itself, or inside
/// the network of its IPv6 one, as the drops name them.
fn ours(ip: IpAddr, host: IpAddr, prefix: u8) -> bool {
    match (ip, host) {
        (IpAddr::V4(_), IpAddr::V4(_)) => ip == host,
        (IpAddr::V6(_), IpAddr::V6(_)) => network(ip, prefix) == network(host, prefix),
        _ => false,
    }
}

/// `ip/prefix` with the host bits cleared, as nft takes a range.
fn network(ip: IpAddr, prefix: u8) -> String {
    match ip {
        IpAddr::V4(v4) => {
            let prefix = prefix.min(32);
            let mask = if prefix == 0 { 0 } else { u32::MAX << (32 - prefix) };
            format!("{}/{prefix}", std::net::Ipv4Addr::from(u32::from(v4) & mask))
        }
        IpAddr::V6(v6) => {
            let prefix = prefix.min(128);
            let mask = if prefix == 0 { 0 } else { u128::MAX << (128 - prefix) };
            format!("{}/{prefix}", std::net::Ipv6Addr::from(u128::from(v6) & mask))
        }
    }
}

/// Whether `listed`, nft's listing of a namespace's table, holds the
/// member's rules: its output hook and as many rules as were loaded.
pub fn holds(listed: &str, egress: &Egress) -> bool {
    let rules = listed.lines().map(str::trim).filter(|line| line.ends_with(" accept") || line.ends_with(" drop")).count();
    listed.contains(&format!("table inet {TABLE}")) && listed.contains("hook output") && rules == rule_count(egress)
}

/// The resolver members ask: the first nameserver the host's resolver
/// settings name that a member can reach, never one on loopback (such as
/// systemd-resolved's stub, whose upstreams are read instead).
pub fn resolver_here() -> Option<IpAddr> {
    ["/run/systemd/resolve/resolv.conf", "/etc/resolv.conf"]
        .iter()
        .filter_map(|path| std::fs::read_to_string(Path::new(path)).ok())
        .find_map(|text| nameserver(&text))
}

/// The first nameserver in a resolv.conf that isn't on loopback.
pub fn nameserver(text: &str) -> Option<IpAddr> {
    text.lines()
        .filter_map(|line| line.trim().strip_prefix("nameserver"))
        .filter_map(|rest| rest.trim().split('%').next()?.parse::<IpAddr>().ok())
        .find(|ip| !ip.is_loopback() && !ip.is_unspecified())
}

/// Every address this host has, with its prefix length, from `ip -j
/// addr`'s output.
pub fn addresses(ip_json: &str) -> Vec<(IpAddr, u8)> {
    let Ok(interfaces) = serde_json::from_str::<Vec<serde_json::Value>>(ip_json) else { return Vec::new() };
    interfaces
        .iter()
        .filter_map(|interface| interface.get("addr_info")?.as_array())
        .flatten()
        .filter_map(|info| {
            let ip: IpAddr = info.get("local")?.as_str()?.parse().ok()?;
            let most = if ip.is_ipv4() { 32 } else { 128 };
            let prefix = info.get("prefixlen").and_then(serde_json::Value::as_u64).and_then(|prefix| u8::try_from(prefix).ok()).unwrap_or(most);
            Some((ip, prefix.min(most)))
        })
        .collect()
}

/// The private address and prefix of this host's first interface on the
/// organization's network (RFC 1918, or unique local), from `ip -j addr`.
pub fn private_here(ip_json: &str) -> Option<(IpAddr, u8)> {
    let interfaces: Vec<serde_json::Value> = serde_json::from_str(ip_json).ok()?;
    interfaces
        .iter()
        .filter_map(|interface| interface.get("addr_info")?.as_array())
        .flatten()
        .filter_map(|info| {
            let ip: IpAddr = info.get("local")?.as_str()?.parse().ok()?;
            let prefix = u8::try_from(info.get("prefixlen")?.as_u64()?).ok()?;
            Some((ip, prefix))
        })
        .find(|(ip, _)| match ip {
            IpAddr::V4(v4) => v4.is_private(),
            IpAddr::V6(v6) => (v6.segments()[0] & 0xfe00) == 0xfc00,
        })
}

#[cfg(test)]
mod tests {
    use super::*;

    fn egress() -> Egress {
        Egress {
            resolver: "10.0.0.2".parse().expect("ip"),
            directory: vec![
                "10.0.0.5:7501".parse().expect("entry"),
                "10.0.0.6:5432".parse().expect("entry"),
                "[fd00::7]:7502".parse().expect("entry"),
                "10.0.0.4:7501".parse().expect("entry"),
                "10.0.0.4:7550".parse().expect("entry"),
                "[2001:db8::77]:7560".parse().expect("entry"),
            ],
            host: vec![
                ("203.0.113.9".parse().expect("ip"), 24),
                ("10.0.0.4".parse().expect("ip"), 24),
                ("2001:db8::9".parse().expect("ip"), 64),
            ],
            own_ports: vec![7501],
            private: Some(("10.0.0.4".parse().expect("ip"), 24)),
            ports: Ports { first: 7501, last: 7599 },
        }
    }

    fn position(script: &str, rule: &str) -> usize {
        script.lines().position(|line| line.trim() == rule).unwrap_or_else(|| panic!("{rule} in\n{script}"))
    }

    #[test]
    fn a_member_reaches_the_resolver_and_its_organization_and_nothing_else_private() {
        let script = script(&egress());
        let accepts = [
            "oifname \"lo\" accept",
            "ct state established,related accept",
            "ip daddr 10.0.0.2 udp dport 53 accept",
            "ip daddr 10.0.0.2 tcp dport 53 accept",
            "meta l4proto { tcp, udp } ip daddr 10.0.0.5 th dport 7501 accept",
            "meta l4proto { tcp, udp } ip6 daddr fd00::7 th dport 7502 accept",
            "meta l4proto { tcp, udp } ip daddr 10.0.0.4 th dport 7501 accept",
        ];
        let drops = [
            "ip daddr 203.0.113.9 drop",
            "ip6 daddr 2001:db8::/64 drop",
            "ip daddr 10.0.0.4 drop",
            "ip daddr 10.0.0.0/24 drop",
            "ip daddr 169.254.0.0/16 drop",
            "ip daddr 127.0.0.0/8 drop",
            "ip daddr 192.0.0.0/24 drop",
            "ip daddr 198.18.0.0/15 drop",
            "ip6 daddr ::ffff:0:0/96 drop",
            "ip6 daddr 64:ff9b::/96 drop",
            "ip6 daddr 2002::/16 drop",
            "ip6 daddr fe80::/10 drop",
        ];
        let last_accept = accepts.iter().map(|rule| position(&script, rule)).max().expect("accepts");
        let first_drop = drops.iter().map(|rule| position(&script, rule)).min().expect("drops");
        assert!(last_accept < first_drop, "what's let through comes before every drop:\n{script}");
        assert!(!script.contains("5432"), "a directory entry off the members' ports isn't let through:\n{script}");
        assert!(!script.contains("7550"), "on the host's own address, only its own members' ports:\n{script}");
        assert!(!script.contains("7560"), "nor on another address in the host's IPv6 network:\n{script}");
        assert!(!script.contains("2001:db8::9"), "an IPv6 address's whole network, never the address alone:\n{script}");
        assert!(!script.contains("dport 53 accept") || script.matches("dport 53 accept").count() == 2, "port 53 only to the resolver");
        assert!(script.contains("hook output") && script.contains("policy accept"), "the rest, the internet, goes out");
        assert!(script.starts_with("table inet claktory {}\ndelete table inet claktory\n"), "made afresh in one transaction");
    }

    #[test]
    fn the_table_read_back_holds_exactly_the_rules_loaded() {
        let egress = egress();
        let loaded = script(&egress).lines().skip(2).collect::<Vec<_>>().join("\n");
        assert!(holds(&loaded, &egress));
        let missing = loaded.lines().filter(|line| !line.contains("169.254")).collect::<Vec<_>>().join("\n");
        assert!(!holds(&missing, &egress), "one rule short");
        assert!(!holds("table inet claktory {\n}\n", &egress));
    }

    #[test]
    fn the_resolver_is_never_a_loopback_stub() {
        assert_eq!(nameserver("nameserver 127.0.0.53\noptions edns0\n"), None);
        assert_eq!(nameserver("# x\nnameserver 127.0.0.53\nnameserver 10.0.0.2\n"), Some("10.0.0.2".parse().expect("ip")));
        assert_eq!(nameserver("nameserver fe80::1%eth0\n"), Some("fe80::1".parse().expect("ip")));
    }

    #[test]
    fn the_hosts_addresses_and_its_private_network_come_from_ip() {
        let json = r#"[{"ifname":"lo","addr_info":[{"local":"127.0.0.1","prefixlen":8}]},
            {"ifname":"eth0","addr_info":[{"local":"203.0.113.9","prefixlen":24},{"local":"2001:db8::9","prefixlen":64}]},
            {"ifname":"ens10","addr_info":[{"local":"10.0.0.4","prefixlen":24}]}]"#;
        assert_eq!(addresses(json).len(), 4);
        assert!(addresses(json).contains(&("2001:db8::9".parse().expect("ip"), 64)));
        assert_eq!(private_here(json), Some(("10.0.0.4".parse().expect("ip"), 24)));
        assert_eq!(network("10.0.0.4".parse().expect("ip"), 24), "10.0.0.0/24");
        assert_eq!(network("fd12:3456::9".parse().expect("ip"), 48), "fd12:3456::/48");
    }
}
