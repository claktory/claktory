//! The browser users' network rules: a pf anchor of the daemon's own,
//! `com.apple/claktory`, under the system's own `anchor "com.apple/*"`, so
//! /etc/pf.conf is never edited. For each browser user, by uid: no TCP or
//! UDP to any private, loopback, link-local, shared, multicast or reserved
//! address, nor any IPv6, the same addresses the Linux runner's nftables
//! refuses. DNS needs no rule: Chrome resolves names through the system
//! (its policy turns its own resolver off), so mDNSResponder, root's, asks
//! the resolvers, and the browser user has no DNS of its own, not even to
//! the router. The rules are made from constants and the users' uids
//! alone, and go to pfctl on its stdin, never through a file.

use std::process::{Command, Stdio};

/// The anchor's name, under the system's `com.apple/*`.
pub(crate) const ANCHOR: &str = "com.apple/claktory";

/// What no browser user reaches over IPv4.
const PRIVATE_V4: [&str; 11] = [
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

/// The anchor's rules for the browser users `uids`.
pub(crate) fn rules(uids: &[u32]) -> String {
    if uids.is_empty() {
        return String::new();
    }
    let users = format!("{{ {} }}", uids.iter().map(u32::to_string).collect::<Vec<_>>().join(", "));
    let mut rules = String::new();
    rules.push_str(&format!("block return out quick inet proto {{ tcp, udp }} from any to {{ {} }} user {users}\n", PRIVATE_V4.join(", ")));
    rules.push_str(&format!("block return out quick inet6 proto {{ tcp, udp }} from any to any user {users}\n"));
    rules
}

/// Loads `rules` into the anchor, replacing it whole, and, when `enable`,
/// turns pf on with a reference of its own (`pfctl -E`): its token, kept to
/// let go of at Remove.
pub(crate) fn load(rules: &str, enable: bool) -> Result<Option<String>, String> {
    let loaded = Command::new("/sbin/pfctl")
        .args(["-a", ANCHOR, "-f", "-"])
        .env_clear()
        .stdin(Stdio::piped())
        .stdout(Stdio::null())
        .stderr(Stdio::piped())
        .spawn()
        .and_then(|mut child| {
            if let Some(mut stdin) = child.stdin.take() {
                use std::io::Write;
                stdin.write_all(rules.as_bytes())?;
            }
            child.wait_with_output()
        });
    let loaded = loaded.map_err(|error| format!("couldn't run pfctl: {error}"))?;
    if !loaded.status.success() {
        return Err(format!("pf didn't take the network rules: {}", String::from_utf8_lossy(&loaded.stderr).trim()));
    }
    if !enable {
        return Ok(None);
    }
    let enabled = Command::new("/sbin/pfctl").arg("-E").env_clear().stdout(Stdio::null()).stderr(Stdio::piped()).output();
    let enabled = enabled.map_err(|error| format!("couldn't run pfctl: {error}"))?;
    if !enabled.status.success() {
        return Err(format!("pf couldn't be turned on: {}", String::from_utf8_lossy(&enabled.stderr).trim()));
    }
    Ok(token(&String::from_utf8_lossy(&enabled.stderr)))
}

/// `pfctl -E`'s token ("Token : 1234…"), to let pf go with at Remove.
fn token(said: &str) -> Option<String> {
    said.lines().find_map(|line| line.trim().strip_prefix("Token : ")).map(str::trim).filter(|token| token.chars().all(|c| c.is_ascii_digit())).map(str::to_owned)
}

/// Empties the anchor, and lets go of pf's reference by `token`.
pub(crate) fn unload(token: Option<&str>) -> Result<(), String> {
    let flushed = Command::new("/sbin/pfctl").args(["-a", ANCHOR, "-F", "all"]).env_clear().stdout(Stdio::null()).stderr(Stdio::null()).status();
    if !flushed.is_ok_and(|status| status.success()) {
        return Err("pf didn't empty the network rules".to_owned());
    }
    if let Some(token) = token {
        let _ = Command::new("/sbin/pfctl").args(["-X", token]).env_clear().stdout(Stdio::null()).stderr(Stdio::null()).status();
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    /// Nothing private and no IPv6, by the browser users' uids, and no
    /// DNS of their own: no rule passes anything.
    #[test]
    fn nothing_private_or_v6_and_no_dns_of_their_own() {
        let rules = rules(&[451, 452]);
        let lines: Vec<&str> = rules.lines().collect();
        assert_eq!(lines.len(), 2);
        for range in ["10.0.0.0/8", "127.0.0.0/8", "169.254.0.0/16", "172.16.0.0/12", "192.168.0.0/16", "100.64.0.0/10"] {
            assert!(lines[0].contains(range), "{range}");
        }
        assert!(lines[0].starts_with("block return out quick inet ") && lines[0].ends_with("user { 451, 452 }"));
        assert!(lines[1].starts_with("block return out quick inet6") && lines[1].ends_with("user { 451, 452 }"));
        assert!(!rules.contains("pass"), "{rules}");
        assert!(super::rules(&[]).is_empty(), "no browser user, no rules");
    }

    #[test]
    fn pfs_token_is_read_from_its_answer() {
        assert_eq!(token("No ALTQ support in kernel\npf enabled\nToken : 13834560458402187527\n"), Some("13834560458402187527".to_owned()));
        assert_eq!(token("pf enabled\nToken : 1; rm\n"), None);
    }
}
