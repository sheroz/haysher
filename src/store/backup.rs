//! The database's snapshots: one every interval, and one at once
//! after a block with a pool output is allocated or a payout batch is broadcast, so the records that move money
//! wait for no interval. `VACUUM INTO` copies the database as one read transaction sees it, on a connection of
//! its own, so neither the writer nor the portal waits. A snapshot is written under a hidden temporary name
//! and renamed into place, so another host's pull never copies half of one, and the oldest beyond `keep` are
//! removed. A snapshot that fails is logged and counted, and mining and the journal carry on.

use std::{
    fs, io,
    path::{Path, PathBuf},
    time::SystemTime,
};

use rusqlite::{Connection, OpenFlags};
use tokio::sync::Notify;

use crate::{config::Backup, metrics, task};

/// A snapshot's name: `haysher-<Unix milliseconds>.sqlite3`, so names sort by when they were taken.
const PREFIX: &str = "haysher-";
const SUFFIX: &str = ".sqlite3";

/// A snapshot asked for out of turn. Without `[backup]` nothing takes it.
static NOW: Notify = Notify::const_new();

#[derive(Debug, thiserror::Error)]
pub enum BackupError {
    #[error("{0}")]
    Io(#[from] io::Error),
    #[error("{0}")]
    Sqlite(#[from] rusqlite::Error),
}

/// Asks for a snapshot at once: a block with a pool output was allocated, or a payout batch broadcast.
pub fn now() {
    NOW.notify_one();
}

/// Starts the snapshots of `database` that `settings` asks for. It runs for the life of the process, the
/// first snapshot at once.
pub fn spawn(database: PathBuf, settings: Backup) {
    task::spawn("database snapshots", async move {
        let mut interval = tokio::time::interval(settings.interval);
        interval.set_missed_tick_behavior(tokio::time::MissedTickBehavior::Delay);
        loop {
            tokio::select! {
                _ = interval.tick() => {}
                () = NOW.notified() => {}
            }
            let (database, dir, keep) = (database.clone(), settings.dir.clone(), settings.keep);
            let taken = tokio::task::spawn_blocking(move || take(&database, &dir, keep)).await;
            if let Err(e) = taken {
                let dir = settings.dir.display();
                tracing::error!(%dir, "cannot snapshot the database: {e}");
                metrics::backup_failed();
            }
        }
    });
}

/// Writes a snapshot of `database` into `dir` now and removes the oldest beyond `keep`, logging what fails. One
/// that is written counts as such, whatever becomes of the old ones.
fn take(database: &Path, dir: &Path, keep: usize) {
    let shown = dir.display();
    match snapshot(database, dir, SystemTime::now()) {
        Ok(path) => {
            tracing::debug!(snapshot = %path.display(), "database snapshot written");
            metrics::backup_written(SystemTime::now());
        }
        Err(e) => {
            tracing::error!(dir = %shown, "cannot snapshot the database: {e}");
            metrics::backup_failed();
            return;
        }
    }
    if let Err((path, e)) = prune(dir, keep) {
        tracing::error!(
            path = %path.display(),
            keep,
            "cannot remove old database snapshots, which fill the disk in time: {e}"
        );
    }
}

/// Writes a snapshot of `database` into `dir`, named for `at`.
fn snapshot(database: &Path, dir: &Path, at: SystemTime) -> Result<PathBuf, BackupError> {
    fs::create_dir_all(dir)?;
    let millis = at
        .duration_since(SystemTime::UNIX_EPOCH)
        .map_or(0, |d| d.as_millis());
    let name = format!("{PREFIX}{millis}{SUFFIX}");
    let path = dir.join(&name);
    let temporary = dir.join(format!(".{name}.tmp"));
    // A file left by a snapshot that failed halfway; VACUUM INTO refuses to overwrite one.
    let _ = fs::remove_file(&temporary);
    let connection = Connection::open_with_flags(database, OpenFlags::SQLITE_OPEN_READ_ONLY)?;
    connection.execute("VACUUM INTO ?1", [temporary.to_string_lossy()])?;
    drop(connection);
    fs::rename(&temporary, &path)?;
    Ok(path)
}

/// Removes the oldest snapshots in `dir` beyond `keep`; any other file is left alone. Fails with the path that
/// could not be read or removed.
fn prune(dir: &Path, keep: usize) -> Result<(), (PathBuf, io::Error)> {
    let unread = |e| (dir.to_owned(), e);
    let mut snapshots: Vec<(u128, PathBuf)> = Vec::new();
    for entry in fs::read_dir(dir).map_err(unread)? {
        let path = entry.map_err(unread)?.path();
        let millis = path
            .file_name()
            .and_then(|name| name.to_str())
            .and_then(|name| {
                name.strip_prefix(PREFIX)?
                    .strip_suffix(SUFFIX)?
                    .parse()
                    .ok()
            });
        if let Some(millis) = millis {
            snapshots.push((millis, path));
        }
    }
    snapshots.sort();
    let excess = snapshots.len().saturating_sub(keep);
    for (_, path) in &snapshots[..excess] {
        fs::remove_file(path).map_err(|e| (path.clone(), e))?;
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use std::time::Duration;

    use tracing::Level;

    use super::*;
    use crate::{
        log::testing::capture,
        store::{DATABASE, Store},
    };

    fn fresh(name: &str) -> PathBuf {
        let dir =
            std::env::temp_dir().join(format!("haysher-backup-{}-{name}", std::process::id()));
        let _ = fs::remove_dir_all(&dir);
        fs::create_dir_all(&dir).unwrap();
        dir
    }

    fn at(millis: u64) -> SystemTime {
        SystemTime::UNIX_EPOCH + Duration::from_millis(millis)
    }

    fn names(dir: &Path) -> Vec<String> {
        let mut names: Vec<String> = fs::read_dir(dir)
            .unwrap()
            .map(|entry| entry.unwrap().file_name().into_string().unwrap())
            .collect();
        names.sort();
        names
    }

    #[tokio::test]
    async fn a_snapshot_opens_as_the_database_and_the_newest_are_kept() {
        let dir = fresh("snapshot");
        let database = dir.join(DATABASE);
        let store = Store::open(&database).unwrap();
        store
            .commit(|t| {
                t.execute(
                    "INSERT INTO totals (handle, accepted, rejected, through) \
                     VALUES ('aaaaaaaaaaaaaaaa', 7, 1, 60)",
                    [],
                )
            })
            .await
            .unwrap();
        let backups = dir.join("backups");
        let first = snapshot(&database, &backups, at(1_000)).unwrap();
        assert_eq!(first, backups.join("haysher-1000.sqlite3"));
        let copy = Connection::open(&first).unwrap();
        let accepted: i64 = copy
            .query_row("SELECT accepted FROM totals", [], |row| row.get(0))
            .unwrap();
        assert_eq!(accepted, 7, "the committed rows");
        drop(copy);
        let restored = dir.join("restored.sqlite3");
        fs::copy(&first, &restored).unwrap();
        assert!(
            Store::open(&restored).is_ok(),
            "a store opens on a copy, as a restore does"
        );

        fs::write(backups.join("notes.txt"), "kept").unwrap();
        snapshot(&database, &backups, at(2_000)).unwrap();
        snapshot(&database, &backups, at(3_000)).unwrap();
        prune(&backups, 2).unwrap();
        assert_eq!(
            names(&backups),
            ["haysher-2000.sqlite3", "haysher-3000.sqlite3", "notes.txt"],
            "the newest two, and nothing else touched"
        );
    }

    #[test]
    fn a_failed_snapshot_leaves_no_file_behind_its_name() {
        let dir = fresh("failed");
        let backups = dir.join("backups");
        assert!(snapshot(&dir.join("missing.sqlite3"), &backups, at(1_000)).is_err());
        assert!(
            names(&backups).iter().all(|name| !name.starts_with(PREFIX)),
            "{:?}",
            names(&backups)
        );
    }

    #[tokio::test]
    async fn an_old_snapshot_that_cannot_be_removed_is_not_a_failed_snapshot() {
        let log = capture();
        let dir = fresh("unremovable");
        let database = dir.join(DATABASE);
        let _store = Store::open(&database).unwrap();
        let backups = dir.join("backups");
        // A directory under a snapshot's name, which no file removal takes.
        let stuck = backups.join("haysher-1000.sqlite3");
        fs::create_dir_all(&stuck).unwrap();
        take(&database, &backups, 1);
        assert_eq!(names(&backups).len(), 2, "the new one written");
        let failed = log.lines(Level::ERROR, "");
        assert_eq!(failed.len(), 1, "{failed:?}");
        assert!(failed[0].contains("cannot remove old database snapshots"));
        assert!(failed[0].contains(&format!("path={}", stuck.display())));

        take(&dir.join("missing.sqlite3"), &backups, 1);
        let failed = log.lines(Level::ERROR, "cannot snapshot the database");
        assert!(failed[0].contains(&format!("dir={}", backups.display())));
    }

    /// Waits until `dir` holds `count` snapshots.
    async fn until(dir: &Path, count: usize) {
        let snapshots = || {
            fs::read_dir(dir).map_or(0, |entries| {
                entries
                    .filter(|entry| {
                        let name = entry.as_ref().unwrap().file_name();
                        name.to_string_lossy().starts_with(PREFIX)
                    })
                    .count()
            })
        };
        for _ in 0..200 {
            if snapshots() >= count {
                return;
            }
            tokio::time::sleep(Duration::from_millis(25)).await;
        }
        panic!("{count} snapshots, found {}", snapshots());
    }

    #[tokio::test]
    async fn takes_one_at_once_and_one_when_asked_out_of_turn() {
        let dir = fresh("trigger");
        let database = dir.join(DATABASE);
        let _store = Store::open(&database).unwrap();
        let backups = dir.join("backups");
        spawn(
            database,
            Backup {
                dir: backups.clone(),
                interval: Duration::from_secs(3600),
                keep: 10,
            },
        );
        until(&backups, 1).await;
        // A name of its own: snapshots are named to the millisecond.
        tokio::time::sleep(Duration::from_millis(5)).await;
        now();
        until(&backups, 2).await;
    }
}
