//! The pool's blocks with their status, newest first, each tagged by pool and
//! transport and naming its finder by handle, and by its address shortened where `[portal] public_addresses`
//! allows. A worker's list holds its own the same way, and a fleet's those
//! of its workers, each by name. The three block lists of the API (API reference section 2.8) are built from
//! one block model.

use bitcoin::{Amount, BlockHash, CompactTarget, Target, hashes::Hash};
use serde::Serialize;

use super::Portal;
use crate::{
    mining::{pool::PoolId, target},
    pool::{
        blocks::{self, Finders, Listed, Status},
        lifecycle::COINBASE_MATURITY,
    },
    store::StoreError,
    telemetry::fleet::{Member, shortened},
};

/// Blocks a list holds at most, and a page shows: enough for a regtest run's recent ones.
pub const LIMIT: u32 = 200;

/// A block, in raw values.
#[derive(Debug, Serialize)]
pub struct Block {
    pub height: u32,
    pub found_at: u64,
    pub hash: String,
    pub pool: PoolId,
    /// None on blocks recorded before it was noted.
    pub transport: Option<&'static str>,
    /// The finder's worker handle; None on blocks recorded before it was.
    pub finder: Option<String>,
    /// The finder's worker name, on a fleet's list, which knows it; empty for a bare-address worker.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub finder_name: Option<String>,
    /// The finder's miner type, if it named one.
    pub miner: Option<String>,
    pub status: Status,
    /// What the block paid its finder's address and the pool wallet; None where it paid no such output (a
    /// pooled block's finder, a solo block's pool), whatever its pool's finder is now.
    pub finder_sats: Option<u64>,
    pub pool_sats: Option<u64>,
    /// What its window was allocated; None for a solo block, or one not yet allocated.
    pub allocated_sats: Option<u64>,
    /// Blocks until its coinbase matures, 0 once mature; None off the chain, or without a template.
    pub blocks_to_maturity: Option<i64>,
    /// The finder's hashrate over the 10 minutes up to the find; None until the rollups give it.
    pub hash_rate: Option<f64>,
    /// The difficulty the block's hash reached, at least the network difficulty.
    pub hash_difficulty: f64,
    /// The difficulty of the target it was mined against; None where it was not kept.
    pub network_difficulty: Option<f64>,
    /// The finder's address cut to its first 6 and last 4 characters, where `[portal] public_addresses` allows,
    /// its fleet is open, and the block paid that address. A block that paid the pool wallet alone puts no finder's
    /// address on the chain, so it names none. None otherwise.
    pub finder_short_address: Option<String>,
}

impl Block {
    /// `block`, its maturity counted from `tip`, the current tip's height, its finder by short address if
    /// `public_addresses`.
    pub(super) fn new(block: Listed, tip: Option<i64>, public_addresses: bool) -> Self {
        let blocks_to_maturity = match (block.status, tip) {
            (Status::ConfirmedImmature | Status::Mature, Some(tip)) => {
                // Mature with more than COINBASE_MATURITY confirmations, as the lifecycle task counts.
                Some((COINBASE_MATURITY + 1 - (tip - i64::from(block.height) + 1)).max(0))
            }
            _ => None,
        };
        let finder_sats = block
            .finder_sats
            .filter(|sats| *sats > Amount::ZERO)
            .map(|a| a.to_sat());
        let finder_short_address = block
            .address
            .as_deref()
            .filter(|_| public_addresses && block.private == Some(false) && finder_sats.is_some())
            .map(shortened);
        Block {
            height: block.height,
            found_at: block.found_at,
            hash: block.hash.to_string(),
            pool: block.pool.clone(),
            transport: block.transport.map(|t| t.as_str()),
            finder: block.handle.map(|h| h.to_string()),
            finder_name: None,
            miner: block.vendor,
            status: block.status,
            finder_sats,
            pool_sats: block
                .pool_sats
                .filter(|sats| *sats > Amount::ZERO)
                .map(|a| a.to_sat()),
            allocated_sats: block.allocated.map(|a| a.to_sat()),
            blocks_to_maturity,
            hash_rate: block.hash_rate,
            hash_difficulty: hash_difficulty(block.hash),
            network_difficulty: block.bits.map(|bits| {
                target::difficulty(Target::from_compact(CompactTarget::from_consensus(bits)))
            }),
            finder_short_address,
        }
    }
}

/// A block list, as the API sends it.
#[derive(Debug, Serialize)]
pub struct Blocks {
    pub blocks: Vec<Block>,
}

impl Portal {
    /// The newest `limit` blocks of `finders`, each with its maturity against the current tip.
    pub async fn blocks(&self, finders: Finders, limit: u32) -> Result<Vec<Block>, StoreError> {
        let listed = self
            .reader
            .read(move |connection| blocks::list(connection, finders, limit))
            .await?;
        // The tip is one below the block the template builds.
        let tip = self.chain().map(|chain| i64::from(chain.height) - 1);
        Ok(listed
            .into_iter()
            .map(|block| Block::new(block, tip, self.public_addresses))
            .collect())
    }
}

/// The difficulty a block's hash reached: the difficulty of the target equal to it.
pub fn hash_difficulty(hash: BlockHash) -> f64 {
    target::difficulty(Target::from_le_bytes(hash.to_byte_array()))
}

/// Names each block's finder by its worker name among `members`, as a fleet's list does.
pub fn name_finders(blocks: &mut [Block], members: &[Member]) {
    for block in blocks {
        block.finder_name = members
            .iter()
            .find(|m| block.finder.as_deref() == Some(&m.handle.to_string()))
            .map(|m| m.worker.clone());
    }
}

#[cfg(test)]
mod tests {
    use bitcoin::hashes::Hash;

    use super::*;
    use crate::mining::pool::tests::id;

    fn listed(finder_sats: u64, private: Option<bool>) -> Listed {
        Listed {
            hash: BlockHash::from_byte_array([1; 32]),
            height: 10,
            found_at: 1_798_761_598,
            pool: id("solo"),
            transport: None,
            handle: Some("aaaaaaaaaaaaaaaa".parse().unwrap()),
            status: Status::Submitted,
            finder_sats: Some(Amount::from_sat(finder_sats)),
            pool_sats: None,
            allocated: None,
            vendor: None,
            bits: Some(0x1b00_a7c5),
            hash_rate: Some(1e12),
            pool_hash_rate: None,
            address: Some("bc1qw508d6qejxtdg4y5r3zarvary0c5xw7kv8f3t4".into()),
            private,
        }
    }

    #[test]
    fn names_an_open_fleets_finder_by_its_short_address_where_the_block_paid_it() {
        let short = |block, public| Block::new(block, None, public).finder_short_address;
        assert_eq!(
            short(listed(312_500_000, Some(false)), true).as_deref(),
            Some("bc1qw5…f3t4")
        );
        assert_eq!(
            short(listed(312_500_000, Some(false)), false),
            None,
            "public_addresses off"
        );
        assert_eq!(
            short(listed(312_500_000, Some(true)), true),
            None,
            "a private fleet"
        );
        assert_eq!(
            short(listed(312_500_000, None), true),
            None,
            "its fleet is gone"
        );
        assert_eq!(
            short(listed(0, Some(false)), true),
            None,
            "the block paid the pool alone"
        );
    }

    #[test]
    fn gives_the_hash_difficulty_and_the_network_difficulty() {
        // A hash equal to the difficulty-1 target, 0xffff · 2^208, reached difficulty 1.
        let mut big_endian = [0; 32];
        big_endian[4..6].copy_from_slice(&[0xff, 0xff]);
        big_endian.reverse();
        assert_eq!(hash_difficulty(BlockHash::from_byte_array(big_endian)), 1.0);

        let block = Block::new(listed(312_500_000, Some(false)), None, true);
        assert!((block.network_difficulty.unwrap() - 100_000.0).abs() < 1.0);
        assert_eq!(block.hash_rate, Some(1e12));
    }
}
