//! Retention, under `[retention]`: a fleet whose workers have had no share for its age limit is removed in one
//! transaction, with its fleet rows, its workers' rollups, totals, and best shares, the blocks they found, and
//! the copies of those blocks the submitter kept. Lookups and pages then find nothing of it. A worker that
//! returns gets the same handle and a fresh history.
//!
//! The rollup task runs it after each write. A fleet with a connected worker is kept whatever its age, so live
//! telemetry never names a worker whose fleet row is gone.

use std::{collections::HashSet, path::PathBuf, sync::Arc, time::Duration};

use rusqlite::{Transaction, params};

use super::{Telemetry, fleet::Fleets, handle::Handle};
use crate::store::Store;

/// What the rollup task removes, and where.
pub struct Retention {
    /// How long after its workers' last share a fleet is removed.
    pub fleet_age: Duration,
    /// Forgets the removed workers, so one that returns is recorded in its fleet again.
    pub fleets: Fleets,
    /// The submitter's copies of the blocks found.
    pub blocks_dir: PathBuf,
}

/// What one removal took out.
#[derive(Debug, Default, PartialEq)]
pub struct Removed {
    pub fleets: Vec<Handle>,
    pub handles: Vec<Handle>,
    /// The removed blocks' hashes, in display order.
    pub blocks: Vec<String>,
}

impl Retention {
    /// Removes the fleets whose last share ended before `boundary`, less the age limit. `period` is the rollup
    /// period in seconds.
    pub async fn run(&self, telemetry: &Arc<Telemetry>, store: &Store, boundary: u64, period: u64) {
        let before = boundary.saturating_sub(self.fleet_age.as_secs());
        let connected = telemetry.connected_handles();
        let removed = match store
            .commit(move |t| remove(t, before, period, &connected))
            .await
        {
            Ok(removed) if removed.fleets.is_empty() => return,
            Ok(removed) => removed,
            Err(e) => {
                tracing::error!("cannot remove stale fleets: {e}");
                return;
            }
        };
        self.fleets.forget(&removed.handles);
        telemetry.forget(&removed.fleets, &removed.handles);
        for hash in &removed.blocks {
            let path = self.blocks_dir.join(format!("{hash}.hex"));
            match tokio::fs::remove_file(&path).await {
                Ok(()) => {}
                Err(e) if e.kind() == std::io::ErrorKind::NotFound => {}
                Err(e) => {
                    tracing::warn!(path = %path.display(), "cannot remove a block's copy: {e}")
                }
            }
        }
        tracing::info!(
            fleets = removed.fleets.len(),
            workers = removed.handles.len(),
            blocks = removed.blocks.len(),
            "stale fleets removed"
        );
    }
}

/// Removes every fleet whose last activity, the end of its newest rollup period, its newest block, or when
/// its first worker joined, is before Unix time `before`, unless a worker in `connected` belongs to it.
pub fn remove(
    transaction: &Transaction,
    before: u64,
    period: u64,
    connected: &HashSet<Handle>,
) -> rusqlite::Result<Removed> {
    let stale: Vec<String> = transaction
        .prepare(
            "SELECT fleet FROM (SELECT fleet, max(first_seen, \
             coalesce((SELECT max(start) FROM rollups WHERE rollups.handle = fleets.handle) + ?2, 0), \
             coalesce((SELECT max(found_at) FROM blocks WHERE blocks.handle = fleets.handle), 0)) AS last \
             FROM fleets) GROUP BY fleet HAVING max(last) < ?1",
        )?
        .query_map(params![before as i64, period as i64], |row| row.get(0))?
        .collect::<rusqlite::Result<_>>()?;
    let mut removed = Removed::default();
    let mut handles_of = transaction.prepare("SELECT handle FROM fleets WHERE fleet = ?1")?;
    let mut blocks_of = transaction.prepare("SELECT hash FROM blocks WHERE handle = ?1")?;
    for fleet in stale {
        let handles: Vec<String> = handles_of
            .query_map([&fleet], |row| row.get(0))?
            .collect::<rusqlite::Result<_>>()?;
        let parsed: Vec<Handle> = handles.iter().filter_map(|h| h.parse().ok()).collect();
        if parsed.iter().any(|handle| connected.contains(handle)) {
            continue;
        }
        for handle in &handles {
            for hash in blocks_of.query_map([handle], |row| row.get::<_, String>(0))? {
                removed.blocks.push(hash?);
            }
            for table in ["rollups", "totals", "best_shares", "blocks"] {
                transaction.execute(&format!("DELETE FROM {table} WHERE handle = ?1"), [handle])?;
            }
        }
        transaction.execute("DELETE FROM fleets WHERE fleet = ?1", [&fleet])?;
        if let Ok(fleet) = fleet.parse() {
            removed.fleets.push(fleet);
        }
        removed.handles.extend(parsed);
    }
    Ok(removed)
}

#[cfg(test)]
mod tests {
    use std::time::SystemTime;

    use super::*;
    use crate::{
        mining::pool::tests::id,
        store::DATABASE,
        telemetry::{fleet::Member, rollup},
    };

    fn handle(c: char) -> Handle {
        c.to_string().repeat(16).parse().unwrap()
    }

    fn store() -> Store {
        let dir = std::env::temp_dir().join(format!("haysher-retention-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        Store::open(&dir.join(DATABASE)).unwrap()
    }

    /// Fleet `f` holds workers `a` and `b`, fleet `g` holds `c`, and fleet `h` holds `d`. Worker `a` had its
    /// last share at 1000 and found a block at 500; `b` never had one; `c` had one at 5000; `d` joined at
    /// 100 and is connected.
    async fn seeded(store: &Store) {
        let telemetry = Telemetry::new(60);
        let now = std::time::Instant::now();
        let mut links = Vec::new();
        for c in ['a', 'c'] {
            links.push(telemetry.connect_at(
                handle(c),
                id("solo"),
                crate::stratum::Transport::V1,
                now,
                SystemTime::now(),
            ));
        }
        for (c, unix) in [('a', 1000), ('c', 5000)] {
            let at = SystemTime::UNIX_EPOCH + Duration::from_secs(unix);
            telemetry.accept(
                handle(c),
                crate::stratum::Transport::V1,
                1.0,
                1.0,
                None,
                now,
                at,
            );
        }
        let rows = telemetry.finished(u64::MAX);
        store
            .commit(move |t| {
                rollup::write(t, 6000, &rows)?;
                for (fleet, worker, first_seen) in [
                    ('f', 'a', 100),
                    ('f', 'b', 100),
                    ('g', 'c', 100),
                    ('h', 'd', 100),
                ] {
                    super::super::fleet::insert(
                        t,
                        handle(fleet),
                        "bcrt1qw508d6qejxtdg4y5r3zarvary0c5xw7kygt080",
                        false,
                        &Member {
                            handle: handle(worker),
                            pool: id("solo"),
                            worker: worker.to_string(),
                            first_seen,
                            vendor: None,
                        },
                    )?;
                }
                t.execute(
                    "INSERT INTO blocks (hash, height, pool, status, found_at, handle) \
                     VALUES ('00ab', 5, 'solo', 'mature', 500, ?1)",
                    [handle('a').to_string()],
                )?;
                Ok(())
            })
            .await
            .unwrap();
    }

    fn count(t: &Transaction, table: &str) -> i64 {
        t.query_row(&format!("SELECT COUNT(*) FROM {table}"), [], |row| {
            row.get(0)
        })
        .unwrap()
    }

    #[tokio::test]
    async fn removes_each_fleet_idle_since_the_limit_whole_and_keeps_the_rest() {
        let store = store();
        seeded(&store).await;
        let connected: HashSet<Handle> = [handle('d')].into();

        // Before 1020, the end of a's last period (960 to 1020), nothing is stale but fleet h, whose worker
        // is connected.
        let removed = store
            .commit({
                let connected = connected.clone();
                move |t| remove(t, 1020, 60, &connected)
            })
            .await
            .unwrap();
        assert_eq!(removed, Removed::default());

        // Fleet f's last share ended at 1020: the whole fleet goes, its block with it.
        let (removed, left) = store
            .commit(move |t| {
                let removed = remove(t, 1021, 60, &connected)?;
                let left = ["fleets", "rollups", "totals", "best_shares", "blocks"]
                    .map(|table| count(t, table));
                Ok((removed, left))
            })
            .await
            .unwrap();
        assert_eq!(removed.fleets, [handle('f')]);
        assert_eq!(removed.handles.len(), 2);
        assert_eq!(removed.blocks, ["00ab"]);
        assert_eq!(
            left,
            [2, 1, 1, 1, 0],
            "fleet g's rows and fleet h's place stay"
        );

        // Once d disconnects, its fleet goes by when it joined.
        let removed = store
            .commit(|t| remove(t, 1021, 60, &HashSet::new()))
            .await
            .unwrap();
        assert_eq!(removed.fleets, [handle('h')]);
    }
}
