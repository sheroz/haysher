//! Block 1 of a fixed-target test chain. Every such chain starts from regtest's genesis, so block 1 is what
//! tells one chain, or one start of it after a reset, from another.

use std::sync::Arc;

use bitcoin::BlockHash;
use tokio::sync::watch;

use super::{NodeClient, NodeError, template::Work};

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct FirstBlock {
    pub hash: BlockHash,
    /// Its header's timestamp, in Unix seconds.
    pub time: u32,
}

/// Starts the task that keeps block 1 of `node`'s active chain, read again at each new tip the work shows, so
/// a block 1 replaced in a reorganization is followed. A failed read waits for the next tip. It runs while any
/// receiver is alive.
pub fn spawn<N: NodeClient>(
    node: Arc<N>,
    mut work: watch::Receiver<Work>,
) -> watch::Receiver<Option<FirstBlock>> {
    let (sender, receiver) = watch::channel(None);
    tokio::spawn(async move {
        let mut read_at: Option<BlockHash> = None;
        loop {
            // A template for block 2 or later builds on a chain that has a block 1.
            let tip = match &*work.borrow_and_update() {
                Work::Template(template) if template.block.height >= 2 => {
                    Some(template.block.previousblockhash)
                }
                _ => None,
            };
            if let Some(tip) = tip.filter(|&tip| read_at != Some(tip)) {
                match read(&*node).await {
                    Ok(first) => {
                        read_at = Some(tip);
                        sender.send_if_modified(|current| {
                            let changed = *current != first;
                            *current = first;
                            changed
                        });
                    }
                    Err(e) => tracing::debug!(error = %e, "block 1 not read"),
                }
            }
            tokio::select! {
                changed = work.changed() => {
                    if changed.is_err() {
                        return;
                    }
                }
                () = sender.closed() => return,
            }
        }
    });
    receiver
}

async fn read(node: &impl NodeClient) -> Result<Option<FirstBlock>, NodeError> {
    let Some(hash) = node.getblockhash(1).await? else {
        return Ok(None);
    };
    Ok(node.getblockheader(hash).await?.map(|header| FirstBlock {
        hash,
        time: header.time,
    }))
}

#[cfg(test)]
mod tests {
    use std::time::Duration;

    use bitcoin::hashes::Hash;

    use super::*;
    use crate::node::{BlockHeaderInfo, fake::FakeNode, template::Template};

    fn template(height: u32, tip: u8) -> Work {
        let mut block = FakeNode::regtest().template();
        block.height = height;
        block.previousblockhash = BlockHash::from_byte_array([tip; 32]);
        Work::Template(Arc::new(Template {
            seq: u64::from(tip),
            clean: true,
            block: Arc::new(block),
        }))
    }

    fn first_block(node: &FakeNode, byte: u8, time: u32) -> FirstBlock {
        let hash = BlockHash::from_byte_array([byte; 32]);
        node.set_block_hash(1, Some(hash));
        node.set_header(
            hash,
            Some(BlockHeaderInfo {
                height: 1,
                confirmations: 1,
                chainwork: bitcoin::Work::from_be_bytes([0; 32]),
                time,
            }),
        );
        FirstBlock { hash, time }
    }

    async fn next(first: &mut watch::Receiver<Option<FirstBlock>>) -> Option<FirstBlock> {
        tokio::time::timeout(Duration::from_secs(5), first.changed())
            .await
            .expect("block 1 changed")
            .unwrap();
        *first.borrow_and_update()
    }

    #[tokio::test]
    async fn follows_block_1_from_tip_to_tip() {
        let node = Arc::new(FakeNode::regtest());
        let (work, receiver) = watch::channel(template(1, 1));
        let mut first = spawn(node.clone(), receiver);
        assert_eq!(*first.borrow(), None, "no block 1 below height 2");

        let one = first_block(&node, 0xa1, 1_700_000_000);
        work.send_replace(template(2, 2));
        assert_eq!(next(&mut first).await, Some(one));

        // A reorganization that replaces block 1 shows at the next tip.
        let other = first_block(&node, 0xb1, 1_700_000_050);
        work.send_replace(template(3, 3));
        assert_eq!(next(&mut first).await, Some(other));
    }
}
