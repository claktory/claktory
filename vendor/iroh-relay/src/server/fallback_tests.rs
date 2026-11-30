//! Claktory: tests of the fallback hook ([`super::Fallback`]).

use std::{
    future::Future,
    net::{Ipv4Addr, SocketAddr},
    pin::Pin,
    sync::{
        Arc, Mutex,
        atomic::{AtomicUsize, Ordering},
    },
    time::Duration,
};

use bytes::Bytes;
use http::{Request, Response, StatusCode, header::SEC_WEBSOCKET_PROTOCOL};
use http_body_util::{BodyExt, Full};
use hyper::body::Incoming;
use iroh_base::{EndpointId, RelayUrl, SecretKey};
use iroh_dns::dns::DnsResolver;
use n0_future::{SinkExt, StreamExt};
use tokio::{
    io::{AsyncRead, AsyncReadExt, AsyncWrite, AsyncWriteExt},
    net::TcpStream,
};

use super::{
    Access, AccessControl, CertConfig, ClientRequest, Fallback, RelayConfig, Server, ServerConfig,
    TlsConfig, http_server::BytesBody,
};
use crate::{
    KeyCache,
    client::{Client, ClientBuilder, conn::Conn},
    http::ProtocolVersion,
    protos::{
        handshake,
        relay::{ClientToRelayMsg, Datagrams, RelayToClientMsg},
    },
    tls::{CaTlsConfig, default_provider, make_dangerous_client_config},
};

type Answer = Pin<Box<dyn Future<Output = Response<BytesBody>> + Send>>;

/// A fallback answering with `answer`, counting its calls.
struct TestFallback {
    calls: AtomicUsize,
    answer: Box<dyn Fn(Request<Incoming>, SocketAddr) -> Answer + Send + Sync>,
}

impl std::fmt::Debug for TestFallback {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("TestFallback").finish_non_exhaustive()
    }
}

impl Fallback for TestFallback {
    fn call(&self, request: Request<Incoming>, peer: SocketAddr) -> Answer {
        self.calls.fetch_add(1, Ordering::SeqCst);
        (self.answer)(request, peer)
    }
}

impl TestFallback {
    fn new(
        answer: impl Fn(Request<Incoming>, SocketAddr) -> Answer + Send + Sync + 'static,
    ) -> Arc<Self> {
        Arc::new(Self {
            calls: AtomicUsize::new(0),
            answer: Box::new(answer),
        })
    }

    fn calls(&self) -> usize {
        self.calls.load(Ordering::SeqCst)
    }
}

fn body(text: impl Into<Bytes>) -> BytesBody {
    Box::new(Full::new(text.into()))
}

/// Says the peer it was given, and the path.
fn saying_the_peer() -> Arc<TestFallback> {
    TestFallback::new(|request, peer| {
        let path = request.uri().path().to_owned();
        Box::pin(async move {
            Response::builder()
                .status(StatusCode::OK)
                .body(body(format!("{peer} {path}")))
                .unwrap()
        })
    })
}

/// An access control that counts what it's asked, and denies one endpoint.
#[derive(Debug, Default)]
struct Counting {
    connects: AtomicUsize,
    forwards: AtomicUsize,
    denied: Mutex<Option<EndpointId>>,
}

impl AccessControl for Counting {
    async fn on_connect(&self, request: &ClientRequest) -> Access {
        self.connects.fetch_add(1, Ordering::SeqCst);
        if *self.denied.lock().unwrap() == Some(request.endpoint_id()) {
            Access::Deny { reason: None }
        } else {
            Access::Allow
        }
    }

    fn allow_forward(&self, _src: EndpointId, _dst: EndpointId, _bytes: usize) -> bool {
        self.forwards.fetch_add(1, Ordering::SeqCst);
        true
    }
}

impl Counting {
    fn connects(&self) -> usize {
        self.connects.load(Ordering::SeqCst)
    }

    fn forwards(&self) -> usize {
        self.forwards.load(Ordering::SeqCst)
    }
}

/// A relay over plain HTTP on this computer.
async fn relay(
    fallback: Option<Arc<TestFallback>>,
    access: Arc<Counting>,
    establish_timeout: Option<Duration>,
) -> Server {
    let mut relay = RelayConfig::new((Ipv4Addr::LOCALHOST, 0));
    relay.key_cache_capacity = Some(1024);
    relay.access = access;
    relay.fallback = fallback.map(|fallback| fallback as Arc<dyn Fallback>);
    relay.establish_timeout = establish_timeout;
    Server::spawn(ServerConfig {
        relay: Some(relay),
        quic: None,
        metrics_addr: None,
    })
    .await
    .unwrap()
}

fn relay_url(server: &Server) -> RelayUrl {
    format!("http://{}", server.http_addr().unwrap())
        .parse()
        .unwrap()
}

async fn client(server: &Server, key: &SecretKey) -> Client {
    ClientBuilder::new(relay_url(server), key.clone(), DnsResolver::new())
        .tls_client_config(
            CaTlsConfig::default()
                .client_config(default_provider())
                .unwrap(),
        )
        .connect()
        .await
        .unwrap()
}

/// Sends from `from` to `to`'s key until `to` hears it.
async fn exchange_datagrams<S, R>(
    from: &mut S,
    to: &mut R,
    to_key: EndpointId,
    from_key: EndpointId,
) where
    S: n0_future::Sink<ClientToRelayMsg> + Unpin,
    S::Error: std::fmt::Debug,
    R: n0_future::Stream<Item = Result<RelayToClientMsg, crate::client::RecvError>> + Unpin,
{
    let msg = Datagrams::from("through the relay");
    for _ in 0..10 {
        from.send(ClientToRelayMsg::Datagrams {
            dst_endpoint_id: to_key,
            datagrams: msg.clone(),
        })
        .await
        .unwrap();
        let Ok(heard) = tokio::time::timeout(Duration::from_millis(500), to.next()).await else {
            continue;
        };
        assert_eq!(
            heard.expect("stream finished").unwrap(),
            RelayToClientMsg::Datagrams {
                remote_endpoint_id: from_key,
                datagrams: msg,
            }
        );
        return;
    }
    panic!("the datagram never arrived");
}

/// A response read off a connection: status, headers and body.
#[derive(Debug)]
struct Read {
    status: u16,
    headers: Vec<(String, String)>,
    body: Vec<u8>,
}

impl Read {
    fn header(&self, name: &str) -> Vec<&str> {
        self.headers
            .iter()
            .filter(|(key, _)| key.eq_ignore_ascii_case(name))
            .map(|(_, value)| value.as_str())
            .collect()
    }

    fn text(&self) -> String {
        String::from_utf8_lossy(&self.body).into_owned()
    }
}

/// Writes `request` and reads one response with a Content-Length (or
/// none) off `io`, leaving the connection open.
async fn ask<S: AsyncRead + AsyncWrite + Unpin>(
    io: &mut S,
    request: &str,
) -> std::io::Result<Read> {
    io.write_all(request.as_bytes()).await?;
    let mut head = Vec::new();
    while !head.ends_with(b"\r\n\r\n") {
        let mut byte = [0u8; 1];
        if io.read(&mut byte).await? == 0 {
            return Err(std::io::ErrorKind::UnexpectedEof.into());
        }
        head.push(byte[0]);
    }
    let head = String::from_utf8(head).unwrap();
    let mut lines = head.split("\r\n");
    let status = lines
        .next()
        .unwrap()
        .split(' ')
        .nth(1)
        .unwrap()
        .parse()
        .unwrap();
    let headers: Vec<(String, String)> = lines
        .filter_map(|line| line.split_once(": "))
        .map(|(key, value)| (key.to_owned(), value.to_owned()))
        .collect();
    let length = headers
        .iter()
        .find(|(key, _)| key.eq_ignore_ascii_case("content-length"))
        .map_or(0, |(_, value)| value.parse().unwrap());
    let mut body = vec![0u8; length];
    io.read_exact(&mut body).await?;
    Ok(Read {
        status,
        headers,
        body,
    })
}

fn get(path: &str) -> String {
    format!("GET {path} HTTP/1.1\r\nHost: localhost\r\n\r\n")
}

async fn connect(server: &Server) -> TcpStream {
    TcpStream::connect(server.http_addr().unwrap())
        .await
        .unwrap()
}

/// A connection to the relay as a duplex stream, so a relay connection can
/// be made on it after plain requests.
async fn bridged(server: &Server) -> tokio::io::DuplexStream {
    let mut tcp = connect(server).await;
    let (ours, mut theirs) = tokio::io::duplex(1 << 16);
    tokio::spawn(async move {
        let _ = tokio::io::copy_bidirectional(&mut tcp, &mut theirs).await;
    });
    ours
}

/// A relay connection made on `io`, which may have carried plain requests.
async fn relay_on(io: tokio::io::DuplexStream, key: &SecretKey) -> Result<Conn, handshake::Error> {
    let stream = crate::client::streams::MaybeTlsStream::Test(io);
    let (websocket, response) = tokio_websockets::ClientBuilder::new()
        .uri("ws://localhost/relay")
        .unwrap()
        .add_header(
            SEC_WEBSOCKET_PROTOCOL,
            ProtocolVersion::all_as_header_value(),
        )
        .unwrap()
        .connect_on(stream)
        .await
        .unwrap();
    assert_eq!(response.status(), StatusCode::SWITCHING_PROTOCOLS);
    let version = response
        .headers()
        .get(SEC_WEBSOCKET_PROTOCOL)
        .and_then(|value| value.to_str().ok())
        .and_then(ProtocolVersion::match_from_str)
        .unwrap();
    Conn::new(websocket, KeyCache::test(), key, version).await
}

fn key(seed: u8) -> SecretKey {
    SecretKey::from_bytes(&[seed; 32])
}

/// 1. Without a fallback, a path the relay has no route for gets its 404,
/// as before the hook.
#[tokio::test]
async fn without_a_fallback_an_unrouted_path_is_the_relays_404() {
    let server = relay(None, Arc::default(), None).await;
    for request in [
        get("/nowhere"),
        "POST /nowhere?x=1 HTTP/1.1\r\nHost: localhost\r\nContent-Length: 2\r\n\r\nhi".to_owned(),
        "POST /relay HTTP/1.1\r\nHost: localhost\r\nContent-Length: 0\r\n\r\n".to_owned(),
    ] {
        let read = ask(&mut connect(&server).await, &request).await.unwrap();
        assert_eq!(
            (read.status, read.text().as_str()),
            (404, "Not Found"),
            "{request}"
        );
        assert_eq!(read.header("content-length"), ["9"]);
        // Upstream's 404 adds the default headers to a response that has
        // them already.
        assert_eq!(read.header("strict-transport-security").len(), 2);
    }
}

/// 2. The relay's own routes never reach the fallback; relay clients
/// connect and exchange datagrams, asked of the access control as before;
/// and a relay connection after a fallback request on the same connection
/// is checked as a fresh one is.
#[tokio::test]
async fn the_relays_routes_stay_its_own_and_a_fallback_request_admits_nothing() {
    let fallback = saying_the_peer();
    let access = Arc::new(Counting::default());
    let server = relay(Some(fallback.clone()), access.clone(), None).await;

    let mut io = connect(&server).await;
    let read = ask(&mut io, &get("/")).await.unwrap();
    assert!(read.status == 200 && read.text().contains("iroh.computer"));
    let read = ask(&mut io, &get("/index.html")).await.unwrap();
    assert!(read.status == 200 && read.text().contains("iroh.computer"));
    let read = ask(&mut io, &get("/ping")).await.unwrap();
    assert_eq!(read.status, 200);
    assert_eq!(read.header("access-control-allow-origin"), ["*"]);
    let read = ask(&mut io, &get("/generate_204")).await.unwrap();
    assert_eq!(
        (read.status, read.header("x-iroh-response").len()),
        (204, 0)
    );
    let read = ask(
        &mut io,
        "GET /generate_204 HTTP/1.1\r\nHost: localhost\r\nX-Iroh-Challenge: abc123\r\n\r\n",
    )
    .await
    .unwrap();
    assert_eq!(
        (read.status, read.header("x-iroh-response")),
        (204, vec!["response abc123"])
    );
    let read = ask(&mut io, &get("/robots.txt")).await.unwrap();
    assert_eq!(
        (read.status, read.text().as_str()),
        (200, "User-agent: *\nDisallow: /\n")
    );
    let read = ask(&mut io, &get("/healthz")).await.unwrap();
    assert!(read.status == 200 && read.text().contains("\"ok\""));
    // The relay endpoint, of any method, without an upgrade.
    let read = ask(&mut io, &get("/relay")).await.unwrap();
    assert_eq!(read.status, 400);
    let read = ask(
        &mut io,
        "POST /relay HTTP/1.1\r\nHost: localhost\r\nContent-Length: 0\r\n\r\n",
    )
    .await
    .unwrap();
    assert_eq!((read.status, read.text().as_str()), (404, "Not Found"));
    assert_eq!(
        fallback.calls(),
        0,
        "the relay's routes never reach the fallback"
    );
    let read = ask(&mut io, &get("/door")).await.unwrap();
    assert!(
        read.status == 200 && read.text().ends_with(" /door"),
        "{read:?}"
    );
    assert_eq!((fallback.calls(), access.connects()), (1, 0));

    let (a, b) = (key(1), key(2));
    let mut client_a = client(&server, &a).await;
    let mut client_b = client(&server, &b).await;
    exchange_datagrams(&mut client_a, &mut client_b, b.public(), a.public()).await;
    assert_eq!(access.connects(), 2);
    assert!(access.forwards() > 0, "allow_forward is still asked");

    // Denied on a connection that carried a fallback request first, as it
    // would be on a fresh one.
    let denied = key(3);
    *access.denied.lock().unwrap() = Some(denied.public());
    let mut io = bridged(&server).await;
    let read = ask(&mut io, &get("/door?first")).await.unwrap();
    assert_eq!(read.status, 200);
    assert_eq!(access.connects(), 2, "a fallback request asks nothing");
    let refused = relay_on(io, &denied).await;
    assert!(
        matches!(refused, Err(handshake::Error::ServerDeniedAuth { .. })),
        "{refused:?}"
    );
    assert_eq!(access.connects(), 3);

    // Admitted the same way, only through the access control.
    let allowed = key(4);
    let mut io = bridged(&server).await;
    let read = ask(&mut io, &get("/door")).await.unwrap();
    assert_eq!(read.status, 200);
    let mut conn = relay_on(io, &allowed).await.unwrap();
    assert_eq!(access.connects(), 4);
    exchange_datagrams(&mut conn, &mut client_b, b.public(), allowed.public()).await;
    assert_eq!(fallback.calls(), 3);
}

/// 3. A large POST reaches the fallback whole and streamed, with its
/// method, path, query and headers; the relay's default headers are added
/// to the answer only where the fallback set none of that name.
#[tokio::test]
async fn a_post_reaches_the_fallback_streamed_and_its_answer_gets_the_default_headers() {
    let seen = Arc::new(Mutex::new(None));
    let kept = seen.clone();
    let fallback = TestFallback::new(move |request, _peer| {
        let kept = kept.clone();
        Box::pin(async move {
            let (parts, mut incoming) = request.into_parts();
            let (mut bytes, mut frames) = (0usize, 0usize);
            while let Some(frame) = incoming.frame().await {
                if let Ok(data) = frame.unwrap().into_data() {
                    bytes += data.len();
                    frames += 1;
                }
            }
            *kept.lock().unwrap() = Some((parts, bytes, frames));
            Response::builder()
                .status(StatusCode::CREATED)
                .header("Content-Security-Policy", "default-src 'self'")
                .header("X-Door", "yes")
                .body(body("stored"))
                .unwrap()
        })
    });
    let server = relay(Some(fallback.clone()), Arc::default(), None).await;
    let url = format!(
        "http://{}/v1/upload?name=a%20b&n=2",
        server.http_addr().unwrap()
    );
    let response = reqwest::Client::builder()
        .use_preconfigured_tls(make_dangerous_client_config())
        .build()
        .unwrap()
        .post(url)
        .header("X-Test", "one")
        .header("Authorization", "Bearer abc")
        .body(vec![7u8; 1 << 20])
        .send()
        .await
        .unwrap();
    assert_eq!(response.status(), 201);
    let headers = response.headers().clone();
    assert_eq!(response.text().await.unwrap(), "stored");

    let (parts, bytes, frames) = seen.lock().unwrap().take().unwrap();
    assert_eq!(parts.method, http::Method::POST);
    assert_eq!(parts.uri.path(), "/v1/upload");
    assert_eq!(parts.uri.query(), Some("name=a%20b&n=2"));
    assert_eq!(parts.headers["x-test"], "one");
    assert_eq!(parts.headers["authorization"], "Bearer abc");
    assert_eq!(bytes, 1 << 20);
    assert!(frames > 1, "streamed, not buffered whole: {frames} frame");

    assert_eq!(headers["x-door"], "yes");
    let policies: Vec<_> = headers.get_all("content-security-policy").iter().collect();
    assert_eq!(
        policies,
        ["default-src 'self'"],
        "the fallback's own, alone"
    );
    assert_eq!(
        headers["strict-transport-security"], "max-age=63072000; includeSubDomains",
        "a default header it didn't set"
    );
}

fn tls_server_config() -> rustls::ServerConfig {
    let cert = rcgen::generate_simple_self_signed(vec!["localhost".to_string()]).unwrap();
    let key = rustls::pki_types::PrivatePkcs8KeyDer::from(cert.signing_key.serialize_der());
    rustls::ServerConfig::builder_with_provider(Arc::new(rustls::crypto::ring::default_provider()))
        .with_safe_default_protocol_versions()
        .unwrap()
        .with_no_client_auth()
        .with_single_cert(vec![cert.cert.der().clone()], key.into())
        .unwrap()
}

/// 4. `peer` is the client socket's address, over HTTP and over TLS, never
/// a header; and the captive portal's listener never reaches the fallback.
#[tokio::test]
async fn the_peer_is_the_client_socket_over_http_and_tls() {
    let fallback = saying_the_peer();
    let server = relay(Some(fallback.clone()), Arc::default(), None).await;
    let mut io = connect(&server).await;
    let local = io.local_addr().unwrap();
    let read = ask(
        &mut io,
        "GET /who HTTP/1.1\r\nHost: localhost\r\nX-Forwarded-For: 203.0.113.9\r\nForwarded: for=203.0.113.9\r\n\r\n",
    )
    .await
    .unwrap();
    assert_eq!(read.text(), format!("{local} /who"));

    let mut relay = RelayConfig::new((Ipv4Addr::LOCALHOST, 0));
    relay.tls = Some(TlsConfig::new(
        (Ipv4Addr::LOCALHOST, 0),
        CertConfig::Manual {
            server_config: tls_server_config(),
        },
    ));
    relay.fallback = Some(fallback.clone() as Arc<dyn Fallback>);
    let server = Server::spawn(ServerConfig {
        relay: Some(relay),
        quic: None,
        metrics_addr: None,
    })
    .await
    .unwrap();
    let tcp = TcpStream::connect(server.https_addr().unwrap())
        .await
        .unwrap();
    let local = tcp.local_addr().unwrap();
    let connector = tokio_rustls::TlsConnector::from(Arc::new(make_dangerous_client_config()));
    let mut tls = connector
        .connect("localhost".try_into().unwrap(), tcp)
        .await
        .unwrap();
    let read = ask(&mut tls, &get("/who")).await.unwrap();
    assert_eq!(read.text(), format!("{local} /who"));
    assert_eq!(fallback.calls(), 2);

    // The captive portal's plain HTTP listener: its own 404.
    let mut plain = TcpStream::connect(server.http_addr().unwrap())
        .await
        .unwrap();
    let read = ask(&mut plain, &get("/who")).await.unwrap();
    assert_eq!((read.status, read.text().as_str()), (404, "Not Found"));
    assert_eq!(fallback.calls(), 2);
}

/// 5. A fallback request whose body never finishes is cut at the establish
/// timeout, and relay clients are unaffected.
#[tokio::test]
async fn a_body_that_never_finishes_is_cut_at_the_establish_timeout() {
    let fallback = TestFallback::new(|request, _peer| {
        Box::pin(async move {
            let _ = request.into_body().collect().await;
            Response::builder().body(body("never")).unwrap()
        })
    });
    let server = relay(
        Some(fallback.clone()),
        Arc::default(),
        Some(Duration::from_millis(500)),
    )
    .await;
    let (a, b) = (key(1), key(2));
    let mut client_a = client(&server, &a).await;
    let mut client_b = client(&server, &b).await;

    let mut io = connect(&server).await;
    io.write_all(
        b"POST /slow HTTP/1.1\r\nHost: localhost\r\nContent-Length: 100\r\n\r\n0123456789",
    )
    .await
    .unwrap();
    let mut byte = [0u8; 1];
    let read = tokio::time::timeout(Duration::from_secs(5), io.read(&mut byte))
        .await
        .expect("the server should close the connection");
    assert!(matches!(read, Ok(0) | Err(_)), "{read:?}");
    assert_eq!(fallback.calls(), 1);

    // Past the timeout, the relay clients go on.
    exchange_datagrams(&mut client_a, &mut client_b, b.public(), a.public()).await;
    exchange_datagrams(&mut client_b, &mut client_a, a.public(), b.public()).await;
}

/// A body that panics when it's read.
struct PanickingBody;

impl hyper::body::Body for PanickingBody {
    type Data = Bytes;
    type Error = std::convert::Infallible;

    fn poll_frame(
        self: Pin<&mut Self>,
        _cx: &mut std::task::Context<'_>,
    ) -> std::task::Poll<Option<Result<hyper::body::Frame<Bytes>, Self::Error>>> {
        panic!("the body panicked");
    }
}

/// 6. A fallback that panics (as it's called, in its future or in its
/// body) or answers 500, or tries to take the connection over, takes
/// nothing else down: relay clients go on, new ones connect, and the
/// relay's connection counts add up.
#[tokio::test]
async fn a_failing_fallback_takes_nothing_else_down() {
    let fallback = TestFallback::new(|request, _peer| {
        if request.method() == http::Method::CONNECT {
            return Box::pin(async {
                Response::builder()
                    .status(StatusCode::OK)
                    .body(body(""))
                    .unwrap()
            });
        }
        match request.uri().path() {
            "/panic" => panic!("the fallback panicked"),
            "/panic-later" => Box::pin(async { panic!("its future panicked") }),
            "/fail" => Box::pin(async {
                Response::builder()
                    .status(StatusCode::INTERNAL_SERVER_ERROR)
                    .body(body("mine"))
                    .unwrap()
            }),
            "/switch" => Box::pin(async {
                Response::builder()
                    .status(StatusCode::SWITCHING_PROTOCOLS)
                    .header("Upgrade", "raw")
                    .header("Connection", "upgrade")
                    .body(body(""))
                    .unwrap()
            }),
            "/continue" => Box::pin(async {
                Response::builder()
                    .status(StatusCode::CONTINUE)
                    .body(body(""))
                    .unwrap()
            }),
            _ => Box::pin(async {
                Response::builder()
                    .body(Box::new(PanickingBody) as BytesBody)
                    .unwrap()
            }),
        }
    });
    let access = Arc::new(Counting::default());
    let server = relay(Some(fallback.clone()), access.clone(), None).await;
    let metrics = server.metrics().server.clone();
    let (a, b) = (key(1), key(2));
    let mut client_a = client(&server, &a).await;
    let mut client_b = client(&server, &b).await;

    let mut io = connect(&server).await;
    for path in ["/panic", "/panic-later", "/switch", "/continue"] {
        let read = ask(&mut io, &get(path)).await.unwrap();
        assert_eq!(
            (read.status, read.text().as_str()),
            (500, "Internal Server Error"),
            "{path}"
        );
        assert_eq!(read.header("strict-transport-security").len(), 1, "{path}");
        assert!(read.header("upgrade").is_empty(), "{path}");
    }
    let read = ask(&mut io, &get("/fail")).await.unwrap();
    assert_eq!((read.status, read.text().as_str()), (500, "mine"));
    let read = ask(
        &mut io,
        "CONNECT example.com:443 HTTP/1.1\r\nHost: example.com:443\r\n\r\n",
    )
    .await
    .unwrap();
    assert_eq!(
        read.status, 500,
        "a 2xx to CONNECT would take the connection over"
    );
    // The same connection still serves.
    let read = ask(&mut io, &get("/healthz")).await.unwrap();
    assert_eq!(read.status, 200);
    drop(io);

    // A body that panics drops its connection only: its head may have
    // gone, but never the end of its chunked body.
    let mut io = connect(&server).await;
    let read = ask(&mut io, &get("/panic-body")).await.unwrap();
    assert_eq!(
        (read.status, read.header("transfer-encoding")),
        (200, vec!["chunked"])
    );
    let mut rest = Vec::new();
    let ended = tokio::time::timeout(Duration::from_secs(5), io.read_to_end(&mut rest))
        .await
        .expect("the connection should be dropped");
    assert!(!rest.ends_with(b"0\r\n\r\n"), "{ended:?} {rest:?}");
    drop(io);
    assert_eq!(fallback.calls(), 7);

    exchange_datagrams(&mut client_a, &mut client_b, b.public(), a.public()).await;
    let c = key(3);
    let mut client_c = client(&server, &c).await;
    exchange_datagrams(&mut client_c, &mut client_a, a.public(), c.public()).await;
    assert_eq!(access.connects(), 3);
    assert_eq!(metrics.accepts.get() - metrics.disconnects.get(), 3);

    // Every connection that ended was counted as ended: the three relay
    // connections were handed off, and the two others closed.
    let deadline = tokio::time::Instant::now() + Duration::from_secs(5);
    while metrics.http_connections_closed.get() < metrics.http_connections.get() {
        assert!(
            tokio::time::Instant::now() < deadline,
            "a connection was never counted closed"
        );
        tokio::time::sleep(Duration::from_millis(20)).await;
    }
    assert_eq!(metrics.http_connections.get(), 5);
}
