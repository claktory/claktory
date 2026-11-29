use std::net::SocketAddr;
use std::time::Duration;

use iroh::endpoint::{Connection, presets};
use iroh::{Endpoint, EndpointAddr, RelayMode, RelayUrl, TransportAddr};
use iroh_relay::server::{RelayConfig, Server, ServerConfig};
use tokio::time::timeout;

const ALPN: &[u8] = b"claktory-qa/relay-outage/1";
const DEADLINE: Duration = Duration::from_secs(30);

async fn endpoint(relay: &RelayUrl, can_dial_ip: bool) -> Endpoint {
    let mut builder = Endpoint::builder(presets::Minimal)
        .clear_ip_transports()
        .relay_mode(RelayMode::Custom(relay.clone().into()))
        .alpns(vec![ALPN.to_vec()]);
    if can_dial_ip {
        builder = builder.bind_addr("127.0.0.1:0").unwrap();
    }
    builder.bind().await.unwrap()
}

async fn dial(client: &Endpoint, server: &Endpoint, addr: EndpointAddr) -> (Connection, Connection) {
    let (outgoing, incoming) = tokio::join!(client.connect(addr, ALPN), async { server.accept().await.unwrap().await.unwrap() });
    (outgoing.unwrap(), incoming)
}

async fn exchange(client: &Connection, server: &Connection, marker: &[u8]) {
    let _ = tokio::join!(
        async {
            let (mut send, mut recv) = client.open_bi().await.unwrap();
            send.write_all(marker).await.unwrap();
            send.finish().unwrap();
            assert_eq!(recv.read_to_end(128).await.unwrap(), marker);
        },
        async {
            let (mut send, mut recv) = server.accept_bi().await.unwrap();
            let read = recv.read_to_end(128).await.unwrap();
            assert_eq!(read, marker);
            send.write_all(&read).await.unwrap();
            send.finish().unwrap();
        }
    );
}

fn direct_bytes(connection: &Connection, addr: SocketAddr) -> u64 {
    connection
        .paths()
        .iter()
        .filter(|path| path.is_selected() && *path.remote_addr() == TransportAddr::Ip(addr))
        .map(|path| path.stats().sent_bytes)
        .sum()
}

#[tokio::test]
async fn lab_relay_outage_keeps_direct_and_refuses_fresh_relay_only() {
    timeout(DEADLINE, async {
        let listen: SocketAddr = "127.0.0.1:0".parse().unwrap();
        let mut config = ServerConfig::default();
        config.relay = Some(RelayConfig::new(listen));
        let relay = Server::spawn(config).await.unwrap();
        let relay_url: RelayUrl = format!("http://{}", relay.http_addr().unwrap()).parse().unwrap();
        let server = endpoint(&relay_url, true).await;
        let server_ip = server.bound_sockets()[0];
        let using_ip = endpoint(&relay_url, true).await;
        let using_relay = endpoint(&relay_url, false).await;
        tokio::join!(server.online(), using_relay.online());

        let direct_hint = EndpointAddr::new(server.id()).with_ip_addr(server_ip);
        let relay_hint = EndpointAddr::new(server.id()).with_relay_url(relay_url.clone());
        let (direct, direct_peer) = dial(&using_ip, &server, direct_hint.clone()).await;
        exchange(&direct, &direct_peer, b"before stop: direct").await;
        let before = direct_bytes(&direct, server_ip);
        assert!(before > 0, "the direct path never became selected before stopping the relay");
        let (relayed, relayed_peer) = dial(&using_relay, &server, relay_hint.clone()).await;
        exchange(&relayed, &relayed_peer, b"before stop: relay").await;
        assert!(relayed.paths().iter().any(|path| path.is_selected() && *path.remote_addr() == TransportAddr::Relay(relay_url.clone())));

        relay.shutdown().await.unwrap();
        exchange(&direct, &direct_peer, b"after stop: same direct connection").await;
        assert!(direct_bytes(&direct, server_ip) > before);

        let fresh_ip = endpoint(&relay_url, true).await;
        let (new_direct, new_direct_peer) = dial(&fresh_ip, &server, direct_hint).await;
        exchange(&new_direct, &new_direct_peer, b"after stop: fresh direct dial").await;
        assert!(direct_bytes(&new_direct, server_ip) > 0);

        let fresh_relay = endpoint(&relay_url, false).await;
        let attempt = timeout(Duration::from_secs(3), fresh_relay.connect(relay_hint, ALPN)).await;
        assert!(!matches!(attempt, Ok(Ok(_))), "a fresh relay-only dial succeeded without the only relay");
        for endpoint in [fresh_relay, fresh_ip, using_relay, using_ip, server] {
            endpoint.close().await;
        }
    })
    .await
    .expect("relay-outage fixture did not finish within its deadline");
}
