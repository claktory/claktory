use std::collections::HashMap;

use base64::Engine as _;
use iroh::{PublicKey, RelayUrl, SecretKey, Signature};

use super::*;
use crate::stand_in::{Seen, StandIn};

#[test]
fn a_lookup_reads_as_a_settings_file_writes_it() {
    let read = |json: &str| serde_json::from_str::<Lookup>(json).map_err(|error| error.to_string());
    assert_eq!(read(r#""n0""#), Ok(Lookup::N0));
    assert_eq!(read(r#""none""#), Ok(Lookup::None));
    let url: Url = "https://lookup.example/pkarr".parse().unwrap();
    assert_eq!(
        read(r#"{"url": "https://lookup.example/pkarr"}"#),
        Ok(Lookup::Url { url: url.clone(), sign: true }),
        "signed unless it says so"
    );
    assert_eq!(read(r#"{"url": "https://lookup.example/pkarr", "sign": false}"#), Ok(Lookup::Url { url: url.clone(), sign: false }));
    assert!(read(r#""n1""#).is_err());
    assert!(read(r#"{"url": "https://lookup.example/pkarr", "signs": true}"#).is_err(), "a misspelt field isn't taken as unsigned");
    assert!(read(r#"{"url": "not a url"}"#).is_err());
    for lookup in [Lookup::N0, Lookup::None, Lookup::Url { url, sign: false }] {
        assert_eq!(read(&serde_json::to_string(&lookup).unwrap()), Ok(lookup));
    }
}

/// The client `services` builds, from a TLS config of its own (the
/// stand-in speaks plain HTTP).
fn lookup_client() -> reqwest::Client {
    let provider = std::sync::Arc::new(rustls::crypto::ring::default_provider());
    let tls = rustls::ClientConfig::builder_with_provider(provider)
        .with_safe_default_protocol_versions()
        .expect("TLS versions")
        .with_root_certificates(rustls::RootCertStore::empty())
        .with_no_client_auth();
    client(tls).expect("a client")
}

fn relay(url: &Url, key: &SecretKey, sign: bool) -> Relay {
    Relay { client: lookup_client(), url: url.clone(), key: key.clone(), sign }
}

fn home_relay(info: &EndpointInfo) -> Vec<RelayUrl> {
    info.relay_urls().cloned().collect()
}

#[tokio::test]
async fn a_signed_lookup_answers_only_the_endpoints_it_knows() {
    let (claktory, device, stranger) = (SecretKey::generate(), SecretKey::generate(), SecretKey::generate());
    let lookup = StandIn::run(Some(vec![claktory.public(), device.public()])).await;
    let path = format!("/pkarr/{}", claktory.public().to_z32());

    let home: RelayUrl = "https://relay.example/".parse().unwrap();
    let publisher = Publisher::new(relay(&lookup.url, &claktory, true));
    let mut data = EndpointData::new(Vec::new());
    data.add_relay_url(home.clone());
    data.add_ip_addrs(vec!["192.0.2.7:4433".parse().unwrap()]);
    publisher.publish(&data);
    let put = Seen { method: "PUT".into(), path: path.clone(), signer: Some(claktory.public()) };
    assert!(lookup.heard(&put, Duration::from_secs(5)).await);
    assert_eq!(lookup.seen(), [put], "published once, signed by the Claktory's key");

    // A device it knows finds the Claktory's home relay, and only that:
    // its addresses aren't published.
    let found = relay(&lookup.url, &device, true).resolve(claktory.public()).await.expect("found");
    let info = EndpointInfo::from_pkarr_signed_packet(&found).expect("a record");
    assert_eq!((home_relay(&info), info.ip_addrs().count()), (vec![home], 0));

    // Anyone else, or a request that isn't signed, is turned away.
    assert!(relay(&lookup.url, &stranger, true).resolve(claktory.public()).await.is_err());
    assert!(relay(&lookup.url, &device, false).resolve(claktory.public()).await.is_err());
    let seen = lookup.seen();
    let signers: Vec<_> = seen.iter().map(|seen| (seen.method.as_str(), seen.path == path, seen.signer)).collect();
    assert_eq!(
        signers,
        [
            ("PUT", true, Some(claktory.public())),
            ("GET", true, Some(device.public())),
            ("GET", true, Some(stranger.public())),
            ("GET", true, None)
        ]
    );
}

#[tokio::test]
async fn a_record_another_key_signed_is_never_taken() {
    let (claktory, forger) = (SecretKey::generate(), SecretKey::generate());
    let lookup = StandIn::run(None).await;
    // The forger's record, put where the Claktory's would be.
    let mut data = EndpointData::new(Vec::new());
    data.add_relay_url("https://forged.example/".parse().unwrap());
    let forged = EndpointInfo::from_parts(forger.public(), data).to_pkarr_signed_packet(&forger, DEFAULT_PKARR_TTL).unwrap();
    let path = relay(&lookup.url, &forger, false).url_of(&claktory.public()).unwrap();
    let response = lookup_client().put(path).body(forged.to_relay_payload()).send().await.unwrap();
    assert!(response.status().is_success());

    assert!(relay(&lookup.url, &claktory, false).resolve(claktory.public()).await.is_err());
}

#[test]
fn the_signature_covers_the_method_path_and_time() {
    let key = SecretKey::generate();
    let [(endpoint, hex), (time, when), (signature, value)] = signature_headers(&key, "GET", "/pkarr/abc", 1_700_000_000);
    assert_eq!((endpoint, time, signature), ("Claktory-Endpoint", "Claktory-Time", "Claktory-Signature"));
    let headers = HashMap::from([
        ("claktory-endpoint".to_owned(), hex),
        ("claktory-time".to_owned(), when),
        ("claktory-signature".to_owned(), value),
    ]);
    let header = &headers["claktory-signature"];
    assert!(!header.contains(['=', '+', '/']), "base64url without padding: {header}");
    let signature = Signature::from_bytes(&signature_of_header(header).expect("64 bytes"));
    let padded = base64::engine::general_purpose::STANDARD.encode(signature.to_bytes());
    assert_eq!(signature_of_header(&padded), None, "never base64 of another kind");
    let verifies = |method: &str, path: &str, time: u64| {
        let message = format!("claktory lookup request v1\n{method}\n{path}\n{time}");
        key.public().verify(message.as_bytes(), &signature).is_ok()
    };
    assert!(verifies("GET", "/pkarr/abc", 1_700_000_000));
    assert!(!verifies("PUT", "/pkarr/abc", 1_700_000_000));
    assert!(!verifies("GET", "/pkarr/abd", 1_700_000_000));
    assert!(!verifies("GET", "/pkarr/abc", 1_700_000_001));
    assert_eq!(headers["claktory-endpoint"].parse::<PublicKey>().unwrap(), key.public());
}

#[test]
fn a_lookup_is_https_or_on_this_machine() {
    let allowed = |url: &str| allowed(&url.parse().unwrap());
    for url in
        ["https://lookup.example/pkarr", "http://127.0.0.1:8080/pkarr", "http://[::1]/pkarr", "http://localhost/pkarr", "http://LOCALHOST/"]
    {
        assert!(allowed(url), "{url}");
    }
    for url in ["http://lookup.example/pkarr", "http://10.0.0.4/pkarr", "http://127.0.0.1.example/", "ftp://lookup.example/"] {
        assert!(!allowed(url), "{url}");
    }
}

#[tokio::test]
async fn a_lookup_that_redirects_elsewhere_is_never_followed() {
    use tokio::io::{AsyncReadExt, AsyncWriteExt};

    let key = SecretKey::generate();
    let elsewhere = StandIn::run(None).await;
    let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    let url: Url = format!("http://{}/pkarr", listener.local_addr().unwrap()).parse().unwrap();
    let to = elsewhere.url.clone();
    tokio::spawn(async move {
        while let Ok((mut stream, _)) = listener.accept().await {
            let mut request = [0; 4096];
            let _ = stream.read(&mut request).await;
            let moved = format!("HTTP/1.1 307 Temporary Redirect\r\nlocation: {to}/x\r\ncontent-length: 0\r\nconnection: close\r\n\r\n");
            let _ = stream.write_all(moved.as_bytes()).await;
        }
    });

    assert!(relay(&url, &key, true).resolve(key.public()).await.is_err());
    tokio::time::sleep(Duration::from_millis(200)).await;
    assert_eq!(elsewhere.seen(), [], "the signed request never went to the other host");
}
