//! Each computer's resources over time, for charts (Charts reads them as
//! Activity): this computer's every minute as it samples itself, and each
//! connected computer agents are placed on as it answers, kept a week; then
//! 15-minute averages, kept 90 days. Numbers only, and each computer named
//! by home's own record: what a worker says of itself is held to what it can
//! be before it gets here (`computers::resources::Sampled::sane`). A
//! computer that's offline gets no rows, never zeros, so a chart shows a gap
//! rather than a drop.

use std::sync::atomic::{AtomicI64, Ordering};

use rusqlite::{Connection, params};

pub(crate) const SCHEMA: &str = "
-- Each computer's resources over time, for charts. time: Unix
-- seconds, UTC. computer_id: 'home' for this computer, else the id of a
-- computer agents are placed on; computer: its name as Claktory knows it.
-- Percentages run 0 to 100, sizes are bytes; claktory_memory is null where
-- a computer doesn't say. resource_samples has a row a minute, kept 7
-- days; resource_samples_15m the 15-minute averages, kept 90 days.
CREATE TABLE resource_samples (
    time INTEGER NOT NULL,
    computer_id TEXT NOT NULL,
    computer TEXT NOT NULL,
    cpu_percent REAL NOT NULL,
    memory_percent REAL NOT NULL,
    memory_used INTEGER NOT NULL,
    memory_total INTEGER NOT NULL,
    swap_used INTEGER NOT NULL,
    swap_total INTEGER NOT NULL,
    claktory_memory INTEGER,
    PRIMARY KEY (computer_id, time)
);
CREATE INDEX resource_samples_by_time ON resource_samples (time);
CREATE TABLE resource_samples_15m (
    time INTEGER NOT NULL,
    computer_id TEXT NOT NULL,
    computer TEXT NOT NULL,
    cpu_percent REAL NOT NULL,
    memory_percent REAL NOT NULL,
    memory_used INTEGER NOT NULL,
    memory_total INTEGER NOT NULL,
    swap_used INTEGER NOT NULL,
    swap_total INTEGER NOT NULL,
    claktory_memory INTEGER,
    PRIMARY KEY (computer_id, time)
);
CREATE INDEX resource_samples_15m_by_time ON resource_samples_15m (time);
-- Each volume's free space, the same way: volume is its mount point (or
-- 'disk 1'… where a computer's own name for it can't be shown), label the
-- computer's name and the volume together, ready to name a chart's line.
CREATE TABLE resource_disks (
    time INTEGER NOT NULL,
    computer_id TEXT NOT NULL,
    computer TEXT NOT NULL,
    volume TEXT NOT NULL,
    label TEXT NOT NULL,
    total INTEGER NOT NULL,
    free INTEGER NOT NULL,
    free_percent REAL NOT NULL,
    PRIMARY KEY (computer_id, volume, time)
);
CREATE INDEX resource_disks_by_time ON resource_disks (time);
CREATE TABLE resource_disks_15m (
    time INTEGER NOT NULL,
    computer_id TEXT NOT NULL,
    computer TEXT NOT NULL,
    volume TEXT NOT NULL,
    label TEXT NOT NULL,
    total INTEGER NOT NULL,
    free INTEGER NOT NULL,
    free_percent REAL NOT NULL,
    PRIMARY KEY (computer_id, volume, time)
);
CREATE INDEX resource_disks_15m_by_time ON resource_disks_15m (time);
";

/// This computer's id in the tables.
pub(crate) const HOME: &str = "home";
/// The averages' span, in seconds.
const BUCKET: i64 = 15 * 60;
/// How long each table keeps its rows, in seconds.
const MINUTES_KEPT: i64 = 7 * 24 * 3600;
const AVERAGES_KEPT: i64 = 90 * 24 * 3600;

/// One computer at one time.
#[derive(Clone, Debug, PartialEq)]
pub(crate) struct Row {
    pub computer_id: String,
    pub computer: String,
    pub cpu_percent: f64,
    pub memory_used: u64,
    pub memory_total: u64,
    pub swap_used: u64,
    pub swap_total: u64,
    pub claktory_memory: Option<u64>,
    /// Mount point, total and free bytes.
    pub volumes: Vec<(String, u64, u64)>,
}

/// The last 15 minutes rolled up into averages (its start, in seconds), so
/// the next sample in the same span doesn't do it again.
#[derive(Default)]
pub(crate) struct Rolled(AtomicI64);

fn percent(part: u64, whole: u64) -> f64 {
    #[allow(clippy::cast_precision_loss)] // a percentage
    if whole == 0 { 0.0 } else { part as f64 / whole as f64 * 100.0 }
}

fn bytes(value: u64) -> i64 {
    i64::try_from(value).unwrap_or(i64::MAX)
}

/// Keeps `rows`, sampled at `time` (Unix seconds); once per 15 minutes,
/// averages the spans that ended and drops what's past its keeping.
pub(crate) fn keep(db: &mut Connection, rolled: &Rolled, time: i64, rows: &[Row]) -> rusqlite::Result<()> {
    let transaction = db.transaction()?;
    for row in rows {
        transaction.execute(
            "INSERT OR REPLACE INTO resource_samples
             (time, computer_id, computer, cpu_percent, memory_percent, memory_used, memory_total, swap_used, swap_total, claktory_memory)
             VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8, ?9, ?10)",
            params![
                time,
                row.computer_id,
                row.computer,
                row.cpu_percent,
                percent(row.memory_used, row.memory_total),
                bytes(row.memory_used),
                bytes(row.memory_total),
                bytes(row.swap_used),
                bytes(row.swap_total),
                row.claktory_memory.map(bytes),
            ],
        )?;
        for (volume, total, free) in &row.volumes {
            transaction.execute(
                "INSERT OR REPLACE INTO resource_disks (time, computer_id, computer, volume, label, total, free, free_percent)
                 VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8)",
                params![time, row.computer_id, row.computer, volume, format!("{} {volume}", row.computer), bytes(*total), bytes(*free), percent(*free, *total)],
            )?;
        }
    }
    let span = time - time.rem_euclid(BUCKET);
    if rolled.0.load(Ordering::Relaxed) != span {
        roll_up(&transaction, span)?;
    }
    transaction.commit()?;
    rolled.0.store(span, Ordering::Relaxed);
    Ok(())
}

/// Averages every whole 15 minutes not averaged yet, up to `span` (the one
/// under way), and drops rows past their keeping.
fn roll_up(db: &Connection, span: i64) -> rusqlite::Result<()> {
    db.execute(
        "INSERT OR IGNORE INTO resource_samples_15m
         (time, computer_id, computer, cpu_percent, memory_percent, memory_used, memory_total, swap_used, swap_total, claktory_memory)
         SELECT time - time % ?1 AS span, computer_id, max(computer), avg(cpu_percent), avg(memory_percent),
                CAST(avg(memory_used) AS INTEGER), max(memory_total), CAST(avg(swap_used) AS INTEGER), max(swap_total),
                CAST(avg(claktory_memory) AS INTEGER)
         FROM resource_samples
         WHERE time >= (SELECT coalesce(max(time) + ?1, 0) FROM resource_samples_15m) AND time < ?2
         GROUP BY span, computer_id",
        params![BUCKET, span],
    )?;
    db.execute(
        "INSERT OR IGNORE INTO resource_disks_15m (time, computer_id, computer, volume, label, total, free, free_percent)
         SELECT time - time % ?1 AS span, computer_id, max(computer), volume, max(label), max(total),
                CAST(avg(free) AS INTEGER), avg(free_percent)
         FROM resource_disks
         WHERE time >= (SELECT coalesce(max(time) + ?1, 0) FROM resource_disks_15m) AND time < ?2
         GROUP BY span, computer_id, volume",
        params![BUCKET, span],
    )?;
    db.execute("DELETE FROM resource_samples WHERE time < ?1", [span - MINUTES_KEPT])?;
    db.execute("DELETE FROM resource_disks WHERE time < ?1", [span - MINUTES_KEPT])?;
    db.execute("DELETE FROM resource_samples_15m WHERE time < ?1", [span - AVERAGES_KEPT])?;
    db.execute("DELETE FROM resource_disks_15m WHERE time < ?1", [span - AVERAGES_KEPT])?;
    Ok(())
}

/// One computer's numbers at one time, as kept.
pub(crate) struct Point {
    /// Unix seconds.
    pub time: i64,
    pub cpu_percent: f64,
    pub memory_used: u64,
    pub swap_used: u64,
    pub claktory_memory: Option<u64>,
}

/// A computer's samples since `since` (Unix seconds), oldest first.
pub(crate) fn since(db: &Connection, computer_id: &str, since: i64) -> rusqlite::Result<Vec<Point>> {
    let mut statement = db.prepare(
        "SELECT time, cpu_percent, memory_used, swap_used, claktory_memory FROM resource_samples
         WHERE computer_id = ?1 AND time >= ?2 ORDER BY time",
    )?;
    let unsigned = |value: i64| u64::try_from(value).unwrap_or(0);
    statement
        .query_map(params![computer_id, since], |row| {
            Ok(Point {
                time: row.get(0)?,
                cpu_percent: row.get(1)?,
                memory_used: unsigned(row.get(2)?),
                swap_used: unsigned(row.get(3)?),
                claktory_memory: row.get::<_, Option<i64>>(4)?.map(unsigned),
            })
        })?
        .collect()
}

#[cfg(test)]
mod tests {
    use super::*;

    fn db() -> Connection {
        let db = Connection::open_in_memory().unwrap();
        db.execute_batch(SCHEMA).unwrap();
        db
    }

    fn row(id: &str, cpu: f64, used: u64, free: u64) -> Row {
        Row {
            computer_id: id.into(),
            computer: format!("{id} box"),
            cpu_percent: cpu,
            memory_used: used,
            memory_total: 1000,
            swap_used: 0,
            swap_total: 0,
            claktory_memory: (id == HOME).then_some(100),
            volumes: vec![("/".into(), 2000, free)],
        }
    }

    fn averages(db: &Connection) -> Vec<(i64, String, f64, i64, Option<i64>)> {
        crate::store::query(
            db,
            "SELECT time, computer_id, cpu_percent, memory_used, claktory_memory FROM resource_samples_15m ORDER BY time, computer_id",
            [],
            |row| Ok((row.get(0)?, row.get(1)?, row.get(2)?, row.get(3)?, row.get(4)?)),
        )
        .unwrap()
    }

    /// A span is averaged once it's over, each computer apart, and only
    /// once; a computer that didn't answer has no row for it, not a zero.
    #[test]
    fn whole_quarter_hours_become_averages_each_computer_apart() {
        let mut db = db();
        let rolled = Rolled::default();
        let start = 1_800_000_000 - 1_800_000_000 % BUCKET;
        keep(&mut db, &rolled, start, &[row(HOME, 10.0, 200, 500), row("prime", 50.0, 600, 100)]).unwrap();
        keep(&mut db, &rolled, start + 60, &[row(HOME, 30.0, 400, 300)]).unwrap();
        assert!(averages(&db).is_empty(), "the span is still under way");

        keep(&mut db, &rolled, start + BUCKET, &[row(HOME, 0.0, 0, 0)]).unwrap();
        assert_eq!(
            averages(&db),
            [(start, HOME.to_owned(), 20.0, 300, Some(100)), (start, "prime".to_owned(), 50.0, 600, None)]
        );
        let disks: Vec<(String, i64, f64)> =
            crate::store::query(&db, "SELECT label, free, free_percent FROM resource_disks_15m ORDER BY label", [], |row| {
                Ok((row.get(0)?, row.get(1)?, row.get(2)?))
            })
            .unwrap();
        assert_eq!(disks, [("home box /".to_owned(), 400, 20.0), ("prime box /".to_owned(), 100, 5.0)]);

        // A restart rolls up again at its first sample: nothing twice.
        keep(&mut db, &Rolled::default(), start + BUCKET + 60, &[]).unwrap();
        assert_eq!(averages(&db).len(), 2);
    }

    /// Minutes are kept a week and averages 90 days.
    #[test]
    fn rows_go_once_past_their_keeping() {
        let mut db = db();
        let rolled = Rolled::default();
        let now = 1_800_000_000 - 1_800_000_000 % BUCKET;
        let old = now - MINUTES_KEPT - BUCKET;
        keep(&mut db, &rolled, old, &[row(HOME, 1.0, 1, 1)]).unwrap();
        db.execute("INSERT INTO resource_samples_15m SELECT * FROM resource_samples", []).unwrap();
        db.execute("UPDATE resource_samples_15m SET time = ?1", [now - AVERAGES_KEPT - BUCKET]).unwrap();
        keep(&mut db, &rolled, now, &[row(HOME, 2.0, 2, 2)]).unwrap();
        let minutes: Vec<i64> = crate::store::query(&db, "SELECT time FROM resource_samples", [], |row| row.get(0)).unwrap();
        assert_eq!(minutes, [now]);
        assert_eq!(averages(&db).iter().map(|row| row.0).collect::<Vec<_>>(), [old - old % BUCKET]);
    }
}
