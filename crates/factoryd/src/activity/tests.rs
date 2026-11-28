use super::*;

fn db() -> Connection {
    let db = Connection::open_in_memory().unwrap();
    db.execute_batch(SCHEMA).unwrap();
    db
}

fn actor(session_id: i64) -> Actor {
    Actor { device_id: "ipad".to_owned(), device_name: "Matt's iPad".to_owned(), session_id }
}

fn rows(db: &Connection) -> Vec<(i64, i64, i64, String, bool)> {
    let mut statement = db.prepare("SELECT id, count, until_ms, text, folded FROM device_activity ORDER BY id").unwrap();
    statement
        .query_map([], |row| Ok((row.get(0)?, row.get(1)?, row.get(2)?, row.get(3)?, row.get(4)?)))
        .unwrap()
        .map(Result::unwrap)
        .collect()
}

const NOW: i64 = 1_800_000_000_000;

/// A row is only ever counted on: every column but count and until_ms is
/// frozen, and those two only rise.
#[test]
fn a_row_is_only_ever_counted_on() {
    let db = db();
    let entry = Entry::new("message:bruno", "Sent a message to Bruno").many("Sent {n} messages to Bruno");
    write(&db, &actor(1), &entry, v1::ActivityOutcome::Done, NOW).unwrap();
    assert!(db.execute("UPDATE device_activity SET count = count + 1, until_ms = until_ms + 5", []).is_ok());
    for change in [
        "count = count - 1",
        "until_ms = until_ms - 1",
        "count = NULL",
        "until_ms = NULL",
        "at_ms = at_ms - 1",
        "device_id = 'other'",
        "device_name = 'Lisa'",
        "session_id = 2",
        "key = 'k'",
        "text = 'Did nothing'",
        "text_many = 'x'",
        "bold = '[\"Bruno\"]'",
        "about = 'x'",
        "outcome = 2",
        "place_kind = 3",
        "place_id = 'x'",
        "place_seq = 9",
        "asked = 1",
        "via = '[\"x\"]'",
        "folded = 1",
        "id = 99",
    ] {
        let changed = db.execute(&format!("UPDATE device_activity SET {change}"), []);
        assert!(changed.is_err(), "{change} went through");
    }
    assert_eq!(rows(&db), [(1, 2, NOW + 5, "Sent a message to Bruno".to_owned(), false)]);
}

/// Rows, sessions and what was opened are removed only once 90 days old,
/// by age alone.
#[test]
fn nothing_younger_than_90_days_is_removed() {
    let db = db();
    let now = now_ms();
    write(&db, &actor(1), &Entry::new("a", "Did a"), v1::ActivityOutcome::Done, now - KEPT_MS + 60_000).unwrap();
    write(&db, &actor(1), &Entry::new("b", "Did b"), v1::ActivityOutcome::Done, now - KEPT_MS - 60_000).unwrap();
    assert!(db.execute("DELETE FROM device_activity WHERE key = 'a'", []).is_err(), "a row 89 days old");
    assert!(db.execute("DELETE FROM device_activity", []).is_err(), "all at once");
    db.execute("INSERT INTO device_sessions (device_id, from_ms, until_ms, path) VALUES ('ipad', ?1, 0, 1)", [now - KEPT_MS - 1000])
        .unwrap();
    db.execute("INSERT INTO device_sessions (device_id, from_ms, until_ms, path) VALUES ('ipad', ?1, ?2, 1)", [now - 2000, now - 1000])
        .unwrap();
    assert!(db.execute("DELETE FROM device_sessions WHERE until_ms = 0", []).is_err(), "a session still open");
    assert!(db.execute("DELETE FROM device_sessions WHERE until_ms != 0", []).is_err(), "a session ended now");
    db.execute("INSERT INTO device_session_opened (session_id, kind, place_id, name, at_ms) VALUES (2, 1, 'bruno', 'Bruno', ?1)", [now])
        .unwrap();
    assert!(db.execute("DELETE FROM device_session_opened", []).is_err());
    assert!(db.execute("UPDATE device_session_opened SET name = 'June'", []).is_err());
    prune(&db, now).unwrap();
    let left: Vec<String> = rows(&db).into_iter().map(|row| row.3).collect();
    assert_eq!(left, ["Did a"]);
    let sessions: i64 = db.query_row("SELECT count(*) FROM device_sessions", [], |row| row.get(0)).unwrap();
    assert_eq!(sessions, 2);
}

/// A session is ended once, never moved or reopened.
#[test]
fn a_session_is_only_ended_once() {
    let db = db();
    db.execute("INSERT INTO device_sessions (device_id, from_ms, until_ms, path) VALUES ('ipad', 100, 0, 1)", []).unwrap();
    assert!(db.execute("UPDATE device_sessions SET until_ms = 50", []).is_err(), "before it began");
    assert!(db.execute("UPDATE device_sessions SET path = 2", []).is_err());
    assert!(db.execute("UPDATE device_sessions SET from_ms = 10", []).is_err());
    db.execute("UPDATE device_sessions SET until_ms = 200", []).unwrap();
    assert!(db.execute("UPDATE device_sessions SET until_ms = 300", []).is_err(), "ended again");
    assert!(db.execute("UPDATE device_sessions SET until_ms = 0", []).is_err(), "opened again");
}

/// The same action within 10 minutes counts into its row; later, or
/// another outcome or thing it's about, is a row of its own.
#[test]
fn repeats_count_into_one_row() {
    let db = db();
    let entry = Entry::new("message:bruno", "Sent a message to Bruno").many("Sent {n} messages to Bruno");
    let done = v1::ActivityOutcome::Done;
    write(&db, &actor(1), &entry, done, NOW).unwrap();
    write(&db, &actor(1), &entry, done, NOW + 60_000).unwrap();
    write(&db, &actor(1), &entry, done, NOW + 60_000 + REPEAT_MS - 1).unwrap();
    write(&db, &actor(1), &entry, v1::ActivityOutcome::NotAllowed, NOW + 60_000 + REPEAT_MS).unwrap();
    write(&db, &actor(1), &entry.clone().about("Ship it?"), done, NOW + 60_000 + REPEAT_MS).unwrap();
    write(&db, &actor(2), &entry, done, NOW + 60_000 + REPEAT_MS).unwrap();
    write(&db, &actor(1), &entry, done, NOW + 60_000 + 3 * REPEAT_MS).unwrap();
    let counts: Vec<i64> = rows(&db).into_iter().map(|row| row.1).collect();
    assert_eq!(counts, [3, 1, 1, 1, 1]);
}

/// Past its bound in a session, what a device does next is folded into one
/// running row, and the first rows stay as written; another session, or
/// another device, isn't touched.
#[test]
fn a_flood_folds_and_pushes_out_nothing() {
    let db = db();
    let done = v1::ActivityOutcome::Done;
    for n in 0..BOUND + 500 {
        write(&db, &actor(1), &Entry::new(format!("k{n}"), format!("Did {n}")), done, NOW + n).unwrap();
    }
    write(&db, &actor(2), &Entry::new("other", "Did other"), done, NOW + 9_999).unwrap();
    let all = rows(&db);
    assert_eq!(all.len() as i64, BOUND + 2);
    assert_eq!(all[0].3, "Did 0");
    assert_eq!(all[BOUND as usize - 1].3, format!("Did {}", BOUND - 1));
    let folded = &all[BOUND as usize];
    assert!(folded.4 && folded.1 == 500 && folded.2 == NOW + BOUND + 499, "{folded:?}");
    assert_eq!(all[BOUND as usize + 1].3, "Did other");
}

/// Outside a session, the bound is per device per hour.
#[test]
fn outside_a_session_the_bound_is_per_hour() {
    let db = db();
    let done = v1::ActivityOutcome::Done;
    let hour = NOW - NOW % HOUR_MS;
    for n in 0..BOUND + 3 {
        write(&db, &actor(0), &Entry::new(format!("k{n}"), format!("Did {n}")), done, hour + n).unwrap();
    }
    write(&db, &actor(0), &Entry::new("next", "Did next"), done, hour + HOUR_MS).unwrap();
    let all = rows(&db);
    assert_eq!(all.len() as i64, BOUND + 2);
    assert!(all[BOUND as usize].4 && all[BOUND as usize].1 == 3);
    assert_eq!(all[BOUND as usize + 1].3, "Did next");
}

/// Sessions a stopped Claktory left open end at their last row.
#[test]
fn sessions_left_open_end_at_their_last_row() {
    let db = db();
    db.execute("INSERT INTO device_sessions (device_id, from_ms, until_ms, path) VALUES ('ipad', ?1, 0, 1)", [NOW]).unwrap();
    db.execute("INSERT INTO device_sessions (device_id, from_ms, until_ms, path) VALUES ('ipad', ?1, 0, 1)", [NOW + 10]).unwrap();
    write(&db, &actor(1), &Entry::new("a", "Did a"), v1::ActivityOutcome::Done, NOW + 500).unwrap();
    assert_eq!(end_left_open(&db).unwrap(), 2);
    let ends: Vec<i64> = db
        .prepare("SELECT until_ms FROM device_sessions ORDER BY id")
        .unwrap()
        .query_map([], |row| row.get(0))
        .unwrap()
        .map(Result::unwrap)
        .collect();
    assert_eq!(ends, [NOW + 500, NOW + 10]);
}

/// A refusal, by its code, is "not allowed"; any other error is a failure.
#[test]
fn refusals_read_as_not_allowed() {
    let error = |code: v1::ErrorCode| v1::server_message::Body::Error(v1::Error { code: code as i32, ..v1::Error::default() });
    assert_eq!(outcome(&v1::server_message::Body::Ack(v1::Ack {}), false), v1::ActivityOutcome::Done);
    assert_eq!(outcome(&error(v1::ErrorCode::PersonOnly), false), v1::ActivityOutcome::NotAllowed);
    assert_eq!(outcome(&error(v1::ErrorCode::WrongProof), false), v1::ActivityOutcome::NotAllowed);
    assert_eq!(outcome(&error(v1::ErrorCode::NotFound), false), v1::ActivityOutcome::Failed);
    assert_eq!(outcome(&error(v1::ErrorCode::InvalidRequest), true), v1::ActivityOutcome::NotAllowed);
}
