//! Which hosts an app may reach over HTTP: those its approved manifest names.

use std::net::IpAddr;
use std::sync::Arc;

use wasmtime_wasi_http::{Error, RequestOptions, WasiBody, WasiHttpHooks};

/// One of the hosts an app may reach, as `Load.hosts` gives it.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Rule {
    /// "api.telegram.org": HTTPS to that host, on port 443.
    Host(String),
    /// "*.example.com": HTTPS to any host under example.com, on port 443.
    Under(String),
    /// "http://127.0.0.1:8123": exactly that scheme, host and port (for
    /// tests; factoryd doesn't take it in a real manifest).
    Origin { https: bool, host: String, port: u16 },
}

impl Rule {
    /// The rule `text` writes, or None when it isn't one.
    pub fn parse(text: &str) -> Option<Rule> {
        let text = text.trim();
        if let Some((scheme, rest)) = text.split_once("://") {
            let https = match scheme.to_ascii_lowercase().as_str() {
                "https" => true,
                "http" => false,
                _ => return None,
            };
            let (host, port) = rest.trim_end_matches('/').rsplit_once(':')?;
            return Some(Rule::Origin { https, host: name(host)?, port: port.parse().ok()? });
        }
        if let Some(under) = text.strip_prefix("*.") {
            return Some(Rule::Under(name(under)?));
        }
        Some(Rule::Host(name(text)?))
    }

    fn allows(&self, https: bool, host: &str, port: u16) -> bool {
        match self {
            Rule::Host(name) => https && port == 443 && host == name,
            Rule::Under(name) => {
                https && port == 443 && host.strip_suffix(name.as_str()).is_some_and(|sub| sub.len() > 1 && sub.ends_with('.'))
            }
            Rule::Origin { https: scheme, host: name, port: allowed } => https == *scheme && port == *allowed && host == name,
        }
    }
}

/// A host name as rules compare it: lowercase, without a trailing dot.
fn name(host: &str) -> Option<String> {
    let host = host.trim().trim_end_matches('.').to_ascii_lowercase();
    let fine = !host.is_empty() && !host.contains(['/', '@', '*', ' ', '?', '#']) && (host.starts_with('[') || !host.contains(':'));
    fine.then_some(host)
}

/// The rule of `rules` that lets a request go to `uri`, if one does.
fn matched<'a>(rules: &'a [Rule], uri: &http::Uri) -> Option<&'a Rule> {
    let https = match uri.scheme_str() {
        Some(scheme) if scheme.eq_ignore_ascii_case("https") => true,
        Some(scheme) if scheme.eq_ignore_ascii_case("http") => false,
        _ => return None,
    };
    let host = uri.host().and_then(name)?;
    let port = uri.port_u16().unwrap_or(if https { 443 } else { 80 });
    rules.iter().find(|rule| rule.allows(https, &host, port))
}

/// Whether an app may connect to `ip`: never this computer (a loopback or
/// unspecified address), a link-local one (where clouds answer with their
/// machines' credentials), multicast or broadcast. Addresses on the
/// person's own network stay reachable: an app may be made for a server
/// there.
pub fn reachable(ip: IpAddr) -> bool {
    match ip.to_canonical() {
        IpAddr::V4(ip) => {
            !(ip.is_loopback() || ip.octets()[0] == 0 || ip.is_link_local() || ip.is_multicast() || ip.is_broadcast())
        }
        IpAddr::V6(ip) => !(ip.is_loopback() || ip.is_unspecified() || ip.is_unicast_link_local() || ip.is_multicast()),
    }
}

/// Whether every address `uri`'s host has is one an app may connect to
/// (`reachable`); a name that doesn't resolve is left to the connection to
/// fail.
async fn reaches_only_reachable(uri: &http::Uri) -> bool {
    let Some(host) = uri.host() else { return false };
    let host = host.trim_start_matches('[').trim_end_matches(']');
    let port = uri.port_u16().unwrap_or(443);
    if let Ok(ip) = host.parse::<IpAddr>() {
        return reachable(ip);
    }
    match tokio::net::lookup_host((host, port)).await {
        Ok(addresses) => addresses.into_iter().all(|address| reachable(address.ip())),
        Err(_) => true,
    }
}

/// wasi:http's hooks for one app: requests to hosts its rules don't allow
/// are denied before any connection.
pub struct Filter {
    pub rules: Arc<Vec<Rule>>,
}

impl WasiHttpHooks for Filter {
    fn send_request(
        &mut self,
        request: http::Request<WasiBody>,
        options: Option<RequestOptions>,
        _fut: Box<dyn Future<Output = Result<(), Error>> + Send>,
    ) -> Box<dyn Future<Output = Result<(http::Response<WasiBody>, Box<dyn Future<Output = Result<(), Error>> + Send>), Error>> + Send>
    {
        let Some(rule) = matched(&self.rules, request.uri()) else {
            tracing::warn!(uri = %request.uri(), "request denied: not a host the app may reach");
            return Box::new(async { Err(Error::HttpRequestDenied) });
        };
        let exact = matches!(rule, Rule::Origin { .. });
        Box::new(async move {
            use http_body_util::BodyExt;
            if !exact && !reaches_only_reachable(request.uri()).await {
                tracing::warn!(uri = %request.uri(), "request denied: its host leads to this computer or a link-local address");
                return Err(Error::DestinationIpProhibited);
            }
            let (response, io) = wasmtime_wasi_http::default_send_request(request, options).await?;
            Ok((response.map(BodyExt::boxed_unsync), Box::new(io) as Box<dyn Future<Output = _> + Send>))
        })
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn rules(texts: &[&str]) -> Vec<Rule> {
        texts.iter().map(|text| Rule::parse(text).expect(text)).collect()
    }

    fn lets(rules: &[Rule], uri: &str) -> bool {
        matched(rules, &uri.parse().expect(uri)).is_some()
    }

    #[test]
    fn a_named_host_is_reached_over_https_only() {
        let telegram = rules(&["api.telegram.org"]);
        assert!(lets(&telegram, "https://api.telegram.org/bot1/getUpdates"));
        assert!(lets(&telegram, "https://API.Telegram.org./x"));
        assert!(lets(&telegram, "https://api.telegram.org:443/x"));
        assert!(!lets(&telegram, "http://api.telegram.org/x"), "not in the clear");
        assert!(!lets(&telegram, "https://api.telegram.org:8443/x"));
        assert!(!lets(&telegram, "https://telegram.org/x"));
        assert!(!lets(&telegram, "https://api.telegram.org.evil.com/x"));
        assert!(!lets(&telegram, "https://evil.com/?api.telegram.org"));
        assert!(!lets(&telegram, "https://api.telegram.org@evil.com/x"));
    }

    #[test]
    fn a_wildcard_covers_names_under_it_and_an_origin_exactly_itself() {
        let some = rules(&["*.example.com", "http://127.0.0.1:8123"]);
        assert!(lets(&some, "https://a.example.com/"));
        assert!(lets(&some, "https://a.b.example.com/"));
        assert!(!lets(&some, "https://example.com/"));
        assert!(!lets(&some, "https://badexample.com/"));
        assert!(lets(&some, "http://127.0.0.1:8123/x"));
        assert!(!lets(&some, "http://127.0.0.1:8124/x"));
        assert!(!lets(&some, "https://127.0.0.1:8123/x"));
        assert!(!lets(&some, "http://localhost:8123/x"));
        assert!(!lets(&[], "https://a.example.com/"), "no hosts, no requests");
    }

    #[test]
    fn this_computer_and_link_local_addresses_are_never_reached_but_the_network_is() {
        for refused in ["127.0.0.1", "127.8.9.10", "0.0.0.0", "169.254.169.254", "224.0.0.1", "255.255.255.255", "::1", "::", "fe80::1", "ff02::1", "::ffff:127.0.0.1", "::ffff:169.254.169.254"] {
            assert!(!reachable(refused.parse().expect(refused)), "{refused}");
        }
        for fine in ["93.184.216.34", "192.168.1.20", "10.0.0.5", "172.16.3.4", "100.100.1.1", "2606:4700::1111", "fd00::5"] {
            assert!(reachable(fine.parse().expect(fine)), "{fine}");
        }
    }

    #[test]
    fn what_isnt_a_rule_is_refused() {
        for text in ["", "*", "*.", "ftp://x:1", "http://x", "a/b", "user@host", "http://x:port"] {
            assert_eq!(Rule::parse(text), None, "{text:?}");
        }
    }
}
