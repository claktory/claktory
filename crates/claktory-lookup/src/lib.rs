//! Where an iroh endpoint publishes and looks up where it can be reached:
//! pkarr records holding an endpoint's key, home relay and addresses, never
//! data. One setting, [`Lookup`], chooses n0's public lookup, none at all,
//! or a pkarr relay at a URL (the API iroh-dns-server serves, `PUT` and
//! `GET <url>/<z-base-32 key>`), each request to it signed with the
//! endpoint's own key when asked, so a lookup can answer only the endpoints
//! it knows. [`apply`] puts a setting in place on a running endpoint, in
//! place of the one before.

use std::time::{Duration, SystemTime, UNIX_EPOCH};

use base64::Engine as _;
use iroh::address_lookup::{
    AddrFilter, AddressLookup, AddressLookupBuilder, DEFAULT_PKARR_TTL, DEFAULT_REPUBLISH_INTERVAL, DnsAddressLookup, EndpointData,
    EndpointInfo, Error as LookupError, Item, PkarrPublisher, PkarrResolver,
};
use iroh::{Endpoint, EndpointId, SecretKey};
use iroh_dns::pkarr::SignedPacket;
use n0_future::boxed::BoxStream;
use serde::{Deserialize, Serialize};
use url::Url;

/// What a signed request's signature covers first, before its method, path
/// and time, each on a line of its own.
pub const REQUEST_CONTEXT: &str = "claktory lookup request v1";
/// The signing endpoint's key, hex.
pub const ENDPOINT_HEADER: &str = "Claktory-Endpoint";
/// When it was signed, in seconds since the Unix epoch.
pub const TIME_HEADER: &str = "Claktory-Time";
/// The ed25519 signature, base64url without padding.
pub const SIGNATURE_HEADER: &str = "Claktory-Signature";

/// How long a request to a lookup of one's own may take.
const REQUEST_TIMEOUT: Duration = Duration::from_secs(10);

/// Where an endpoint publishes and looks up addresses.
#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(from = "Written", into = "Written")]
pub enum Lookup {
    /// n0's public lookup: its pkarr relay, and its DNS.
    #[default]
    N0,
    /// Nothing is published or looked up: only addresses known otherwise
    /// are dialed.
    None,
    /// A pkarr relay at `url`, and nothing else: never n0's, even when it
    /// can't be reached.
    Url { url: Url, sign: bool },
}

/// `Lookup` as a settings file writes it: `"n0"`, `"none"`, or
/// `{"url": …, "sign": true}` (signed unless it says otherwise).
#[derive(Serialize, Deserialize)]
#[serde(untagged)]
enum Written {
    Named(Named),
    Url(UrlLookup),
}

#[derive(Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
enum Named {
    N0,
    None,
}

#[derive(Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
struct UrlLookup {
    url: Url,
    #[serde(default = "signed")]
    sign: bool,
}

fn signed() -> bool {
    true
}

impl From<Written> for Lookup {
    fn from(written: Written) -> Self {
        match written {
            Written::Named(Named::N0) => Lookup::N0,
            Written::Named(Named::None) => Lookup::None,
            Written::Url(UrlLookup { url, sign }) => Lookup::Url { url, sign },
        }
    }
}

impl From<Lookup> for Written {
    fn from(lookup: Lookup) -> Self {
        match lookup {
            Lookup::N0 => Written::Named(Named::N0),
            Lookup::None => Written::Named(Named::None),
            Lookup::Url { url, sign } => Written::Url(UrlLookup { url, sign }),
        }
    }
}

/// Whether an endpoint publishes where it can be reached, or only looks
/// others up (a device dialing its Claktory).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Role {
    PublishAndResolve,
    Resolve,
}

/// Why a lookup couldn't be put in place.
#[derive(Debug)]
pub struct Error(String);

impl std::fmt::Display for Error {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str(&self.0)
    }
}

impl std::error::Error for Error {}

fn error(what: &str, source: impl std::fmt::Display) -> Error {
    Error(format!("{what}: {source}"))
}

/// Whether a lookup may be at `url`: over https, or over http only on this
/// machine. Over plain http each request would name, in clear, the
/// endpoint it asks about, and its signature could be replayed.
pub fn allowed(url: &Url) -> bool {
    match url.scheme() {
        "https" => true,
        "http" => match url.host() {
            Some(url::Host::Domain(name)) => name.eq_ignore_ascii_case("localhost"),
            Some(url::Host::Ipv4(address)) => address.is_loopback(),
            Some(url::Host::Ipv6(address)) => address.is_loopback(),
            None => false,
        },
        _ => false,
    }
}

/// The address lookup services `lookup` stands for, on `endpoint`.
pub fn services(lookup: &Lookup, endpoint: &Endpoint, role: Role) -> Result<Vec<Box<dyn AddressLookup>>, Error> {
    let mut services: Vec<Box<dyn AddressLookup>> = Vec::new();
    match lookup {
        Lookup::None => {}
        Lookup::N0 => {
            if role == Role::PublishAndResolve {
                let publisher = PkarrPublisher::n0_dns().into_address_lookup(endpoint).map_err(|e| error("n0's lookup", e))?;
                services.push(Box::new(publisher));
            }
            let resolver = PkarrResolver::n0_dns().into_address_lookup(endpoint).map_err(|e| error("n0's lookup", e))?;
            services.push(Box::new(resolver));
            let dns = DnsAddressLookup::n0_dns().into_address_lookup(endpoint).map_err(|e| error("n0's DNS lookup", e))?;
            services.push(Box::new(dns));
        }
        Lookup::Url { url, sign } => {
            if !allowed(url) {
                return Err(Error(format!("a lookup must be https, or http on this machine: {url}")));
            }
            let client = client(endpoint.tls_config().clone()).map_err(|e| error("the lookup's client", e))?;
            let relay = Relay { client, url: url.clone(), key: endpoint.secret_key().clone(), sign: *sign };
            services.push(Box::new(Resolver(relay.clone())));
            if role == Role::PublishAndResolve {
                services.push(Box::new(Publisher::new(relay)));
            }
        }
    }
    Ok(services)
}

/// Puts `lookup` in place of the address lookup `endpoint` uses now, while
/// it runs: what it published goes to the new one at once.
pub fn apply(endpoint: &Endpoint, lookup: &Lookup, role: Role) -> Result<(), Error> {
    let services = services(lookup, endpoint, role)?;
    let installed = endpoint.address_lookup().map_err(|e| error("the endpoint", e))?;
    installed.clear();
    for service in services {
        installed.add_boxed(service);
    }
    Ok(())
}

/// The client a lookup is asked through: never following a redirect, which
/// would take the signature headers to another host.
fn client(tls: rustls::ClientConfig) -> reqwest::Result<reqwest::Client> {
    reqwest::Client::builder().tls_backend_preconfigured(tls).timeout(REQUEST_TIMEOUT).redirect(reqwest::redirect::Policy::none()).build()
}

/// A `Claktory-Signature` header's value, the lookup's and the door's
/// alike: the signature's 64 bytes in base64url without padding, as every
/// b64 in Claktory's interfaces.
pub fn signature_header(signature: &[u8; 64]) -> String {
    base64::engine::general_purpose::URL_SAFE_NO_PAD.encode(signature)
}

/// The 64 bytes a `Claktory-Signature` header holds; None for anything
/// else, base64 of another kind included.
pub fn signature_of_header(value: &str) -> Option<[u8; 64]> {
    base64::engine::general_purpose::URL_SAFE_NO_PAD.decode(value).ok()?.try_into().ok()
}

/// The message a request's signature covers.
pub fn signed_message(method: &str, path: &str, time: u64) -> String {
    format!("{REQUEST_CONTEXT}\n{method}\n{path}\n{time}")
}

/// The headers that sign a request of `method` to `path` at `time` with
/// `key`: its endpoint, the time and the signature, in that order.
pub fn signature_headers(key: &SecretKey, method: &str, path: &str, time: u64) -> [(&'static str, String); 3] {
    let signature = key.sign(signed_message(method, path, time).as_bytes());
    [
        (ENDPOINT_HEADER, key.public().to_string()),
        (TIME_HEADER, time.to_string()),
        (SIGNATURE_HEADER, signature_header(&signature.to_bytes())),
    ]
}

/// A pkarr relay of one's own, as one endpoint talks to it.
#[derive(Clone, Debug)]
struct Relay {
    client: reqwest::Client,
    url: Url,
    key: SecretKey,
    sign: bool,
}

impl Relay {
    /// `url` with `endpoint`'s key as its last segment.
    fn url_of(&self, endpoint: &EndpointId) -> Result<Url, Error> {
        let mut url = self.url.clone();
        url.path_segments_mut().map_err(|()| Error(format!("not a lookup URL: {}", self.url)))?.pop_if_empty().push(&endpoint.to_z32());
        Ok(url)
    }

    fn request(&self, method: reqwest::Method, url: Url) -> reqwest::RequestBuilder {
        let mut request = self.client.request(method.clone(), url.clone());
        if self.sign {
            let time = SystemTime::now().duration_since(UNIX_EPOCH).map_or(0, |since| since.as_secs());
            for (name, value) in signature_headers(&self.key, method.as_str(), url.path(), time) {
                request = request.header(name, value);
            }
        }
        request
    }

    async fn resolve(&self, endpoint: EndpointId) -> Result<SignedPacket, Error> {
        let response = self.request(reqwest::Method::GET, self.url_of(&endpoint)?).send().await.map_err(|e| error("lookup", e))?;
        if !response.status().is_success() {
            return Err(Error(format!("lookup answered {}", response.status())));
        }
        let payload = response.bytes().await.map_err(|e| error("lookup", e))?;
        SignedPacket::from_relay_payload(&endpoint, &payload).map_err(|e| error("a record that doesn't verify", e))
    }

    async fn publish(&self, packet: &SignedPacket) -> Result<(), Error> {
        let url = self.url_of(&packet.public_key())?;
        let response =
            self.request(reqwest::Method::PUT, url).body(packet.to_relay_payload()).send().await.map_err(|e| error("publishing", e))?;
        if !response.status().is_success() {
            return Err(Error(format!("the lookup answered {}", response.status())));
        }
        Ok(())
    }
}

#[derive(Debug)]
struct Resolver(Relay);

impl AddressLookup for Resolver {
    fn resolve(&self, endpoint_id: EndpointId) -> Option<BoxStream<Result<Item, LookupError>>> {
        let relay = self.0.clone();
        let found = async move {
            let packet = relay.resolve(endpoint_id).await.map_err(|e| LookupError::from_err("pkarr", e))?;
            let info = EndpointInfo::from_pkarr_signed_packet(&packet).map_err(|e| LookupError::from_err("pkarr", e))?;
            Ok(Item::new(info, "pkarr", None))
        };
        Some(Box::pin(n0_future::stream::once_future(found)))
    }
}

/// Publishes the endpoint's relay (never its IP addresses, as n0's
/// publisher) whenever it changes, again every
/// `DEFAULT_REPUBLISH_INTERVAL`, and after a failure a second longer each
/// time; until dropped.
#[derive(Debug)]
struct Publisher {
    endpoint_id: EndpointId,
    latest: tokio::sync::watch::Sender<Option<EndpointInfo>>,
    _task: n0_future::task::AbortOnDropHandle<()>,
}

impl Publisher {
    fn new(relay: Relay) -> Self {
        let endpoint_id = relay.key.public();
        let (latest, mut changed) = tokio::sync::watch::channel::<Option<EndpointInfo>>(None);
        let task = n0_future::task::spawn(async move {
            let mut failures = 0u64;
            loop {
                let info = changed.borrow_and_update().clone();
                let wait = match info {
                    None => Duration::MAX,
                    Some(info) => match publish(&relay, &info).await {
                        Ok(()) => {
                            failures = 0;
                            DEFAULT_REPUBLISH_INTERVAL
                        }
                        Err(why) => {
                            failures += 1;
                            tracing::warn!(url = %relay.url, %why, failures, "could not publish to the lookup");
                            Duration::from_secs(failures)
                        }
                    },
                };
                tokio::select! {
                    moved = changed.changed() => if moved.is_err() { return },
                    () = tokio::time::sleep(wait.min(Duration::from_secs(60 * 60 * 24))) => {}
                }
            }
        });
        Publisher { endpoint_id, latest, _task: n0_future::task::AbortOnDropHandle::new(task) }
    }
}

async fn publish(relay: &Relay, info: &EndpointInfo) -> Result<(), Error> {
    let packet = info.to_pkarr_signed_packet(&relay.key, DEFAULT_PKARR_TTL).map_err(|e| error("a record", e))?;
    relay.publish(&packet).await
}

impl AddressLookup for Publisher {
    fn publish(&self, data: &EndpointData) {
        let data = data.apply_filter(&AddrFilter::relay_only()).into_owned();
        self.latest.send_replace(Some(EndpointInfo::from_parts(self.endpoint_id, data)));
    }
}

#[cfg(any(test, feature = "stand-in"))]
pub mod stand_in;
#[cfg(test)]
mod tests;
