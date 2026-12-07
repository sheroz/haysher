//! One block the pool found, as its own page shows it: `GET /api/v1/blocks/{hash}` (API reference section
//! 2.8). Beside its row in the block lists, it gives the node's answer, its confirmations, its header, and its
//! coinbase, decoded from the copy the submitter keeps in `blocks/`.
//!
//! The coinbase's outputs are named by role, never by address: the pool resource names each fee without its
//! address, and the finder's is given only as its row gives it, shortened, where `[portal] public_addresses`
//! allows.

use std::{collections::HashMap, future::Future, path::Path, pin::Pin, str::FromStr, sync::Arc};

use bitcoin::{
    Block as BitcoinBlock, BlockHash, ScriptBuf, Target, consensus, hex::FromHex,
    script::Instruction,
};
use serde::Serialize;

use super::{Portal, blocks::Block};
use crate::{
    config,
    mining::target,
    pool::blocks::{self, Status},
    store::StoreError,
};

/// Whether the primary node has a block after genesis on its chain, asked for a block the pool keeps no record
/// of: under `[retention]` a block's record goes with its fleet, while the block stays in the node's chain.
pub type NodeHas =
    Arc<dyn Fn(BlockHash) -> Pin<Box<dyn Future<Output = bool> + Send>> + Send + Sync>;

/// The outputs a coinbase pays that the pool knows: its pool wallet and its fees.
pub struct Outputs(HashMap<ScriptBuf, Known>);

#[derive(Clone)]
enum Known {
    PoolWallet,
    Fee(String),
}

impl Outputs {
    /// The pool wallet's script and every fee's, global and per pool.
    pub fn new<'a>(
        pool_wallet: &ScriptBuf,
        fees: impl IntoIterator<Item = &'a config::Fee>,
    ) -> Self {
        let mut known = HashMap::new();
        known.insert(pool_wallet.clone(), Known::PoolWallet);
        for fee in fees {
            known
                .entry(fee.address.script_pubkey())
                .or_insert_with(|| Known::Fee(fee.name.clone()));
        }
        Outputs(known)
    }

    /// What an output paying `script` is to the block.
    fn role(&self, script: &ScriptBuf) -> (&'static str, Option<String>) {
        match self.0.get(script) {
            Some(Known::PoolWallet) => ("pool", None),
            Some(Known::Fee(name)) => ("fee", Some(name.clone())),
            None if script.is_op_return() => ("commitment", None),
            None => ("finder", None),
        }
    }
}

/// The block resource.
#[derive(Debug, Serialize)]
pub struct BlockDetail {
    /// Its row, as the block lists give it.
    #[serde(flatten)]
    pub block: Block,
    /// Unix seconds.
    pub found_at: u64,
    /// The pool's hashrate over the 10 minutes up to the find; None until the rollups give it.
    pub pool_hash_rate: Option<f64>,
    /// The node's answer to the block: `accepted`, or its reason; None until it answers.
    pub answer: Option<String>,
    /// Blocks on the active chain from this one to the tip, this one included; None off the chain or without
    /// a template.
    pub confirmations: Option<i64>,
    /// None when the pool's copy of the block cannot be read.
    pub header: Option<Header>,
    pub coinbase: Option<Coinbase>,
}

#[derive(Debug, Serialize)]
pub struct Header {
    pub version: i32,
    pub previous_block_hash: String,
    pub merkle_root: String,
    /// Unix seconds.
    pub time: u32,
    /// The compact target, as 8 hex digits.
    pub bits: String,
    /// The difficulty the bits stand for.
    pub difficulty: f64,
    pub nonce: u32,
}

#[derive(Debug, Serialize)]
pub struct Coinbase {
    /// The text the pool wrote after the height, such as its tag; non-printing bytes are dropped.
    pub tag: String,
    pub outputs: Vec<Output>,
}

#[derive(Debug, Serialize)]
pub struct Output {
    /// `finder`, `pool`, `fee`, or `commitment`, the witness commitment.
    pub role: &'static str,
    /// The fee's name, for a fee.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub name: Option<String>,
    pub sats: u64,
}

impl Portal {
    /// Block `hash`, if the pool found it.
    pub async fn block(&self, hash: BlockHash) -> Result<Option<BlockDetail>, StoreError> {
        let Some(detail) = self
            .reader
            .read(move |connection| blocks::detail(connection, hash))
            .await?
        else {
            return Ok(None);
        };
        // The tip is one below the block the template builds.
        let tip = self.chain().map(|chain| i64::from(chain.height) - 1);
        let height = i64::from(detail.listed.height);
        let confirmations = match (detail.listed.status, tip) {
            (Status::ConfirmedImmature | Status::Mature, Some(tip)) => Some(tip - height + 1),
            _ => None,
        };
        let decoded = read(&self.blocks_dir, hash).await;
        Ok(Some(BlockDetail {
            pool_hash_rate: detail.listed.pool_hash_rate,
            block: Block::new(detail.listed, tip, self.public_addresses),
            found_at: detail.found_at,
            answer: detail.answer,
            confirmations,
            header: decoded.as_ref().map(header),
            coinbase: decoded
                .as_ref()
                .and_then(|block| coinbase(block, &self.outputs)),
        }))
    }
}

impl Portal {
    /// Whether block `hash`, which the pool keeps no record of, is one whose record retention removed: the
    /// node still has it. Always false without `[retention]`.
    pub async fn expired(&self, hash: BlockHash) -> bool {
        match &self.node_has {
            Some(node_has) => node_has(hash).await,
            None => false,
        }
    }
}

/// The submitter's copy of block `hash`, decoded; None, and a warning, when it cannot be read.
async fn read(dir: &Path, hash: BlockHash) -> Option<BitcoinBlock> {
    let path = dir.join(format!("{hash}.hex"));
    let decoded = tokio::fs::read_to_string(&path)
        .await
        .map_err(|e| e.to_string())
        .and_then(|hex| Vec::<u8>::from_hex(hex.trim()).map_err(|e| e.to_string()))
        .and_then(|bytes| {
            consensus::deserialize::<BitcoinBlock>(&bytes).map_err(|e| e.to_string())
        });
    match decoded {
        Ok(block) => Some(block),
        Err(e) => {
            tracing::warn!(%hash, path = %path.display(), "cannot read the block's copy: {e}");
            None
        }
    }
}

fn header(block: &BitcoinBlock) -> Header {
    let header = &block.header;
    Header {
        version: header.version.to_consensus(),
        previous_block_hash: header.prev_blockhash.to_string(),
        merkle_root: header.merkle_root.to_string(),
        time: header.time,
        bits: format!("{:08x}", header.bits.to_consensus()),
        difficulty: target::difficulty(Target::from_compact(header.bits)),
        nonce: header.nonce,
    }
}

fn coinbase(block: &BitcoinBlock, outputs: &Outputs) -> Option<Coinbase> {
    let coinbase = block.txdata.first()?;
    // The scriptSig is the height, then the pool's text, then the extranonce. A height up to 16 is a single
    // opcode, OP_1 to OP_16, and above that a push, so the height is skipped whatever its form.
    let text = match coinbase.input.first()?.script_sig.instructions().nth(1) {
        Some(Ok(Instruction::PushBytes(bytes))) => bytes.as_bytes().to_vec(),
        _ => Vec::new(),
    };
    Some(Coinbase {
        tag: text
            .iter()
            .filter(|byte| byte.is_ascii_graphic() || **byte == b' ')
            .map(|&byte| char::from(byte))
            .collect(),
        outputs: coinbase
            .output
            .iter()
            .map(|output| {
                let (role, name) = outputs.role(&output.script_pubkey);
                Output {
                    role,
                    name,
                    sats: output.value.to_sat(),
                }
            })
            .collect(),
    })
}

/// The block hash a path names, in display order; None for anything else, which reads as not found.
pub fn parse_hash(text: &str) -> Option<BlockHash> {
    (text.len() == 64
        && text
            .bytes()
            .all(|b| b.is_ascii_hexdigit() && !b.is_ascii_uppercase()))
    .then(|| BlockHash::from_str(text).ok())
    .flatten()
}

#[cfg(test)]
mod tests {
    use std::sync::Arc;

    use super::*;
    use crate::{
        config::Config,
        mining::{
            block,
            coinbase::EXTRANONCE_LEN,
            job::{JobCache, Submission},
        },
        node::{BlockTemplate, recorded, template::Template},
        stratum::username::Options,
    };

    #[test]
    fn decodes_a_block_the_pool_assembled_and_names_its_outputs_by_role() {
        let config: Config =
            std::fs::read_to_string(concat!(env!("CARGO_MANIFEST_DIR"), "/config/regtest.toml"))
                .unwrap()
                .parse()
                .unwrap();
        let recorded: BlockTemplate = recorded::result(recorded::REGTEST_GETBLOCKTEMPLATE);
        let pool_wallet = config.addresses.pool_wallet.script_pubkey();
        let jobs = JobCache::new(&config.pools, &pool_wallet, &config.coinbase.tag);
        let finder = bitcoin::Address::from_str("bcrt1qw508d6qejxtdg4y5r3zarvary0c5xw7kygt080")
            .unwrap()
            .assume_checked()
            .script_pubkey();
        // A height up to 16 is an opcode in the scriptSig, above that a push: the tag follows either.
        for height in [5, 16, 17, 300] {
            let mut template = recorded.clone();
            template.height = height;
            let current = Template {
                seq: 1,
                clean: true,
                block: Arc::new(template.clone()),
            };
            let job = jobs.job(
                &current,
                &config.pools[0].id,
                "rig",
                &finder,
                &Options::default(),
            );
            let submission = Submission {
                extranonce: [0; EXTRANONCE_LEN],
                time: job.time,
                nonce: 0,
                version_bits: 0,
            };
            let hex = block::assemble(&job, &submission, 0);
            let decoded: BitcoinBlock =
                consensus::deserialize(&Vec::<u8>::from_hex(&hex).unwrap()).unwrap();

            let header = header(&decoded);
            assert_eq!(header.bits, format!("{:08x}", template.bits.to_consensus()));
            assert_eq!(
                header.previous_block_hash,
                template.previousblockhash.to_string()
            );

            let outputs = Outputs::new(&pool_wallet, config.fees.iter());
            let coinbase = coinbase(&decoded, &outputs).unwrap();
            assert!(
                coinbase.tag.contains(&config.coinbase.tag),
                "{}",
                coinbase.tag
            );
            let roles: Vec<&str> = coinbase.outputs.iter().map(|o| o.role).collect();
            assert_eq!(roles.first(), Some(&"finder"), "{roles:?}");
            assert!(roles.contains(&"commitment"), "{roles:?}");
            let paid: u64 = coinbase.outputs.iter().map(|o| o.sats).sum();
            assert_eq!(paid, template.coinbasevalue);
        }
    }

    #[test]
    fn a_hash_is_64_lower_case_hex_digits() {
        let hash = "0f9188f13cb7b2c71f2a335e3a4fc328bf5beb436012afca590b1a11466e2206";
        assert_eq!(parse_hash(hash).unwrap().to_string(), hash);
        assert!(parse_hash(&hash.to_uppercase()).is_none());
        assert!(parse_hash(&hash[1..]).is_none());
        assert!(parse_hash("g".repeat(64).as_str()).is_none());
    }
}
