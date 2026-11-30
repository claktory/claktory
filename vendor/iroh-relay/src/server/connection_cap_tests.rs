//! Claktory: tests of the accept loop's backoff after an accept error and of
//! [`super::RelayConfig::max_connections`].

use std::{
    net::Ipv4Addr,
    num::NonZeroUsize,
    sync::{
        Arc,
        atomic::{AtomicUsize, Ordering},
    },
    time::Duration,
};

use iroh_base::{RelayUrl, SecretKey};
use iroh_dns::dns::DnsResolver;
use tokio::{
    io::{AsyncReadExt, AsyncWriteExt},
    net::TcpStream,
};

use super::{RelayConfig, Server, ServerConfig, http_server};
use crate::{
    client::ClientBuilder,
    tls::{CaTlsConfig, default_provider},
};

/// A relay over plain HTTP on this computer, with `max_connections`.
async fn relay(max_connections: Option<usize>) -> Server {
    let mut relay = RelayConfig::new((Ipv4Addr::LOCALHOST, 0));
    relay.key_cache_capacity = Some(1024);
    relay.max_connections = max_connections.and_then(NonZeroUsize::new);
    Server::spawn(ServerConfig {
        relay: Some(relay),
        quic: None,
        metrics_addr: None,
    })
    .await
    .unwrap()
}

async fn connect(server: &Server) -> TcpStream {
    TcpStream::connect(server.http_addr().unwrap())
        .await
        .unwrap()
}

/// Asks for `/healthz` on `tcp` and reads the status line, if it comes
/// within `wait`.
async fn health(tcp: &mut TcpStream, wait: Duration) -> Option<String> {
    tcp.write_all(b"GET /healthz HTTP/1.1\r\nHost: localhost\r\n\r\n")
        .await
        .unwrap();
    let read = async {
        let mut line = Vec::new();
        while !line.ends_with(b"\r\n") {
            let mut byte = [0u8; 1];
            if tcp.read(&mut byte).await.unwrap() == 0 {
                break;
            }
            line.push(byte[0]);
        }
        String::from_utf8_lossy(&line).trim().to_owned()
    };
    tokio::time::timeout(wait, read).await.ok()
}

#[test]
fn an_accept_error_of_the_listeners_own_waits_and_a_connections_doesnt() {
    use std::io::{Error, ErrorKind};
    // Out of file descriptors (EMFILE), or of memory: not at once again.
    assert_eq!(
        http_server::after_accept_error(&Error::from_raw_os_error(24)),
        http_server::ACCEPT_BACKOFF
    );
    assert_eq!(
        http_server::after_accept_error(&Error::from(ErrorKind::OutOfMemory)),
        http_server::ACCEPT_BACKOFF
    );
    // A connection gone before it was accepted: the next one at once.
    for kind in [
        ErrorKind::ConnectionAborted,
        ErrorKind::ConnectionReset,
        ErrorKind::ConnectionRefused,
        ErrorKind::Interrupted,
    ] {
        assert_eq!(
            http_server::after_accept_error(&Error::from(kind)),
            Duration::ZERO
        );
    }
}

#[tokio::test]
async fn the_cap_holds_the_next_connection_until_a_slot_frees() {
    let server = relay(Some(1)).await;
    let mut first = connect(&server).await;
    // The first takes the one slot, even saying nothing; the next waits,
    // unaccepted, however long.
    let mut next = connect(&server).await;
    assert_eq!(health(&mut next, Duration::from_millis(500)).await, None);
    // The first closes: the next is accepted and answered.
    assert!(health(&mut first, Duration::from_secs(5)).await.is_some());
    drop(first);
    let answered = tokio::time::timeout(Duration::from_secs(5), async {
        let mut line = Vec::new();
        while !line.ends_with(b"\r\n") {
            let mut byte = [0u8; 1];
            if next.read(&mut byte).await.unwrap() == 0 {
                break;
            }
            line.push(byte[0]);
        }
        String::from_utf8_lossy(&line).trim().to_owned()
    })
    .await
    .expect("the next connection is answered once the first closes");
    assert_eq!(answered, "HTTP/1.1 200 OK");
}

#[tokio::test]
async fn a_relay_connection_frees_its_slot_and_no_cap_holds_nothing() {
    let server = relay(Some(1)).await;
    let url: RelayUrl = format!("http://{}", server.http_addr().unwrap())
        .parse()
        .unwrap();
    // A relay connection, open, holds no slot: a plain request is answered.
    let _client = ClientBuilder::new(url, SecretKey::from_bytes(&[1; 32]), DnsResolver::new())
        .tls_client_config(
            CaTlsConfig::default()
                .client_config(default_provider())
                .unwrap(),
        )
        .connect()
        .await
        .unwrap();
    let mut plain = connect(&server).await;
    assert_eq!(
        health(&mut plain, Duration::from_secs(5)).await.as_deref(),
        Some("HTTP/1.1 200 OK")
    );

    // Without a cap, many at once are all accepted.
    let server = relay(None).await;
    let mut quiet = Vec::new();
    for _ in 0..20 {
        quiet.push(connect(&server).await);
    }
    let mut last = connect(&server).await;
    assert_eq!(
        health(&mut last, Duration::from_secs(5)).await.as_deref(),
        Some("HTTP/1.1 200 OK")
    );
}

/// Counts the accept loop's "failed to accept" lines.
struct AcceptFailures(Arc<AtomicUsize>);

impl<S: tracing::Subscriber> tracing_subscriber::Layer<S> for AcceptFailures {
    fn on_event(&self, event: &tracing::Event<'_>, _: tracing_subscriber::layer::Context<'_, S>) {
        struct Message(bool);
        impl tracing::field::Visit for Message {
            fn record_debug(&mut self, _: &tracing::field::Field, value: &dyn std::fmt::Debug) {
                self.0 |= format!("{value:?}").contains("failed to accept connection");
            }
        }
        let mut message = Message(false);
        event.record(&mut message);
        if message.0 {
            self.0.fetch_add(1, Ordering::SeqCst);
        }
    }
}

const CHILD: &str = "IROH_RELAY_ACCEPT_ERROR_CHILD";

/// The child of [`an_accept_error_doesnt_spin`], with few file descriptors:
/// the relay runs out of them while a connection waits to be accepted, so
/// every accept fails; it fails a few times a second, not thousands.
#[tokio::test]
async fn accept_error_child() {
    if std::env::var_os(CHILD).is_none() {
        return;
    }
    use tracing_subscriber::layer::SubscriberExt as _;
    let failures = Arc::new(AtomicUsize::new(0));
    tracing::subscriber::set_global_default(
        tracing_subscriber::registry().with(AcceptFailures(failures.clone())),
    )
    .unwrap();
    let server = relay(None).await;
    let port = server.http_addr().unwrap().port();
    // Another process connects once this one has no descriptor left.
    let mut connector = std::process::Command::new("bash")
        .arg("-c")
        .arg(format!(
            "sleep 0.5; exec 3<>/dev/tcp/127.0.0.1/{port}; sleep 3"
        ))
        .stdin(std::process::Stdio::null())
        .stdout(std::process::Stdio::null())
        .stderr(std::process::Stdio::null())
        .spawn()
        .unwrap();
    let mut held = Vec::new();
    while let Ok(file) = std::fs::File::open("/dev/null") {
        held.push(file);
    }
    tokio::time::sleep(Duration::from_millis(700)).await;
    let before = failures.load(Ordering::SeqCst);
    tokio::time::sleep(Duration::from_secs(1)).await;
    let in_a_second = failures.load(Ordering::SeqCst) - before;
    drop(held);
    let _ = connector.kill();
    let _ = connector.wait();
    assert!(
        (1..=20).contains(&in_a_second),
        "accept failed {in_a_second} times in a second"
    );
}

#[test]
#[cfg(target_os = "linux")]
fn an_accept_error_doesnt_spin() {
    let test = std::env::current_exe().unwrap();
    let status = std::process::Command::new("sh")
        .arg("-c")
        .arg("ulimit -n 128 && exec \"$0\" --exact server::connection_cap_tests::accept_error_child --nocapture")
        .arg(test)
        .env(CHILD, "1")
        .status()
        .unwrap();
    assert!(status.success(), "the child failed: {status}");
}
