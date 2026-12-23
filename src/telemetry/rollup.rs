//! The rollup task: on each period boundary it writes the rows of the periods
//! that ended through the store's writer thread, with each worker's best share by day. A worker that did
//! nothing in a period has no row for it.

use std::{
    collections::BTreeMap,
    sync::Arc,
    time::{Duration, Instant, SystemTime},
};

use rusqlite::{Connection, OptionalExtension, Transaction, params};
use serde::Serialize;

use super::{Reject, Row, Telemetry, handle::Handle, retention::Retention, round};
use crate::{mining::pool::PoolId, pool::blocks, store::Store, stratum::Transport, task};

const DAY: u64 = 86_400;

/// Starts the task, writing rows of `period` seconds and then running `retention`, if any. It runs for the
/// life of the process.
pub fn spawn(telemetry: Arc<Telemetry>, store: Store, period: u64, retention: Option<Retention>) {
    task::spawn("rollups", run(telemetry, store, period, retention));
}

async fn run(telemetry: Arc<Telemetry>, store: Store, period: u64, retention: Option<Retention>) {
    loop {
        let now = SystemTime::now()
            .duration_since(SystemTime::UNIX_EPOCH)
            .unwrap_or_default();
        let boundary = (now.as_secs() / period + 1) * period;
        tokio::time::sleep(Duration::from_secs(boundary).saturating_sub(now)).await;
        // A share stamped just before the boundary but counted after it lands in a row of its own, which the
        // next write adds to this one.
        let rows = telemetry.finished(boundary);
        telemetry.evict(Instant::now());
        if !rows.is_empty() {
            let count = rows.len();
            match store.commit(move |t| write(t, boundary, &rows)).await {
                Ok(()) => tracing::debug!(rows = count, "rollups written"),
                Err(e) => tracing::error!(
                    rows = count,
                    "cannot write rollups; these rows are lost, and their shares missing from the figures: {e}"
                ),
            }
        }
        // The blocks found in the periods now written take their hashrates at the find, and those found before
        // the pool kept them take theirs at the first boundary.
        let span = round::span(period);
        if let Err(e) = store
            .commit(move |t| blocks::fill_rates(t, boundary, period, span))
            .await
        {
            tracing::error!("cannot fill the blocks' hashrates: {e}");
        }
        if let Some(retention) = &retention {
            retention.run(&telemetry, &store, boundary, period).await;
        }
    }
}

/// Adds `rows`, taken out before Unix time `boundary`, to the rollups and each worker's totals, and their best
/// shares to each worker's best of the day.
pub fn write(transaction: &Transaction, boundary: u64, rows: &[Row]) -> rusqlite::Result<()> {
    let mut rollup = transaction.prepare(
        "INSERT INTO rollups (start, handle, pool, transport, accepted, work, \
         stale, duplicate, low_difficulty, bad_version, invalid, best) \
         VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8, ?9, ?10, ?11, ?12) \
         ON CONFLICT (handle, transport, start) DO UPDATE SET \
         accepted = accepted + excluded.accepted, work = work + excluded.work, \
         stale = stale + excluded.stale, duplicate = duplicate + excluded.duplicate, \
         low_difficulty = low_difficulty + excluded.low_difficulty, \
         bad_version = bad_version + excluded.bad_version, invalid = invalid + excluded.invalid, \
         best = max(best, excluded.best)",
    )?;
    let mut best = transaction.prepare(
        "INSERT INTO best_shares (handle, pool, day, best) VALUES (?1, ?2, ?3, ?4) \
         ON CONFLICT (handle, day) DO UPDATE SET best = max(best, excluded.best)",
    )?;
    let mut totals = transaction.prepare(
        "INSERT INTO totals (handle, accepted, rejected, through) VALUES (?1, ?2, ?3, ?4) \
         ON CONFLICT (handle) DO UPDATE SET accepted = accepted + excluded.accepted, \
         rejected = rejected + excluded.rejected, through = excluded.through",
    )?;
    for row in rows {
        let handle = row.handle.to_string();
        rollup.execute(params![
            row.start as i64,
            handle,
            row.pool,
            row.transport.as_str(),
            row.accepted as i64,
            row.work,
            row.rejected(Reject::Stale) as i64,
            row.rejected(Reject::Duplicate) as i64,
            row.rejected(Reject::LowDifficulty) as i64,
            row.rejected(Reject::BadVersion) as i64,
            row.rejected(Reject::Invalid) as i64,
            row.best,
        ])?;
        totals.execute(params![
            handle,
            row.accepted as i64,
            row.refused() as i64,
            boundary as i64
        ])?;
        if row.accepted > 0 {
            best.execute(params![
                handle,
                row.pool,
                (row.start / DAY) as i64,
                row.best
            ])?;
        }
    }
    Ok(())
}

// One device's rows, with ?1 its handle. The rollups' key is (handle, transport, start), so a filter on the
// handle and a span of starts alone makes SQLite read every row the device ever had, whatever the span. A
// transport is only V1 or V2-native, so naming both changes no result and lets it read the span alone.
pub const DEVICE: &str = "handle = ?1 AND transport IN ('V1', 'V2-native')";

// The pool and transport of a device's newest row or block: each transport's newest row, read from the
// key's end, then the latest of those and of its blocks.
const LATEST: &str = "SELECT pool, transport FROM (\
     SELECT * FROM (SELECT pool, transport, start AS at FROM rollups \
     WHERE handle = ?1 AND transport = 'V1' ORDER BY start DESC LIMIT 1) \
     UNION ALL SELECT * FROM (SELECT pool, transport, start FROM rollups \
     WHERE handle = ?1 AND transport = 'V2-native' ORDER BY start DESC LIMIT 1) \
     UNION ALL SELECT pool, transport, found_at FROM blocks WHERE handle = ?1) \
     ORDER BY at DESC LIMIT 1";

// The start of a device's newest period with a share accepted, and of its newest period, each the later of its
// two transports', read back from the key's end.
const LAST: &str = "SELECT max(accepted), max(newest) FROM (SELECT \
     (SELECT start FROM rollups WHERE handle = ?1 AND transport = t.transport AND accepted > 0 \
     ORDER BY start DESC LIMIT 1) AS accepted, \
     (SELECT max(start) FROM rollups WHERE handle = ?1 AND transport = t.transport) AS newest \
     FROM (SELECT 'V1' AS transport UNION ALL SELECT 'V2-native') AS t)";

// A device's work and accepted shares over a span of starts.
const WORK: &str = "SELECT total(work), coalesce(sum(accepted), 0) FROM rollups \
     WHERE handle = ?1 AND transport IN ('V1', 'V2-native') AND start >= ?2 AND start < ?3";

// A device's buckets of ?3 seconds over a span of starts.
const SERIES: &str = "SELECT start - start % ?3, sum(work), sum(accepted), \
     sum(stale + duplicate + low_difficulty + bad_version + invalid), max(best) FROM rollups \
     WHERE handle = ?1 AND transport IN ('V1', 'V2-native') AND start >= ?2 AND start < ?4 GROUP BY 1";

/// Whether `handle` has a rollup row, a block, or a place in a fleet.
pub fn known(connection: &Connection, handle: Handle) -> rusqlite::Result<bool> {
    connection.query_row(
        "SELECT EXISTS (SELECT 1 FROM rollups WHERE handle = ?1) \
         OR EXISTS (SELECT 1 FROM blocks WHERE handle = ?1) \
         OR EXISTS (SELECT 1 FROM fleets WHERE handle = ?1)",
        [handle.to_string()],
        |row| row.get(0),
    )
}

/// What the rollups, blocks, and fleets hold of a worker, for when its live values are gone.
#[derive(Debug, Clone, PartialEq)]
pub struct History {
    pub pool: PoolId,
    /// The transport it last mined over; none for a worker that never had a share.
    pub transport: Option<Transport>,
    /// Its best share of any day, 0 when it has none.
    pub best_share: f64,
    /// Unix seconds at the end of the last period in which it had a share accepted.
    pub last_share: Option<u64>,
    /// Unix seconds at the end of its newest period, or when it joined its fleet if it has none.
    pub last_seen: u64,
    /// Unix seconds when it first connected here; none for a worker recorded before fleets were.
    pub first_seen: Option<u64>,
}

/// A worker's accepted and refused shares in the store, and the boundary of the newest write that added to
/// them; telemetry holds the rest ([`Telemetry::unflushed`]).
#[derive(Debug, Default, Clone, Copy, PartialEq, Eq)]
pub struct Totals {
    pub accepted: u64,
    pub rejected: u64,
    pub through: u64,
}

/// `handle`'s totals in the store; all 0 before its first write.
pub fn totals(connection: &Connection, handle: Handle) -> rusqlite::Result<Totals> {
    Ok(connection
        .query_row(
            "SELECT accepted, rejected, through FROM totals WHERE handle = ?1",
            [handle.to_string()],
            |row| {
                Ok(Totals {
                    accepted: row.get::<_, i64>(0)? as u64,
                    rejected: row.get::<_, i64>(1)? as u64,
                    through: row.get::<_, i64>(2)? as u64,
                })
            },
        )
        .optional()?
        .unwrap_or_default())
}

const BEST_DAY: &str = "SELECT MAX(best) FROM rollups WHERE handle = ?1 \
    AND transport IN ('V1', 'V2-native') AND start >= ?2 AND start < ?3 AND accepted > 0";

/// All runs and both transports, through the last completed period. A period crossing the
/// lower bound is excluded because its maximum may predate the window.
pub fn best_day(
    connection: &Connection,
    handle: Handle,
    until: u64,
) -> rusqlite::Result<Option<f64>> {
    connection.query_row(
        BEST_DAY,
        params![
            handle.to_string(),
            until.saturating_sub(DAY) as i64,
            until as i64
        ],
        |row| row.get(0),
    )
}

/// The worker's history, if it has mined here. `period` is the rollup period in seconds.
pub fn history(
    connection: &Connection,
    handle: Handle,
    period: u64,
) -> rusqlite::Result<Option<History>> {
    let handle = handle.to_string();
    let tags = connection
        .query_row(LATEST, [&handle], |row| {
            Ok((row.get::<_, PoolId>(0)?, row.get::<_, String>(1)?))
        })
        .optional()?;
    let joined: Option<(PoolId, i64)> = connection
        .query_row(
            "SELECT pool, first_seen FROM fleets WHERE handle = ?1",
            [&handle],
            |row| Ok((row.get(0)?, row.get(1)?)),
        )
        .optional()?;
    let (pool, transport) = match (tags, &joined) {
        (Some((pool, transport)), _) => (pool, Transport::parse(&transport)),
        (None, Some((pool, _))) => (pool.clone(), None),
        (None, None) => return Ok(None),
    };
    let best_share: Option<f64> = connection.query_row(
        "SELECT max(best) FROM best_shares WHERE handle = ?1",
        [&handle],
        |row| row.get(0),
    )?;
    let (last_share, newest): (Option<i64>, Option<i64>) =
        connection.query_row(LAST, [&handle], |row| Ok((row.get(0)?, row.get(1)?)))?;
    let end = |start: i64| start as u64 + period;
    Ok(Some(History {
        pool,
        transport,
        best_share: best_share.unwrap_or(0.0),
        last_share: last_share.map(end),
        last_seen: newest
            .map(end)
            .or(joined.as_ref().map(|(_, first_seen)| *first_seen as u64))
            .unwrap_or(0),
        first_seen: joined.map(|(_, first_seen)| first_seen as u64),
    }))
}

/// A hashrate over a window; whether the window reaches back before the worker's current run of mining, so that
/// the figure covers only the time since the run started; the seconds it covers, the window's length once
/// filled; and the accepted shares it rests on, which a figure needs at least [`MIN_SHARES`](super::MIN_SHARES)
/// of to be told.
#[derive(Debug, Clone, Copy, PartialEq, Serialize)]
pub struct Rate {
    pub hash_rate: f64,
    pub estimating: bool,
    pub span_secs: u64,
    pub shares: u64,
}

impl Rate {
    /// No hashrate: a worker with no current run.
    pub const NONE: Rate = Rate {
        hash_rate: 0.0,
        estimating: true,
        span_secs: 0,
        shares: 0,
    };

    /// The rates of several workers summed: estimating while every one of them is, since a window is
    /// part-filled only while it reaches back before the first of them, and over the longest of their spans.
    pub fn sum(rates: impl IntoIterator<Item = Rate>) -> Rate {
        rates.into_iter().fold(Rate::NONE, |sum, rate| Rate {
            hash_rate: sum.hash_rate + rate.hash_rate,
            estimating: sum.estimating && rate.estimating,
            span_secs: sum.span_secs.max(rate.span_secs),
            shares: sum.shares + rate.shares,
        })
    }
}

/// A worker's hashrate over the last 10 minutes, hour, and day. The 10 minutes stand in for telemetry's while
/// its window refills after the engine restarted: telemetry starts afresh then, and the rollups do not.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct Windows {
    pub ten_minutes: Rate,
    pub hour: Rate,
    pub day: Rate,
}

pub const HOUR: u64 = 3600;

/// The worker's hashrate over the 10 minutes, the hour, and the day that end on the last period boundary before
/// Unix time `now`: the work of the window's rows, both transports summed, over the time they cover. A window
/// counts from the start of the worker's current run ([`current_run`]): it is estimating while the run started
/// after the window's start, and then starts at the run's second period, since the run's first row holds only
/// the part of its period after the device started. A device that joined ten minutes ago, or came back after an
/// hour away, reads its rate, not a sixth of it over the hour. A worker with no current run has no hashrate.
pub fn windows(
    connection: &Connection,
    handle: Handle,
    now: u64,
    period: u64,
) -> rusqlite::Result<Windows> {
    let boundary = now - now % period;
    let key = handle.to_string();
    let reach = DAY + super::WINDOW.as_secs() + period;
    let run = current_run(connection, DEVICE, &key, boundary, reach, period)?;
    let rate = |length: u64| -> rusqlite::Result<Rate> {
        let Some(run) = run else {
            return Ok(Rate::NONE);
        };
        let since = boundary.saturating_sub(length);
        let estimating = run > since;
        let from = if estimating { run + period } else { since };
        let (work, shares): (f64, i64) =
            connection.query_row(WORK, params![key, from as i64, boundary as i64], |row| {
                Ok((row.get(0)?, row.get(1)?))
            })?;
        let span_secs = boundary.saturating_sub(from);
        Ok(Rate {
            hash_rate: if span_secs == 0 {
                0.0
            } else {
                work / span_secs as f64
            },
            estimating,
            span_secs,
            shares: shares as u64,
        })
    };
    Ok(Windows {
        ten_minutes: rate(super::WINDOW.as_secs())?,
        hour: rate(HOUR)?,
        day: rate(DAY)?,
    })
}

/// The start of the run of mining current at the period boundary `until`, among the rows `filter` takes with
/// `key` as ?1 that start in the `reach` seconds before it: the first row after the last pause of more than a
/// [`WINDOW`](super::WINDOW) without a share, as a device that reconnects after one starts its live estimate
/// afresh. None when there is no such row, or the run ended more than a WINDOW before `until`. Rows with
/// starts more than a WINDOW and a period apart are a pause of more than a WINDOW whatever their shares'
/// times. The first row in reach may start a run that began earlier; a caller only asks whether the run
/// started after a time at least a WINDOW and a period into the reach, and either way it did not.
pub fn current_run(
    connection: &Connection,
    filter: &str,
    key: &str,
    until: u64,
    reach: u64,
    period: u64,
) -> rusqlite::Result<Option<u64>> {
    let pause = super::WINDOW.as_secs() + period;
    let (start, last): (Option<i64>, Option<i64>) = connection.query_row(
        &run_query(filter),
        params![
            key,
            until.saturating_sub(reach) as i64,
            until as i64,
            pause as i64
        ],
        |row| Ok((row.get(0)?, row.get(1)?)),
    )?;
    Ok(start
        .zip(last)
        .filter(|&(_, last)| until.saturating_sub(last as u64) <= pause)
        .map(|(start, _)| start as u64))
}

/// The query [`current_run`] runs over the rows `filter` takes, with ?1 its key.
fn run_query(filter: &str) -> String {
    format!(
        "SELECT max(start) FILTER (WHERE previous IS NULL OR start - previous > ?4), max(start) FROM \
         (SELECT start, lag(start) OVER (ORDER BY start) AS previous FROM rollups \
         WHERE {filter} AND start >= ?2 AND start < ?3)"
    )
}

/// Rollups as chart series: one entry per bucket that has a row, summed over the workers and both
/// transports, oldest first.
#[derive(Debug, Clone, PartialEq, Serialize)]
pub struct Series {
    /// The range the series covers, in Unix seconds: from its first bucket's start up to `until`, the end of
    /// the last rollup period written, so a chart spans the whole range however few rows it holds.
    pub since: u64,
    pub until: u64,
    /// Seconds a bucket lasts.
    pub period: u64,
    /// Unix seconds at each bucket's start.
    pub start: Vec<u64>,
    /// Hashes a second: the bucket's accepted work over its length, or for a last bucket that ends after
    /// `until`, over the part of it up to `until`, so the bucket still filling reads at its rate.
    pub hash_rate: Vec<f64>,
    pub accepted: Vec<u64>,
    pub rejected: Vec<u64>,
    pub best: Vec<f64>,
}

/// The series of `handles` over the rows starting at Unix time `since` or later and before `until`, in buckets
/// of `bucket` seconds, each a multiple of the rollup period.
pub fn series(
    connection: &Connection,
    handles: &[Handle],
    since: u64,
    until: u64,
    bucket: u64,
) -> rusqlite::Result<Series> {
    let mut statement = connection.prepare(SERIES)?;
    let mut buckets: BTreeMap<u64, (f64, u64, u64, f64)> = BTreeMap::new();
    for handle in handles {
        let mut rows = statement.query(params![
            handle.to_string(),
            since as i64,
            bucket as i64,
            until as i64
        ])?;
        while let Some(row) = rows.next()? {
            let sum = buckets.entry(row.get::<_, i64>(0)? as u64).or_default();
            sum.0 += row.get::<_, f64>(1)?;
            sum.1 += row.get::<_, i64>(2)? as u64;
            sum.2 += row.get::<_, i64>(3)? as u64;
            sum.3 = sum.3.max(row.get(4)?);
        }
    }
    let mut series = Series {
        since,
        until,
        period: bucket,
        start: Vec::new(),
        hash_rate: Vec::new(),
        accepted: Vec::new(),
        rejected: Vec::new(),
        best: Vec::new(),
    };
    for (start, (work, accepted, rejected, best)) in buckets {
        series.start.push(start);
        let covered = bucket.min(until.saturating_sub(start)).max(1);
        series.hash_rate.push(work / covered as f64);
        series.accepted.push(accepted);
        series.rejected.push(rejected);
        series.best.push(best);
    }
    Ok(series)
}

#[cfg(test)]
mod tests {
    use std::time::Instant;

    use super::*;
    use crate::{
        mining::pool::tests::id, store::DATABASE, stratum::Transport, telemetry::handle::Handle,
    };

    fn store(name: &str) -> Store {
        let dir =
            std::env::temp_dir().join(format!("haysher-rollup-{}-{name}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        Store::open(&dir.join(DATABASE)).unwrap()
    }

    #[tokio::test]
    async fn daily_best_covers_completed_periods_across_runs_and_expires_without_a_share() {
        let store = store("daily");
        store.commit(|t| {
            let a = "aaaaaaaaaaaaaaaa".parse().unwrap();
            let until = DAY + 120;
            assert_eq!(best_day(t, a, until)?, None);
            for (start, transport, accepted, best) in [
                (60, "V1", 1, 99.0),
                (120, "V2-native", 1, 42.0),
                (600, "V1", 1, 30.0),
                (660, "V1", 0, 80.0),
                (until, "V1", 1, 50.0),
            ] {
                t.execute("INSERT INTO rollups VALUES (?1, ?2, 'solo', ?3, ?4, 1.0, 0, 0, 0, 0, 0, ?5)",
                    params![start as i64, a.to_string(), transport, accepted, best])?;
            }
            assert_eq!(best_day(t, a, until)?, Some(42.0));
            assert_eq!(best_day(t, a, until + 60)?, Some(50.0));
            t.execute("DELETE FROM rollups WHERE start = ?1", [until as i64])?;
            assert_eq!(best_day(t, a, until + 60)?, Some(30.0));
            assert_eq!(best_day(t, a, until + DAY + 60)?, None);
            Ok(())
        }).await.unwrap();
    }

    /// Rows of one worker's shares, with the best share of each.
    fn rows(bests: &[(u64, f64)]) -> Vec<Row> {
        let telemetry = Telemetry::new(60);
        let handle: Handle = "a".repeat(16).parse().unwrap();
        let now = Instant::now();
        let _link = telemetry.connect_at(handle, id("solo"), Transport::V1, now, SystemTime::now());
        for &(unix, best) in bests {
            let at = SystemTime::UNIX_EPOCH + Duration::from_secs(unix);
            telemetry.accept(handle, Transport::V1, 1.0, best, None, now, at);
        }
        telemetry.finished(u64::MAX)
    }

    /// Each read of one device's rows reads only the rows it needs, not every row the device ever had: on a
    /// device with 2,000 periods, each takes a few hundred steps of SQLite's machine, where reading every row takes
    /// several times 2,000.
    #[tokio::test]
    async fn reads_of_one_device_do_not_read_its_whole_history() {
        let store = store("steps");
        let a = "a".repeat(16);
        let until = 2000 * 60;
        let steps = store
            .commit(move |t| {
                let row =
                    "INSERT INTO rollups VALUES (?1, ?2, 'solo', ?3, 1, 1.0, 0, 0, 0, 0, 0, 1.0)";
                for i in 0..2000 {
                    t.execute(row, params![i * 60, a, "V1"])?;
                }
                t.execute(row, params![60, a, "V2-native"])?;
                let from = until - 600;
                let queries: [(String, Vec<i64>); 6] = [
                    (LATEST.into(), vec![]),
                    (BEST_DAY.into(), vec![from, until]),
                    (LAST.into(), vec![]),
                    (WORK.into(), vec![from, until]),
                    (SERIES.into(), vec![from, 60, until]),
                    (run_query(DEVICE), vec![from, until, 660]),
                ];
                let mut steps = Vec::new();
                for (query, rest) in queries {
                    let mut statement = t.prepare(&query)?;
                    statement.raw_bind_parameter(1, &a)?;
                    for (i, value) in rest.iter().enumerate() {
                        statement.raw_bind_parameter(i + 2, value)?;
                    }
                    let mut rows = statement.raw_query();
                    while rows.next()?.is_some() {}
                    drop(rows);
                    steps.push((
                        query,
                        statement.get_status(rusqlite::StatementStatus::VmStep),
                    ));
                }
                Ok(steps)
            })
            .await
            .unwrap();
        for (query, steps) in steps {
            assert!(steps < 2000, "{query} took {steps} steps");
        }
    }

    /// The newest pool and transport, last share, and last row come from either transport and from blocks.
    #[tokio::test]
    async fn the_history_takes_the_newest_of_both_transports_and_the_blocks() {
        let store = store("history");
        let handle: Handle = "a".repeat(16).parse().unwrap();
        store
            .commit(move |t| {
                let row =
                    "INSERT INTO rollups VALUES (?1, ?2, ?3, ?4, ?5, 1.0, 0, 0, 0, 0, 0, 1.0)";
                let a = handle.to_string();
                t.execute(row, params![600, a, "solo", "V1", 1])?;
                t.execute(row, params![1200, a, "pooled", "V2-native", 1])?;
                // A later V1 period with only a refused share.
                t.execute(row, params![1800, a, "solo", "V1", 0])?;
                Ok(())
            })
            .await
            .unwrap();
        let history = store
            .commit(move |t| history(t, handle, 60))
            .await
            .unwrap()
            .unwrap();
        assert_eq!(history.pool, id("solo"));
        assert_eq!(history.transport, Some(Transport::V1));
        assert_eq!(
            history.last_share,
            Some(1260),
            "the V2 period, the last with a share accepted"
        );
        assert_eq!(history.last_seen, 1860);
    }

    #[tokio::test]
    async fn adds_to_a_row_written_before_and_keeps_the_best_of_each_day() {
        let store = store("write");
        let first = rows(&[(DAY + 60, 9.0), (DAY + 120, 2.0), (2 * DAY, 4.0)]);
        store
            .commit(move |t| write(t, 3 * DAY, &first))
            .await
            .unwrap();
        // The same period again, as when a share counted after its boundary is written late.
        let late = rows(&[(DAY + 60, 1.0)]);
        store
            .commit(move |t| write(t, 3 * DAY + 60, &late))
            .await
            .unwrap();

        let (count, accepted): (u32, u32) = store
            .commit(|t| {
                t.query_row("SELECT COUNT(*), SUM(accepted) FROM rollups", [], |row| {
                    Ok((row.get(0)?, row.get(1)?))
                })
            })
            .await
            .unwrap();
        assert_eq!((count, accepted), (3, 4));
        let bests: Vec<(i64, f64)> = store
            .commit(|t| {
                t.prepare("SELECT day, best FROM best_shares ORDER BY day")?
                    .query_map([], |row| Ok((row.get(0)?, row.get(1)?)))?
                    .collect()
            })
            .await
            .unwrap();
        assert_eq!(
            bests,
            [(1, 9.0), (2, 4.0)],
            "the maximum, not the most recent"
        );

        let handle: Handle = "a".repeat(16).parse().unwrap();
        let other: Handle = "b".repeat(16).parse().unwrap();
        let (ours, none) = store
            .commit(move |t| Ok((totals(t, handle)?, totals(t, other)?)))
            .await
            .unwrap();
        assert_eq!(
            ours,
            Totals {
                accepted: 4,
                rejected: 0,
                through: 3 * DAY + 60
            }
        );
        assert_eq!(none, Totals::default());
        let (history, series) = store
            .commit(move |t| {
                Ok((
                    history(t, handle, 60)?,
                    series(t, &[handle], DAY + 100, 3 * DAY, 60)?,
                ))
            })
            .await
            .unwrap();
        let history = history.unwrap();
        assert_eq!(
            (history.pool, history.transport),
            (id("solo"), Some(Transport::V1))
        );
        assert_eq!(history.best_share, 9.0);
        assert_eq!(history.last_share, Some(2 * DAY + 60));
        assert_eq!(history.last_seen, 2 * DAY + 60);
        assert_eq!(series.start, [DAY + 120, 2 * DAY]);
        assert_eq!(series.accepted, [1, 1]);
        assert_eq!(series.hash_rate, [1.0 / 60.0, 1.0 / 60.0]);
    }

    /// Rows for workers `a` and `b`: (worker, Unix time, work) each, one accepted share apiece.
    async fn written(name: &str, shares: &[(char, u64, f64)]) -> Store {
        let store = store(name);
        let telemetry = Telemetry::new(60);
        let now = Instant::now();
        let mut links = Vec::new();
        for c in ['a', 'b'] {
            let handle: Handle = c.to_string().repeat(16).parse().unwrap();
            links.push(telemetry.connect_at(
                handle,
                id("solo"),
                Transport::V1,
                now,
                SystemTime::now(),
            ));
        }
        for &(c, unix, work) in shares {
            let handle: Handle = c.to_string().repeat(16).parse().unwrap();
            let at = SystemTime::UNIX_EPOCH + Duration::from_secs(unix);
            telemetry.accept(handle, Transport::V1, work, 1.0, None, now, at);
        }
        let rows = telemetry.finished(u64::MAX);
        store
            .commit(move |t| write(t, u64::MAX, &rows))
            .await
            .unwrap();
        store
    }

    #[tokio::test]
    async fn a_new_device_reads_its_rate_and_an_old_one_its_average() {
        let start = 10 * DAY;
        // Worker a joined ten minutes ago and has mined 60 work a minute since; worker b has mined for days,
        // 600 work every 10 minutes.
        let mut shares: Vec<(char, u64, f64)> =
            (0..10).map(|m| ('a', start + 60 * m, 60.0)).collect();
        shares.extend((0..=288).map(|k| ('b', start - 2 * DAY + 600 * k, 600.0)));
        let store = written("present", &shares).await;
        let (a, b): (Handle, Handle) = (
            "a".repeat(16).parse().unwrap(),
            "b".repeat(16).parse().unwrap(),
        );
        let (a, b) = store
            .commit(move |t| {
                Ok((
                    windows(t, a, start + 600, 60)?,
                    windows(t, b, start + 600, 60)?,
                ))
            })
            .await
            .unwrap();
        // Its first row holds only part of its minute, so a's windows start at its second.
        let steady = Rate {
            hash_rate: 1.0,
            estimating: true,
            span_secs: 540,
            shares: 9,
        };
        assert_eq!((a.hour, a.day), (steady, steady));
        assert_eq!(
            b.day,
            Rate {
                hash_rate: 1.0,
                estimating: false,
                span_secs: 86_400,
                shares: 144
            }
        );
    }

    #[tokio::test]
    async fn computes_each_window_from_the_start_of_the_current_run() {
        let first = 10 * DAY;
        // Worker a has mined 600 work every 10 minutes since `first`, for a day and an hour.
        let shares: Vec<(char, u64, f64)> =
            (0..=150).map(|k| ('a', first + 600 * k, 600.0)).collect();
        let store = written("windows", &shares).await;
        let handle: Handle = "a".repeat(16).parse().unwrap();
        let at = |now: u64| {
            let store = store.clone();
            async move {
                store
                    .commit(move |t| windows(t, handle, now, 60))
                    .await
                    .unwrap()
            }
        };

        // Within the first period, nothing is written yet: no run, no hashrate.
        assert_eq!(at(first + 30).await.hour, Rate::NONE);
        // The 10 minutes fill as the run's first 10 minutes end.
        assert_eq!(
            at(first + 300).await.ten_minutes,
            Rate {
                hash_rate: 0.0,
                estimating: true,
                span_secs: 240,
                shares: 0
            }
        );
        assert_eq!(
            at(first + 600).await.ten_minutes,
            Rate {
                hash_rate: 1.0,
                estimating: false,
                span_secs: 600,
                shares: 1
            }
        );
        // While the hour reaches back before the run, it covers the time since the run's second period.
        assert_eq!(
            at(first + 600).await.hour,
            Rate {
                hash_rate: 0.0,
                estimating: true,
                span_secs: 540,
                shares: 0
            }
        );
        assert_eq!(
            at(first + 1200).await.hour,
            Rate {
                hash_rate: 600.0 / 1140.0,
                estimating: true,
                span_secs: 1140,
                shares: 1
            }
        );
        // Once the run started before the hour did, the hour is filled; the day is not yet.
        let w = at(first + HOUR + 60).await;
        assert_eq!(
            w.hour,
            Rate {
                hash_rate: 1.0,
                estimating: false,
                span_secs: 3600,
                shares: 6
            }
        );
        assert_eq!((w.day.estimating, w.day.span_secs), (true, 3600));
        let w = at(first + DAY + 60).await;
        assert_eq!(
            w.day,
            Rate {
                hash_rate: 1.0,
                estimating: false,
                span_secs: 86_400,
                shares: 144
            }
        );
    }

    #[tokio::test]
    async fn a_device_back_after_a_pause_reads_its_rate_from_its_return() {
        let first = 10 * DAY;
        // Worker a mined 60 work a minute for 10 minutes, was away two hours, and has mined 120 a minute for
        // five minutes since. Worker b mined 60 a minute for two hours with a five-minute pause after the first.
        let mut shares: Vec<(char, u64, f64)> =
            (0..10).map(|m| ('a', first + 60 * m, 60.0)).collect();
        shares.extend((0..5).map(|m| ('a', first + 3 * HOUR + 60 * m, 120.0)));
        shares.extend(
            (0..120)
                .filter(|m| !(60..65).contains(m))
                .map(|m| ('b', first + 60 * m, 60.0)),
        );
        let store = written("returning", &shares).await;
        let (a, b): (Handle, Handle) = (
            "a".repeat(16).parse().unwrap(),
            "b".repeat(16).parse().unwrap(),
        );
        let at = |handle: Handle, now: u64| {
            let store = store.clone();
            async move {
                store
                    .commit(move |t| windows(t, handle, now, 60))
                    .await
                    .unwrap()
            }
        };

        // The day holds a's earlier 600 work too, but over the day it would read a few percent of its rate.
        let back = Rate {
            hash_rate: 2.0,
            estimating: true,
            span_secs: 240,
            shares: 4,
        };
        let w = at(a, first + 3 * HOUR + 300).await;
        assert_eq!((w.hour, w.day), (back, back));
        // A pause shorter than a window does not split b's run: its hour is filled, the pause in it.
        let w = at(b, first + 2 * HOUR).await;
        assert_eq!(
            w.hour,
            Rate {
                hash_rate: 55.0 * 60.0 / 3600.0,
                estimating: false,
                span_secs: 3600,
                shares: 55
            }
        );
        // Within a window and a period of a's last row, its run is current, the pause since in its span; past
        // that, the run has ended, and a has no hashrate.
        let last = first + 3 * HOUR + 240;
        assert_eq!(at(a, last + 660).await.hour.span_secs, 240 - 60 + 660);
        assert_eq!(at(a, last + 720).await.hour, Rate::NONE);

        let filled = Rate {
            hash_rate: 1.0,
            estimating: false,
            span_secs: 600,
            shares: 1,
        };
        let part = Rate {
            hash_rate: 2.0,
            estimating: true,
            span_secs: 300,
            shares: 2,
        };
        assert_eq!(
            Rate::sum([filled, part]),
            Rate {
                hash_rate: 3.0,
                estimating: false,
                span_secs: 600,
                shares: 3
            }
        );
        assert_eq!(
            Rate::sum([part, part]),
            Rate {
                hash_rate: 4.0,
                estimating: true,
                span_secs: 300,
                shares: 4
            }
        );
    }

    #[tokio::test]
    async fn sums_a_series_over_workers_in_buckets() {
        let store = written(
            "buckets",
            &[
                ('a', 600, 6.0),
                ('b', 600, 60.0),
                ('a', 660, 12.0),
                ('b', 1200, 600.0),
            ],
        )
        .await;
        let both: Vec<Handle> = ["a", "b"]
            .iter()
            .map(|c| c.repeat(16).parse().unwrap())
            .collect();
        let (minutes, tens, ranged) = store
            .commit(move |t| {
                Ok((
                    series(t, &both, 0, 1260, 60)?,
                    series(t, &both, 0, 1260, 600)?,
                    series(t, &both, 600, 1200, 60)?,
                ))
            })
            .await
            .unwrap();
        assert_eq!((minutes.since, minutes.until), (0, 1260));
        assert_eq!(minutes.start, [600, 660, 1200]);
        assert_eq!(minutes.hash_rate, [66.0 / 60.0, 12.0 / 60.0, 600.0 / 60.0]);
        assert_eq!(minutes.accepted, [2, 1, 1]);
        assert_eq!(tens.period, 600);
        assert_eq!(tens.start, [600, 1200]);
        // The last bucket has had 60 s by `until`, and reads its work over them.
        assert_eq!(tens.hash_rate, [78.0 / 600.0, 600.0 / 60.0]);
        assert_eq!(tens.accepted, [3, 1]);
        assert_eq!(
            (ranged.since, ranged.until, ranged.start),
            (600, 1200, vec![600, 660]),
            "a row at the range's end is left out"
        );
    }
}
