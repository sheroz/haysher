//! The blocks table: each block the pool found, once per hash, and where it stands.

use std::path::Path;

use bitcoin::{Amount, BlockHash, block::Header, consensus, hashes::Hash, hex::FromHex};
use rusqlite::{Connection, OptionalExtension, Row, Transaction, params};

use crate::{
    mining::pool::PoolId,
    stratum::Transport,
    telemetry::{
        MIN_SHARES, WINDOW,
        handle::Handle,
        rollup::{DEVICE, current_run},
        without_own,
    },
};

/// A block found by a share, on its way to the node.
#[derive(Debug, Clone)]
pub struct FoundBlock {
    pub hash: BlockHash,
    pub height: u32,
    pub pool: PoolId,
    /// The finder's worker name, the part of its username after the address.
    pub worker: String,
    pub transport: Transport,
    pub handle: Handle,
    /// What the block's reward outputs pay the finder's address and the pool wallet.
    pub finder_sats: Amount,
    pub pool_sats: Amount,
    /// The block in hex, as submitblock takes it.
    pub hex: String,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Status {
    /// Sent to the node, and not yet seen on its chain.
    Submitted,
    /// The node refused it: a genuine reject.
    Rejected,
    ConfirmedImmature,
    /// Its coinbase is spendable.
    Mature,
    /// Off the node's active chain.
    Orphaned,
}

impl Status {
    /// The status as a reader would say it.
    pub fn label(self) -> &'static str {
        match self {
            Status::Submitted => "submitted",
            Status::Rejected => "rejected",
            Status::ConfirmedImmature => "confirmed, immature",
            Status::Mature => "mature",
            Status::Orphaned => "orphaned",
        }
    }

    pub fn as_str(self) -> &'static str {
        match self {
            Status::Submitted => "submitted",
            Status::Rejected => "rejected",
            Status::ConfirmedImmature => "confirmed_immature",
            Status::Mature => "mature",
            Status::Orphaned => "orphaned",
        }
    }

    fn parse(text: &str) -> Option<Self> {
        [
            Status::Submitted,
            Status::Rejected,
            Status::ConfirmedImmature,
            Status::Mature,
            Status::Orphaned,
        ]
        .into_iter()
        .find(|status| status.as_str() == text)
    }
}

/// As its code, which the JSON API sends (API reference section 2.8).
impl serde::Serialize for Status {
    fn serialize<S: serde::Serializer>(&self, serializer: S) -> Result<S::Ok, S::Error> {
        serializer.serialize_str(self.as_str())
    }
}

/// A block as the portal lists it.
#[derive(Debug, Clone, PartialEq)]
pub struct Listed {
    pub hash: BlockHash,
    pub height: u32,
    pub found_at: u64,
    pub pool: PoolId,
    pub transport: Option<Transport>,
    pub handle: Option<Handle>,
    pub status: Status,
    /// What the reward outputs paid the finder's address and the pool wallet; None on blocks recorded before
    /// they were.
    pub finder_sats: Option<Amount>,
    pub pool_sats: Option<Amount>,
    /// What its window was allocated, once it was: a pooled or hybrid block's.
    pub allocated: Option<Amount>,
    /// The finder's miner type, if it named one.
    pub vendor: Option<String>,
    /// The compact target it was mined against; None where no copy of it could be read.
    pub bits: Option<u32>,
    /// The finder's and its pool's hashrate over the 10 minutes up to the find, the find's own share left out;
    /// None until the rollups give it, and where it rests on fewer than [`MIN_SHARES`] shares.
    pub hash_rate: Option<f64>,
    pub pool_hash_rate: Option<f64>,
    /// The finder's fleet's address, and whether that fleet is private; None where its fleet is gone.
    pub address: Option<String>,
    pub private: Option<bool>,
}

/// Whose blocks a list holds.
#[derive(Debug, Clone, Copy)]
pub enum Finders {
    All,
    Worker(Handle),
    /// The workers of the fleet this handle names.
    Fleet(Handle),
}

/// The newest `limit` blocks of `finders`, newest first.
pub fn list(
    connection: &Connection,
    finders: Finders,
    limit: u32,
) -> rusqlite::Result<Vec<Listed>> {
    let (worker, fleet) = match finders {
        Finders::All => (None, None),
        Finders::Worker(handle) => (Some(handle.to_string()), None),
        Finders::Fleet(handle) => (None, Some(handle.to_string())),
    };
    let mut statement = connection.prepare(&format!(
        "SELECT {LISTED} FROM blocks \
         WHERE (?1 IS NULL OR handle = ?1) \
         AND (?2 IS NULL OR handle IN (SELECT handle FROM fleets WHERE fleet = ?2)) \
         ORDER BY found_at DESC, height DESC LIMIT ?3"
    ))?;
    statement
        .query_map(params![worker, fleet, limit], listed)?
        .collect()
}

/// The columns [`listed`] reads, in its order, from `blocks`.
const LISTED: &str = "hash, height, pool, transport, handle, status, finder_sats, pool_sats, \
     (SELECT amount FROM snapshots WHERE block = hash), \
     (SELECT vendor FROM fleets f WHERE f.handle = blocks.handle), \
     bits, hash_rate, pool_hash_rate, \
     (SELECT address FROM fleets f WHERE f.handle = blocks.handle), \
     (SELECT private FROM fleets f WHERE f.handle = blocks.handle), \
     hash_rate_shares, pool_hash_rate_shares, found_at";

/// How many columns [`LISTED`] names.
const LISTED_COLUMNS: usize = 18;

/// A block from a row of [`LISTED`]'s columns.
fn listed(row: &Row) -> rusqlite::Result<Listed> {
    let text = |index: usize| row.get::<_, Option<String>>(index);
    let sats = |index: usize| {
        row.get::<_, Option<i64>>(index)
            .map(|sats| sats.map(|sats| Amount::from_sat(sats as u64)))
    };
    // A hashrate with the shares it rests on, told from MIN_SHARES of them.
    let rate = |index: usize, shares: usize| -> rusqlite::Result<Option<f64>> {
        let shares: Option<i64> = row.get(shares)?;
        Ok(row
            .get::<_, Option<f64>>(index)?
            .filter(|_| shares.is_some_and(|shares| shares as u64 >= MIN_SHARES)))
    };
    let status = text(5)?.unwrap_or_default();
    Ok(Listed {
        hash: hash(row, 0)?,
        height: row.get(1)?,
        found_at: row.get::<_, i64>(17)? as u64,
        pool: row.get(2)?,
        transport: text(3)?.as_deref().and_then(Transport::parse),
        handle: text(4)?.and_then(|h| h.parse().ok()),
        status: Status::parse(&status).ok_or_else(|| conversion(5, status))?,
        finder_sats: sats(6)?,
        pool_sats: sats(7)?,
        allocated: sats(8)?,
        vendor: text(9)?,
        bits: row.get(10)?,
        hash_rate: rate(11, 15)?,
        pool_hash_rate: rate(12, 16)?,
        address: text(13)?,
        private: row.get::<_, Option<i64>>(14)?.map(|private| private != 0),
    })
}

/// A block with what its own page adds to its row.
#[derive(Debug, Clone, PartialEq)]
pub struct Detail {
    pub listed: Listed,
    /// The node's answer to submitblock, `accepted` or its reason; None until it answers.
    pub answer: Option<String>,
}

/// Block `hash`, if the pool found it.
pub fn detail(connection: &Connection, hash: BlockHash) -> rusqlite::Result<Option<Detail>> {
    connection
        .query_row(
            &format!("SELECT {LISTED}, result FROM blocks WHERE hash = ?1"),
            [hash.to_string()],
            |row| {
                Ok(Detail {
                    listed: listed(row)?,
                    answer: row.get(LISTED_COLUMNS)?,
                })
            },
        )
        .optional()
}

/// How many blocks the pool found, the node's refusals aside.
pub fn found(connection: &Connection) -> rusqlite::Result<u64> {
    connection.query_row(
        "SELECT COUNT(*) FROM blocks WHERE status != 'rejected'",
        [],
        |row| row.get::<_, i64>(0).map(|n| n as u64),
    )
}

/// How many blocks the worker `handle` found, the node's refusals aside.
pub fn found_by(connection: &Connection, handle: Handle) -> rusqlite::Result<u64> {
    connection.query_row(
        "SELECT COUNT(*) FROM blocks WHERE handle = ?1 AND status != 'rejected'",
        [handle.to_string()],
        |row| row.get::<_, i64>(0).map(|n| n as u64),
    )
}

/// Records `block` as submitted, unless its hash is already recorded, whichever session found it. A pooled or
/// hybrid block takes its window cutoff from the journal if its solution share is already there; otherwise
/// the journal sets it once the share's commit is written.
pub fn insert(
    transaction: &Transaction,
    block: &FoundBlock,
    found_at: u64,
) -> rusqlite::Result<()> {
    transaction.execute(
        "INSERT OR IGNORE INTO blocks \
         (hash, height, pool, status, found_at, worker, transport, handle, finder_sats, pool_sats, cutoff, bits) \
         VALUES (?1, ?2, ?3, 'submitted', ?4, ?5, ?6, ?7, ?8, ?9, \
                 (SELECT sequence FROM journal WHERE proof = ?10), ?11)",
        params![
            block.hash.to_string(),
            block.height,
            block.pool,
            found_at as i64,
            block.worker,
            block.transport.as_str(),
            block.handle.to_string(),
            block.finder_sats.to_sat() as i64,
            block.pool_sats.to_sat() as i64,
            &block.hash.to_byte_array()[..],
            bits(&block.hex),
        ],
    )?;
    Ok(())
}

/// The compact target in the header of a block in hex, as submitblock takes it and the submitter keeps it;
/// None if it is not a block.
fn bits(hex: &str) -> Option<u32> {
    let bytes = Vec::<u8>::from_hex(hex.trim().get(..160)?).ok()?;
    let header: Header = consensus::deserialize(&bytes).ok()?;
    Some(header.bits.to_consensus())
}

/// Gives each block recorded without its bits those of its copy in `dir`, where the submitter keeps each block it
/// sends as `<hash>.hex`. A block whose copy cannot be read keeps none.
pub fn fill_bits(transaction: &Transaction, dir: &Path) -> rusqlite::Result<usize> {
    let hashes: Vec<String> = transaction
        .prepare("SELECT hash FROM blocks WHERE bits IS NULL")?
        .query_map([], |row| row.get(0))?
        .collect::<rusqlite::Result<_>>()?;
    let mut update = transaction.prepare("UPDATE blocks SET bits = ?2 WHERE hash = ?1")?;
    let mut filled = 0;
    for hash in hashes {
        let copy = std::fs::read_to_string(dir.join(format!("{hash}.hex")));
        if let Some(bits) = copy.ok().as_deref().and_then(bits) {
            filled += update.execute(params![hash, bits])?;
        }
    }
    Ok(filled)
}

/// Gives each block found before Unix time `boundary`, whose period the rollups now hold, its finder's and its
/// pool's hashrate over the `span` seconds that end with the period of `period` seconds it was found in, as the
/// best shares read a worker's hashrate then, and the accepted shares each rests on. The find's own share is
/// left out, as one of the finder's shares of its period at their average work: a window read at a find always
/// holds that share, which would read a share high. Each counts from the start of the finder's or the pool's
/// run of mining then ([`current_run`]), as a live hashrate does: from the run's second period, since the first
/// holds only part of one, so a device that finds a block three minutes after it starts reads its rate, not
/// three tenths of it; one that finds it in its run's first period has no full period to tell, and no figure.
/// A figure the rollups hold no work for stays None, and is tried again at the next boundary.
pub fn fill_rates(
    transaction: &Transaction,
    boundary: u64,
    period: u64,
    span: u64,
) -> rusqlite::Result<()> {
    let pending: Vec<(String, Option<String>, String, i64)> = transaction
        .prepare(
            "SELECT hash, handle, pool, found_at FROM blocks \
             WHERE (hash_rate_shares IS NULL OR pool_hash_rate_shares IS NULL) AND found_at < ?1",
        )?
        .query_map([boundary as i64], |row| {
            Ok((row.get(0)?, row.get(1)?, row.get(2)?, row.get(3)?))
        })?
        .collect::<rusqlite::Result<_>>()?;
    let reach = span + WINDOW.as_secs() + period;
    // The work, the accepted shares, and the seconds of the rows `filter` takes with `key` as ?1, from the start
    // of the find's span `first`, or of its run's second period if later, to its own period `own`, the find's
    // share left out as one of `own_shares`; zero where the run began in the find's own period, and None where
    // there is no row.
    let rate = |filter: &str, key: &str, first: i64, own: i64, own_shares: (f64, u64)| {
        let end = own + period as i64;
        let run = current_run(transaction, filter, key, end as u64, reach, period)?;
        let from = match run {
            Some(run) if run as i64 > first => run as i64 + period as i64,
            _ => first,
        };
        if from > own {
            return Ok(Some((0.0, 0, 0)));
        }
        transaction.query_row(
            &format!(
                "SELECT sum(work), sum(accepted) FROM rollups \
                 WHERE {filter} AND start BETWEEN ?2 AND ?3"
            ),
            params![key, from, own],
            |row| {
                let work: Option<f64> = row.get(0)?;
                let shares: Option<i64> = row.get(1)?;
                Ok(work.zip(shares).map(|(work, shares)| {
                    let (work, shares) = without_own(work, shares as u64, own_shares);
                    (work, shares, (end - from) as u64)
                }))
            },
        )
    };
    let finder = DEVICE;
    for (hash, handle, pool, found_at) in pending {
        // The period a block was found in starts at found_at / period * period, and its span at that start,
        // plus a period, less the span.
        let own = found_at / period as i64 * period as i64;
        let first = own + period as i64 - span as i64;
        let (finder_rate, own_shares) = match &handle {
            Some(handle) => {
                let own_shares: (f64, i64) = transaction.query_row(
                    &format!(
                        "SELECT total(work), coalesce(sum(accepted), 0) FROM rollups \
                         WHERE {finder} AND start = ?2"
                    ),
                    params![handle, own],
                    |row| Ok((row.get(0)?, row.get(1)?)),
                )?;
                let own_shares = (own_shares.0, own_shares.1 as u64);
                (rate(finder, handle, first, own, own_shares)?, own_shares)
            }
            None => (None, (0.0, 0)),
        };
        let pool_rate = rate("pool = ?1", &pool, first, own, own_shares)?;
        for (rate, column) in [(finder_rate, "hash_rate"), (pool_rate, "pool_hash_rate")] {
            if let Some((work, shares, secs)) = rate {
                let hash_rate = if secs == 0 { 0.0 } else { work / secs as f64 };
                transaction.execute(
                    &format!(
                        "UPDATE blocks SET {column} = ?2, {column}_shares = ?3 \
                         WHERE hash = ?1 AND {column}_shares IS NULL"
                    ),
                    params![hash, hash_rate, shares as i64],
                )?;
            }
        }
    }
    Ok(())
}

/// Records the node's answer to block `hash`, marking a genuine reject rejected.
pub fn record_answer(
    transaction: &Transaction,
    hash: BlockHash,
    result: &str,
    rejected: bool,
) -> rusqlite::Result<()> {
    transaction.execute(
        "UPDATE blocks SET result = ?2, status = IIF(?3, 'rejected', status) WHERE hash = ?1",
        params![hash.to_string(), result, rejected],
    )?;
    Ok(())
}

/// Block `hash`'s height and when it was found, in Unix seconds, if it is recorded.
pub fn placed(connection: &Connection, hash: BlockHash) -> rusqlite::Result<Option<(u32, u64)>> {
    connection
        .query_row(
            "SELECT height, found_at FROM blocks WHERE hash = ?1",
            [hash.to_string()],
            |row| Ok((row.get(0)?, row.get::<_, i64>(1)? as u64)),
        )
        .optional()
}

/// The blocks the node never answered for, oldest first, each with the Unix time it was found.
pub fn unanswered(transaction: &Transaction) -> rusqlite::Result<Vec<(BlockHash, u64)>> {
    let mut statement = transaction.prepare(
        "SELECT hash, found_at FROM blocks WHERE result IS NULL ORDER BY found_at, hash",
    )?;
    statement
        .query_map([], |row| Ok((hash(row, 0)?, row.get::<_, i64>(1)? as u64)))?
        .collect()
}

/// A block whose status follows the chain.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Tracked {
    pub hash: BlockHash,
    pub height: u32,
    pub pool: PoolId,
    pub status: Status,
    /// Whether its allocations are pending in the ledger, waiting for maturity.
    pub unreleased: bool,
}

/// The blocks whose status follows the chain, answered and not rejected: those at `min_height` or above, and
/// those deeper whose allocations are still pending.
pub fn tracked(transaction: &Transaction, min_height: u32) -> rusqlite::Result<Vec<Tracked>> {
    let mut statement = transaction.prepare(
        "SELECT hash, status, hash IN (SELECT block FROM unreleased), height, pool FROM blocks \
         WHERE result IS NOT NULL AND status != 'rejected' \
         AND (height >= ?1 OR hash IN (SELECT block FROM unreleased)) ORDER BY height",
    )?;
    statement
        .query_map([min_height], |row| {
            let text: String = row.get(1)?;
            let status = Status::parse(&text).ok_or_else(|| conversion(1, text))?;
            Ok(Tracked {
                hash: hash(row, 0)?,
                status,
                unreleased: row.get(2)?,
                height: row.get(3)?,
                pool: row.get(4)?,
            })
        })?
        .collect()
}

pub fn set_status(
    transaction: &Transaction,
    hash: BlockHash,
    status: Status,
) -> rusqlite::Result<()> {
    transaction.execute(
        "UPDATE blocks SET status = ?2 WHERE hash = ?1",
        params![hash.to_string(), status.as_str()],
    )?;
    Ok(())
}

fn hash(row: &Row, index: usize) -> rusqlite::Result<BlockHash> {
    let text: String = row.get(index)?;
    text.parse().map_err(|_| conversion(index, text))
}

fn conversion(index: usize, text: String) -> rusqlite::Error {
    rusqlite::Error::FromSqlConversionFailure(
        index,
        rusqlite::types::Type::Text,
        format!("unexpected value {text:?}").into(),
    )
}

#[cfg(test)]
mod tests {
    use bitcoin::hashes::Hash;

    use super::*;
    use crate::{
        mining::pool::tests::id,
        store::{DATABASE, Store},
    };

    fn store(name: &str) -> Store {
        let dir =
            std::env::temp_dir().join(format!("haysher-blocks-{}-{name}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        Store::open(&dir.join(DATABASE)).unwrap()
    }

    fn found(n: u8, height: u32) -> FoundBlock {
        FoundBlock {
            hash: BlockHash::from_byte_array([n; 32]),
            height,
            pool: id("solo"),
            worker: "rig".into(),
            transport: Transport::V1,
            handle: "aaaaaaaaaaaaaaaa".parse().unwrap(),
            finder_sats: Amount::ZERO,
            pool_sats: Amount::ZERO,
            hex: String::new(),
        }
    }

    #[tokio::test]
    async fn records_a_block_once_per_hash() {
        let store = store("once");
        let block = found(1, 10);
        for _ in 0..2 {
            let block = block.clone();
            store.commit(move |t| insert(t, &block, 0)).await.unwrap();
        }
        let count: u32 = store
            .commit(|t| t.query_row("SELECT COUNT(*) FROM blocks", [], |row| row.get(0)))
            .await
            .unwrap();
        assert_eq!(count, 1);
    }

    #[tokio::test]
    async fn counts_a_workers_blocks_but_not_the_rejected() {
        let store = store("found-by");
        let (a, b) = (found(1, 10), found(2, 11));
        let (handle, rejected) = (a.handle, b.hash);
        store
            .commit(move |t| {
                insert(t, &a, 0)?;
                insert(t, &b, 0)?;
                set_status(t, rejected, Status::Rejected)
            })
            .await
            .unwrap();
        let other: Handle = "bbbbbbbbbbbbbbbb".parse().unwrap();
        let counts = store
            .commit(move |t| Ok((found_by(t, handle)?, found_by(t, other)?)))
            .await
            .unwrap();
        assert_eq!(counts, (1, 0));
    }

    #[tokio::test]
    async fn lists_the_newest_first_every_finders_one_or_a_fleets() {
        let store = store("list");
        let mut other = found(2, 11);
        other.handle = "bbbbbbbbbbbbbbbb".parse().unwrap();
        other.transport = Transport::V2Native;
        other.pool = id("hybrid");
        other.finder_sats = Amount::from_sat(104_989_500);
        other.pool_sats = Amount::from_sat(205_285_500);
        let (a, b) = (found(1, 10), other.clone());
        store
            .commit(move |t| {
                insert(t, &a, 100)?;
                insert(t, &b, 200)
            })
            .await
            .unwrap();
        let all = store.commit(|t| list(t, Finders::All, 10)).await.unwrap();
        assert_eq!(
            all.iter().map(|b| b.height).collect::<Vec<_>>(),
            [11, 10],
            "newest first"
        );
        assert_eq!(
            (all[0].transport, all[0].handle, all[0].status),
            (
                Some(Transport::V2Native),
                Some(other.handle),
                Status::Submitted
            )
        );
        assert_eq!(
            (all[0].pool.clone(), all[0].finder_sats, all[0].pool_sats),
            (id("hybrid"), Some(other.finder_sats), Some(other.pool_sats))
        );
        let mine = store
            .commit(move |t| list(t, Finders::Worker(other.handle), 10))
            .await
            .unwrap();
        assert_eq!(mine.len(), 1);
        assert_eq!(mine[0].found_at, 200);
        let detail = store
            .commit(move |t| detail(t, other.hash))
            .await
            .unwrap()
            .unwrap();
        assert_eq!(detail.listed, mine[0]);
        let fleet: Handle = "cccccccccccccccc".parse().unwrap();
        store
            .commit(move |t| {
                t.execute(
                    "INSERT INTO fleets (fleet, handle, pool, worker, first_seen) \
                     VALUES (?1, 'aaaaaaaaaaaaaaaa', 'solo', 'rig', 0)",
                    [fleet.to_string()],
                )
            })
            .await
            .unwrap();
        let fleets = store
            .commit(move |t| list(t, Finders::Fleet(fleet), 10))
            .await
            .unwrap();
        assert_eq!(
            fleets.iter().map(|b| b.height).collect::<Vec<_>>(),
            [10],
            "only the fleet's worker's"
        );
        assert_eq!(fleets[0].found_at, 100);
        assert_eq!(
            store
                .commit(|t| list(t, Finders::All, 1))
                .await
                .unwrap()
                .len(),
            1
        );
    }

    #[tokio::test]
    async fn tracks_answered_blocks_that_were_not_rejected() {
        let store = store("tracked");
        let (a, b, c, d) = (found(1, 10), found(2, 11), found(3, 12), found(4, 5));
        let hashes = (a.hash, b.hash, c.hash, d.hash);
        store
            .commit(move |t| {
                for block in [&a, &b, &c, &d] {
                    insert(t, block, 0)?;
                }
                record_answer(t, a.hash, "accepted", false)?;
                record_answer(t, b.hash, "time-too-new", true)?;
                record_answer(t, d.hash, "duplicate", false)
            })
            .await
            .unwrap();

        let unanswered = store.commit(unanswered).await.unwrap();
        assert_eq!(unanswered.len(), 1);
        assert_eq!(unanswered[0].0, hashes.2);
        let tracked = |min_height| {
            store.commit(move |t| {
                Ok(tracked(t, min_height)?
                    .into_iter()
                    .map(|block| (block.hash, block.status))
                    .collect::<Vec<_>>())
            })
        };
        assert_eq!(
            tracked(6).await.unwrap(),
            [(hashes.0, Status::Submitted)],
            "b rejected, c unanswered, d too deep"
        );

        store
            .commit(move |t| set_status(t, hashes.0, Status::Mature))
            .await
            .unwrap();
        assert_eq!(
            tracked(0).await.unwrap(),
            [(hashes.3, Status::Submitted), (hashes.0, Status::Mature)]
        );
    }

    /// A block in hex whose header carries `bits`, with no transactions.
    fn block_hex(bits: u32) -> String {
        let header = Header {
            version: bitcoin::block::Version::from_consensus(0x2000_0000),
            prev_blockhash: BlockHash::all_zeros(),
            merkle_root: bitcoin::TxMerkleNode::all_zeros(),
            time: 0,
            bits: bitcoin::CompactTarget::from_consensus(bits),
            nonce: 0,
        };
        consensus::encode::serialize_hex(&header) + "00"
    }

    #[tokio::test]
    async fn keeps_a_blocks_bits_and_reads_an_older_ones_from_its_copy() {
        let store = store("bits");
        let dir =
            std::env::temp_dir().join(format!("haysher-blocks-{}-copies", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        let mut kept = found(1, 10);
        kept.hex = block_hex(0x1b00_a7c5);
        let (older, unread) = (found(2, 11), found(3, 12));
        std::fs::write(
            dir.join(format!("{}.hex", older.hash)),
            block_hex(0x1a10_c6e6),
        )
        .unwrap();
        store
            .commit(move |t| {
                insert(t, &kept, 0)?;
                insert(t, &older, 0)?;
                insert(t, &unread, 0)
            })
            .await
            .unwrap();
        let filled = store.commit(move |t| fill_bits(t, &dir)).await.unwrap();
        assert_eq!(filled, 1, "only the older block has a copy to read");
        let bits: Vec<_> = store
            .commit(|t| list(t, Finders::All, 10))
            .await
            .unwrap()
            .into_iter()
            .map(|b| (b.height, b.bits))
            .collect();
        assert_eq!(
            bits,
            [(12, None), (11, Some(0x1a10_c6e6)), (10, Some(0x1b00_a7c5))]
        );
    }

    #[tokio::test]
    async fn fills_the_finders_and_the_pools_hashrate_once_the_find_is_rolled_up() {
        let store = store("rates");
        let (block, sparse) = (found(1, 10), found(2, 11));
        store
            .commit(move |t| {
                insert(t, &block, 1000)?;
                insert(t, &sparse, 2980)?;
                // Periods of 60 s: the first find's starts at 960, and its 600 s span at 420. The row at 360 is
                // outside it, and the other worker's counts toward the pool alone. The second find's period
                // starts at 2940, where the finder had 3 shares in its span; the pool's run starts at 2640, after
                // a pause, so its figure starts at 2700.
                for (start, handle, accepted, work) in [
                    (360, "aaaaaaaaaaaaaaaa", 5, 9e9),
                    (420, "aaaaaaaaaaaaaaaa", 5, 7000.0),
                    (960, "aaaaaaaaaaaaaaaa", 6, 6000.0),
                    (900, "bbbbbbbbbbbbbbbb", 12, 6000.0),
                    (2640, "bbbbbbbbbbbbbbbb", 1, 600.0),
                    (2700, "bbbbbbbbbbbbbbbb", 20, 11_800.0),
                    (2940, "aaaaaaaaaaaaaaaa", 3, 300.0),
                ] {
                    t.execute(
                        "INSERT INTO rollups (start, handle, pool, transport, accepted, work, stale, \
                         duplicate, low_difficulty, bad_version, invalid, best) \
                         VALUES (?1, ?2, 'solo', 'V1', ?3, ?4, 0, 0, 0, 0, 0, 1)",
                        params![start, handle, accepted, work],
                    )?;
                }
                Ok(())
            })
            .await
            .unwrap();
        let rates = |boundary| {
            let store = store.clone();
            async move {
                store
                    .commit(move |t| {
                        fill_rates(t, boundary, 60, 600)?;
                        Ok(list(t, Finders::All, 2)?
                            .into_iter()
                            .map(|b| (b.height, b.hash_rate, b.pool_hash_rate))
                            .collect::<Vec<_>>())
                    })
                    .await
                    .unwrap()
            }
        };
        assert_eq!(
            rates(960).await,
            [(11, None, None), (10, None, None)],
            "the find's period is not written yet"
        );
        // The finder's 13,000 work in 11 shares, less its find's share, 1,000 of its period's 6,000: 12,000 in
        // 10 shares over 600 s. The pool's adds the other worker's 6,000 in 12.
        assert_eq!(
            rates(1020).await,
            [(11, None, None), (10, Some(20.0), Some(30.0))]
        );
        // The second finder's 2 other shares are too few to tell; its pool's, with the other worker's 20, are not:
        // 12,000 work over the 300 s from 2700.
        assert_eq!(
            rates(3060).await,
            [(11, None, Some(40.0)), (10, Some(20.0), Some(30.0))]
        );
    }

    #[tokio::test]
    async fn counts_the_finders_hashrate_from_the_start_of_its_run() {
        let store = store("runs");
        let back = found(1, 10);
        let early = FoundBlock {
            handle: "cccccccccccccccc".parse().unwrap(),
            ..found(2, 11)
        };
        store
            .commit(move |t| {
                // Periods of 60 s. Worker a mined until 2100, was away 15 minutes, and came back at 3000; it finds
                // a block at 3200, in the period at 3180, whose 600 s span starts at 2640. Worker c starts in the
                // period at 4980 and finds a block at 5010, in that same period.
                insert(t, &back, 3200)?;
                insert(t, &early, 5010)?;
                for (start, handle, accepted, work) in [
                    (2100, "aaaaaaaaaaaaaaaa", 11, 1100.0),
                    (3000, "aaaaaaaaaaaaaaaa", 11, 1100.0),
                    (3060, "aaaaaaaaaaaaaaaa", 11, 1100.0),
                    (3120, "aaaaaaaaaaaaaaaa", 11, 1100.0),
                    (3180, "aaaaaaaaaaaaaaaa", 11, 1100.0),
                    (4980, "cccccccccccccccc", 12, 1200.0),
                ] {
                    t.execute(
                        "INSERT INTO rollups (start, handle, pool, transport, accepted, work, stale, \
                         duplicate, low_difficulty, bad_version, invalid, best) \
                         VALUES (?1, ?2, 'solo', 'V1', ?3, ?4, 0, 0, 0, 0, 0, 1)",
                        params![start, handle, accepted, work],
                    )?;
                }
                fill_rates(t, 5040, 60, 600)?;
                Ok(())
            })
            .await
            .unwrap();
        let rates = store
            .commit(move |t| {
                Ok(list(t, Finders::All, 2)?
                    .into_iter()
                    .map(|b| (b.height, b.hash_rate, b.pool_hash_rate))
                    .collect::<Vec<_>>())
            })
            .await
            .unwrap();
        // a's run starts at 3000, so its figure starts at the run's second period: 3,300 work in 33 shares, less
        // the find's share of 100, over the 180 s to its find's period's end, not over 600 s. Its pool's run is
        // its own, so the pool's figure is the same. c's find came in its run's first period, and its pool's:
        // no figure.
        let back = (3300.0 - 100.0) / 180.0;
        assert_eq!(rates, [(11, None, None), (10, Some(back), Some(back))]);
    }
}
