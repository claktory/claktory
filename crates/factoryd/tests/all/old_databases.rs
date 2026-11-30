//! A Claktory upgraded from an earlier release gets every table this one
//! reads, even one added after that release had run the migration that
//! holds it now: such a table comes in a migration of its own.

use crate::common::{Client, start, temp_dir};
use factory_protocol::v1::{self, client_message, server_message::Body};

async fn history(addr: std::net::SocketAddr) -> Body {
    let (mut client, _, _) = Client::connect(addr).await;
    client.request(client_message::Body::ListNeedsYouHistory(v1::ListNeedsYouHistory::default())).await.body
}

#[tokio::test]
async fn needs_you_history_lists_on_a_database_from_before_browser_stops() {
    let dir = temp_dir();
    let db_path = crate::common::home(&dir).db_path();
    factoryd::old_database_for_tests(&db_path, "browser_stops");
    let count = |what: &str| -> i64 {
        let db = rusqlite::Connection::open(&db_path).expect("factory.db");
        db.query_row("SELECT COUNT(*) FROM sqlite_master WHERE name = ?1", [what], |row| row.get(0)).expect("read")
    };
    assert_eq!(count("browser_stops"), 0, "as v0.1.31 and v0.1.32 left it");

    let (addr, _factory) = start(&dir).await;
    let listed = history(addr).await;
    assert!(matches!(listed, Body::NeedsYouHistory(_)), "{listed:?}");
    assert_eq!((count("browser_stops"), count("browser_stops_at")), (1, 1));
}
