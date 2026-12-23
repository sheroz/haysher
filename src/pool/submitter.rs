//! The submitter: a found block reaches every node of the fleet at once, its hex is written to disk while
//! submission proceeds, and it is recorded once, at the first success. A block no node answered is
//! resubmitted until one does, from disk after a restart.

use std::{
    io::Write,
    path::{Path, PathBuf},
    sync::Arc,
    time::{Duration, Instant, SystemTime},
};

use bitcoin::{Amount, BlockHash};
use tokio::sync::{Notify, mpsc, watch};

use super::{
    blocks::{self, FoundBlock},
    ledger::{self, Stage},
    pplns,
};
use crate::{
    log::Lasting,
    metrics,
    node::{
        NodeClient, NodeError,
        fleet::{Member, Standing, Status},
    },
    store::{Store, backup},
    task,
    telemetry::{self, round::Round},
};

/// How often unanswered blocks are resubmitted while any remain.
const RETRY: Duration = Duration::from_secs(1);

/// The node's answer to a submission, as the submitter reads it.
#[derive(Debug, PartialEq, Eq)]
enum Answer {
    /// Accepted, or already known: null, duplicate, and inconclusive are all success.
    Success(String),
    /// A genuine reject.
    Reject(String),
}

impl Answer {
    fn text(&self) -> &str {
        match self {
            Answer::Success(text) | Answer::Reject(text) => text,
        }
    }
}

/// Reads a submitblock outcome. An error that is not an answer, such as a refused connection or a timeout,
/// is returned as it is: the block is resubmitted.
fn read(outcome: Result<Option<String>, NodeError>) -> Result<Answer, NodeError> {
    match outcome {
        Ok(None) => Ok(Answer::Success("accepted".into())),
        Ok(Some(reason))
            if matches!(
                reason.as_str(),
                "duplicate" | "inconclusive" | "duplicate-inconclusive"
            ) =>
        {
            Ok(Answer::Success(reason))
        }
        Ok(Some(reason)) => Ok(Answer::Reject(reason)),
        Err(NodeError::Rpc { code, message, .. }) => {
            Ok(Answer::Reject(format!("RPC error {code}: {message}")))
        }
        Err(e) => Err(e),
    }
}

/// One node's answer to a submission, as it arrives: the node, its outcome, and how long it took.
type Answered = (usize, Result<Option<String>, NodeError>, Duration);

/// Starts the submitter, sending each block to every node of `nodes` that `status` does not show
/// quarantined, and writing its hex to `dir`. Each answer recorded notifies `answered`, and each block a node
/// accepted starts the next `round`. It runs while any sender of the returned channel is alive.
pub fn spawn<N: NodeClient>(
    nodes: Arc<[Member<N>]>,
    status: watch::Receiver<Status>,
    store: Store,
    dir: PathBuf,
    answered: Arc<Notify>,
    round: Arc<Round>,
) -> mpsc::UnboundedSender<FoundBlock> {
    let (sender, receiver) = mpsc::unbounded_channel();
    let submitter = Submitter {
        nodes,
        status,
        store,
        dir,
        answered,
        round,
        pending: Vec::new(),
        failing: Lasting::default(),
    };
    task::spawn("block submitter", submitter.run(receiver));
    sender
}

struct Submitter<N> {
    nodes: Arc<[Member<N>]>,
    status: watch::Receiver<Status>,
    store: Store,
    dir: PathBuf,
    answered: Arc<Notify>,
    round: Arc<Round>,
    /// Blocks awaiting an answer, oldest first.
    pending: Vec<Pending>,
    /// The resubmissions that fail, for the log.
    failing: Lasting,
}

struct Pending {
    hash: BlockHash,
    hex: Arc<str>,
    /// When it was found.
    since: tokio::time::Instant,
    /// How many times it was sent.
    attempts: u64,
}

/// What a submission came to.
enum Outcome {
    Answered(Answer),
    /// None of this many nodes answered; with 0, every node was quarantined, and none was asked.
    Unanswered(usize),
}

impl<N: NodeClient> Submitter<N> {
    async fn run(mut self, mut found: mpsc::UnboundedReceiver<FoundBlock>) {
        self.load_unanswered().await;
        let mut retry = tokio::time::interval(RETRY);
        retry.set_missed_tick_behavior(tokio::time::MissedTickBehavior::Delay);
        loop {
            tokio::select! {
                block = found.recv() => match block {
                    Some(block) => self.submit(block).await,
                    None => return,
                },
                _ = retry.tick(), if !self.pending.is_empty() => self.resubmit().await,
            }
        }
    }

    async fn submit(&mut self, block: FoundBlock) {
        tracing::info!(hash = %block.hash, height = block.height, pool = %block.pool, "submitting block");
        let hex: Arc<str> = block.hex.as_str().into();
        let start = Instant::now();
        // In flight to every node before the block is written and recorded.
        let since = tokio::time::Instant::now();
        let (asked, answers) = self.fan_out(&hex);
        self.persist(&block).await;
        match self.settle(block.hash, asked, answers, false).await {
            Outcome::Answered(answer) => {
                if matches!(answer, Answer::Success(_)) {
                    metrics::block_submitted(start.elapsed().as_secs_f64());
                }
                self.record(block.hash, answer).await;
            }
            Outcome::Unanswered(asked) => {
                let pending = Pending {
                    hash: block.hash,
                    hex,
                    since,
                    attempts: 1,
                };
                // Each block's first failure is logged, whatever the pace of the lines after it.
                self.failing.failed(tokio::time::Instant::now().into_std());
                log_unanswered(&pending, asked, self.pending.len() + 1);
                self.pending.push(pending);
                metrics::set_blocks_unanswered(self.pending.len());
            }
        }
    }

    /// Sends `hex` to every node not quarantined, each call in a task of its own, and returns how many that is
    /// and their answers as they arrive.
    fn fan_out(&self, hex: &Arc<str>) -> (usize, mpsc::UnboundedReceiver<Answered>) {
        let quarantined: Vec<bool> = self
            .status
            .borrow()
            .nodes
            .iter()
            .map(|node| node.standing == Standing::Quarantined)
            .collect();
        let (sender, receiver) = mpsc::unbounded_channel();
        let mut asked = 0;
        for (i, member) in self.nodes.iter().enumerate() {
            if quarantined.get(i) == Some(&true) {
                continue;
            }
            asked += 1;
            let (client, hex, sender) = (member.client.clone(), hex.clone(), sender.clone());
            tokio::spawn(async move {
                let start = Instant::now();
                let outcome = client.submitblock(&hex).await;
                let _ = sender.send((i, outcome, start.elapsed()));
            });
        }
        (asked, receiver)
    }

    /// Reads the answers of the `asked` nodes as they arrive, and returns at the first success, leaving the rest
    /// to be logged as they come. Without one, waits for every node: a reject if any rejected.
    async fn settle(
        &self,
        hash: BlockHash,
        asked: usize,
        mut answers: mpsc::UnboundedReceiver<Answered>,
        resubmission: bool,
    ) -> Outcome {
        let mut reject = None;
        while let Some((i, outcome, latency)) = answers.recv().await {
            let answer = read(outcome);
            log_answer(&self.nodes[i].name, hash, &answer, latency, resubmission);
            match answer {
                Ok(Answer::Success(result)) => {
                    let nodes = self.nodes.clone();
                    tokio::spawn(async move {
                        while let Some((i, outcome, latency)) = answers.recv().await {
                            log_answer(&nodes[i].name, hash, &read(outcome), latency, resubmission);
                        }
                    });
                    return Outcome::Answered(Answer::Success(result));
                }
                Ok(Answer::Reject(reason)) => {
                    reject.get_or_insert(reason);
                }
                Err(_) => {}
            }
        }
        match reject {
            Some(reason) => Outcome::Answered(Answer::Reject(reason)),
            None => Outcome::Unanswered(asked),
        }
    }

    /// Writes the block's hex to disk and records it, each failure logged: neither holds up submission.
    async fn persist(&self, block: &FoundBlock) {
        let path = self.path(block.hash);
        let hex = block.hex.clone();
        let write = tokio::task::spawn_blocking(move || write_atomically(&path, &hex));
        let found_at = SystemTime::now()
            .duration_since(SystemTime::UNIX_EPOCH)
            .map_or(0, |d| d.as_secs());
        // The row needs only the header, whose bits it keeps, not the whole block.
        let row = FoundBlock {
            hex: block.hex.get(..160).unwrap_or_default().to_owned(),
            ..block.clone()
        };
        let record = self
            .store
            .commit(move |t| blocks::insert(t, &row, found_at));
        let (written, recorded) = tokio::join!(write, record);
        match written {
            Ok(Ok(())) => {}
            Ok(Err(e)) => tracing::error!(hash = %block.hash, "cannot write the block's hex: {e}"),
            Err(e) => tracing::error!(hash = %block.hash, "cannot write the block's hex: {e}"),
        }
        if let Err(e) = recorded {
            tracing::error!(hash = %block.hash, "cannot record the block: {e}");
            return;
        }
        // A block with a pool output whose solution share was journaled first is allocated now, in a commit
        // of its own, so a failure here never costs the block's record.
        if block.pool_sats > Amount::ZERO {
            match pplns::allocate_recorded(&self.store).await {
                Ok(allocated) if allocated > 0 => backup::now(),
                Ok(_) => {}
                Err(e) => tracing::error!(hash = %block.hash, "cannot allocate the block: {e}"),
            }
        }
    }

    /// Resubmits the unanswered blocks, stopping at the first that is still unanswered.
    async fn resubmit(&mut self) {
        let mut queue = std::mem::take(&mut self.pending).into_iter();
        while let Some(mut pending) = queue.next() {
            let (asked, answers) = self.fan_out(&pending.hex);
            pending.attempts += 1;
            match self.settle(pending.hash, asked, answers, true).await {
                Outcome::Answered(answer) => {
                    tracing::info!(
                        hash = %pending.hash,
                        answer = answer.text(),
                        age_secs = pending.since.elapsed().as_secs(),
                        attempts = pending.attempts,
                        "block resubmitted"
                    );
                    self.record(pending.hash, answer).await;
                    metrics::set_blocks_unanswered(queue.len());
                }
                Outcome::Unanswered(asked) => {
                    if self
                        .failing
                        .failed(tokio::time::Instant::now().into_std())
                        .is_some()
                    {
                        log_unanswered(&pending, asked, queue.len() + 1);
                    }
                    self.pending.push(pending);
                    self.pending.extend(queue);
                    return;
                }
            }
        }
    }

    async fn record(&self, hash: BlockHash, answer: Answer) {
        // Each node's answer is logged as it arrives, a reject as critical.
        let (result, rejected) = match answer {
            Answer::Success(result) => (result, false),
            Answer::Reject(reason) => {
                tracing::error!(%hash, %reason, "every node that answered rejected the block");
                (reason, true)
            }
        };
        // A refused block's allocations, if it has any yet, are reversed with the refusal.
        let text = result.clone();
        let recorded = self
            .store
            .commit(move |t| {
                blocks::record_answer(t, hash, &text, rejected)?;
                let settled = rejected
                    .then(|| ledger::settle(t, hash, Stage::Void))
                    .transpose()?;
                Ok((settled, blocks::placed(t, hash)?))
            })
            .await;
        match recorded {
            Ok((Some(settled), _)) => settled.log(hash, Stage::Void),
            Ok((None, placed)) => {
                tracing::info!(%hash, %result, "block recorded as found");
                // The next round starts once the answer is recorded, so the solution share, accepted before it,
                // stays in the round it ends.
                if let Some((height, found_at)) = placed {
                    self.round.found(height, found_at);
                }
            }
            Err(e) => tracing::error!(%hash, %result, "cannot record the node's answer: {e}"),
        }
        self.answered.notify_one();
    }

    /// Queues the blocks a previous run left unanswered, read back from their hex on disk.
    async fn load_unanswered(&mut self) {
        let found = match self.store.commit(blocks::unanswered).await {
            Ok(found) => found,
            Err(e) => {
                tracing::error!("cannot read unanswered blocks: {e}");
                return;
            }
        };
        let (now, unix) = (
            tokio::time::Instant::now(),
            telemetry::unix(SystemTime::now()),
        );
        for (hash, found_at) in found {
            let path = self.path(hash);
            match std::fs::read_to_string(&path) {
                Ok(hex) => {
                    let age = Duration::from_secs(unix.saturating_sub(found_at));
                    self.pending.push(Pending {
                        hash,
                        hex: hex.into(),
                        since: now.checked_sub(age).unwrap_or(now),
                        attempts: 0,
                    });
                }
                Err(e) => tracing::error!(
                    %hash,
                    path = %path.display(),
                    "cannot resubmit an unanswered block: {e}"
                ),
            }
        }
        metrics::set_blocks_unanswered(self.pending.len());
        if !self.pending.is_empty() {
            tracing::info!(
                count = self.pending.len(),
                "resubmitting blocks the node never answered"
            );
        }
    }

    fn path(&self, hash: BlockHash) -> PathBuf {
        self.dir.join(format!("{hash}.hex"))
    }
}

/// Logs that no node answered for `pending`, one of `waiting` blocks. None of the `asked` nodes has it, so it is
/// worth nothing until one does, and another miner's block may take its place meanwhile.
fn log_unanswered(pending: &Pending, asked: usize, waiting: usize) {
    let hash = pending.hash;
    let age_secs = pending.since.elapsed().as_secs();
    let attempts = pending.attempts;
    if asked == 0 {
        tracing::error!(
            %hash,
            age_secs,
            attempts,
            waiting,
            "block submission unanswered: no node could be asked, as every one is quarantined; retrying"
        );
    } else {
        tracing::error!(
            %hash,
            age_secs,
            attempts,
            waiting,
            nodes = asked,
            "block submission unanswered by every node; resubmitting until one answers"
        );
    }
}

/// Logs one node's answer and times it. A genuine reject is a critical incident, whatever the others answer.
fn log_answer(
    node: &str,
    hash: BlockHash,
    answer: &Result<Answer, NodeError>,
    latency: Duration,
    resubmission: bool,
) {
    let latency_ms = latency.as_secs_f64() * 1000.0;
    let label = match answer {
        Ok(Answer::Success(result)) => {
            tracing::info!(%hash, node, %result, latency_ms, "node answered the block");
            "success"
        }
        Ok(Answer::Reject(reason)) => {
            tracing::error!(
                %hash,
                node,
                %reason,
                latency_ms,
                "CRITICAL: a node rejected a block the pool found"
            );
            "reject"
        }
        Err(e) if resubmission => {
            tracing::debug!(%hash, node, latency_ms, "node did not answer the block: {e}");
            "unanswered"
        }
        Err(e) => {
            tracing::warn!(%hash, node, latency_ms, "node did not answer the block: {e}");
            "unanswered"
        }
    };
    metrics::node_submission(node, label, latency.as_secs_f64());
}

/// Writes through a temporary file, so a crash never leaves a partial block for resubmission to read, and
/// syncs the file and then its directory, so the block survives a power loss as its synced row does.
fn write_atomically(path: &Path, contents: &str) -> std::io::Result<()> {
    let temporary = path.with_extension("hex.partial");
    let mut file = std::fs::File::create(&temporary)?;
    file.write_all(contents.as_bytes())?;
    file.sync_all()?;
    std::fs::rename(&temporary, path)?;
    std::fs::File::open(path.parent().unwrap_or(Path::new(".")))?.sync_all()
}

#[cfg(test)]
mod tests {
    use bitcoin::{Amount, hashes::Hash};
    use rusqlite::OptionalExtension;
    use tracing::Level;

    use super::*;
    use crate::{
        log::testing::{Captured, capture},
        mining::pool::tests::id,
        node::{
            fake::{FakeNode, hung},
            fleet::NodeStatus,
        },
        store::DATABASE,
        stratum::Transport,
    };

    struct Harness {
        /// The primary.
        node: Arc<FakeNode>,
        /// The secondaries.
        others: Vec<Arc<FakeNode>>,
        status: watch::Sender<Status>,
        store: Store,
        dir: PathBuf,
        answered: Arc<Notify>,
        round: Arc<Round>,
    }

    impl Harness {
        fn new(name: &str) -> Self {
            Harness::fleet(name, 1)
        }

        /// A harness of `n` nodes, every one fit.
        fn fleet(name: &str, n: usize) -> Self {
            let dir = std::env::temp_dir()
                .join(format!("haysher-submitter-{}-{name}", std::process::id()));
            let _ = std::fs::remove_dir_all(&dir);
            std::fs::create_dir_all(&dir).unwrap();
            let fit = NodeStatus {
                standing: Standing::Fit,
                height: None,
                lag: 0,
                latency: None,
            };
            Harness {
                node: Arc::new(FakeNode::regtest()),
                others: (1..n).map(|_| Arc::new(FakeNode::regtest())).collect(),
                status: watch::Sender::new(Status {
                    nodes: vec![fit; n],
                    source: Some(0),
                }),
                store: Store::open(&dir.join(DATABASE)).unwrap(),
                dir,
                answered: Arc::new(Notify::new()),
                round: Arc::new(Round::new()),
            }
        }

        fn spawn(&self) -> mpsc::UnboundedSender<FoundBlock> {
            let nodes: Vec<_> = std::iter::once(&self.node)
                .chain(&self.others)
                .enumerate()
                .map(|(i, node)| Member {
                    name: format!("node{i}"),
                    client: node.clone(),
                })
                .collect();
            spawn(
                nodes.into(),
                self.status.subscribe(),
                self.store.clone(),
                self.dir.clone(),
                self.answered.clone(),
                self.round.clone(),
            )
        }

        async fn answered(&self) {
            tokio::time::timeout(Duration::from_secs(10), self.answered.notified())
                .await
                .expect("no answer recorded within 10s");
        }

        /// The block's status and result, once it is recorded.
        async fn row(&self, hash: BlockHash) -> (String, Option<String>) {
            loop {
                let row = self
                    .store
                    .commit(move |t| {
                        t.query_row(
                            "SELECT status, result FROM blocks WHERE hash = ?1",
                            [hash.to_string()],
                            |row| Ok((row.get(0)?, row.get(1)?)),
                        )
                        .optional()
                    })
                    .await
                    .unwrap();
                if let Some(row) = row {
                    return row;
                }
                tokio::task::yield_now().await;
            }
        }
    }

    fn block(n: u8) -> FoundBlock {
        FoundBlock {
            hash: BlockHash::from_byte_array([n; 32]),
            height: 1,
            pool: id("solo"),
            worker: "rig".into(),
            transport: Transport::V1,
            handle: "aaaaaaaaaaaaaaaa".parse().unwrap(),
            finder_sats: Amount::ZERO,
            pool_sats: Amount::ZERO,
            hex: format!("{n:02x}").repeat(100),
        }
    }

    #[test]
    fn reads_answers_as_b5_does() {
        let success = |s: &str| Ok(Answer::Success(s.into()));
        assert_eq!(read(Ok(None)), success("accepted"));
        for answer in ["duplicate", "inconclusive", "duplicate-inconclusive"] {
            assert_eq!(read(Ok(Some(answer.into()))), success(answer));
        }
        for answer in ["high-hash", "time-too-new", "duplicate-invalid", "rejected"] {
            assert_eq!(
                read(Ok(Some(answer.into()))),
                Ok(Answer::Reject(answer.into()))
            );
        }
        let decode = NodeError::Rpc {
            method: "submitblock",
            code: -22,
            message: "Block decode failed".into(),
        };
        assert!(matches!(read(Err(decode)), Ok(Answer::Reject(_))));
        let refused = NodeError::Refused("down".into());
        assert_eq!(read(Err(refused.clone())), Err(refused));
        assert_eq!(read(Err(hung(10))), Err(hung(10)));
    }

    #[tokio::test]
    async fn submits_writes_and_records_a_found_block() {
        let harness = Harness::new("found");
        let blocks = harness.spawn();
        let found = block(1);
        blocks.send(found.clone()).unwrap();
        harness.answered().await;

        assert_eq!(harness.node.submitted(), std::slice::from_ref(&found.hex));
        assert_eq!(
            std::fs::read_to_string(harness.dir.join(format!("{}.hex", found.hash))).unwrap(),
            found.hex
        );
        assert_eq!(
            harness.row(found.hash).await,
            ("submitted".into(), Some("accepted".into()))
        );
    }

    #[tokio::test]
    async fn a_duplicate_is_success_and_a_genuine_reject_is_marked() {
        let harness = Harness::new("answers");
        let blocks = harness.spawn();
        harness.node.set_submit_answer(Some("duplicate"));
        blocks.send(block(1)).unwrap();
        harness.answered().await;
        assert_eq!(
            harness.row(block(1).hash).await,
            ("submitted".into(), Some("duplicate".into()))
        );
        assert_eq!(
            harness.round.start().height,
            Some(1),
            "a block a node accepted starts the next round"
        );

        harness.node.set_submit_answer(Some("time-too-new"));
        blocks
            .send(FoundBlock {
                height: 2,
                ..block(2)
            })
            .unwrap();
        harness.answered().await;
        assert_eq!(
            harness.row(block(2).hash).await,
            ("rejected".into(), Some("time-too-new".into()))
        );
        assert_eq!(
            harness.round.start().height,
            Some(1),
            "a refused block starts nothing"
        );
    }

    #[tokio::test]
    async fn an_answer_whose_commit_fails_is_an_error_and_not_logged_as_recorded() {
        let log = capture();
        let harness = Harness::new("uncommitted");
        harness.store.refuse_commits("UPDATE ON blocks").await;
        let blocks = harness.spawn();
        blocks.send(block(1)).unwrap();
        harness.answered().await;
        let failed = log.lines(Level::ERROR, "cannot record the node's answer");
        assert_eq!(failed.len(), 1);
        assert!(failed[0].contains("result=accepted"), "{failed:?}");
        assert!(!log.text().contains("block recorded as found"));
    }

    #[tokio::test]
    async fn resubmits_an_unanswered_block_when_the_node_returns() {
        let harness = Harness::new("resubmit");
        let blocks = harness.spawn();
        harness.node.set_failure(Some(hung(10)));
        blocks.send(block(1)).unwrap();
        // Recorded, with its hex on disk, while the node does not answer.
        assert_eq!(harness.row(block(1).hash).await, ("submitted".into(), None));
        let path = harness.dir.join(format!("{}.hex", block(1).hash));
        while !path.exists() {
            tokio::task::yield_now().await;
        }

        harness.node.set_failure(None);
        harness.answered().await;
        assert_eq!(harness.node.submitted(), [block(1).hex]);
        assert_eq!(
            harness.row(block(1).hash).await,
            ("submitted".into(), Some("accepted".into()))
        );
    }

    #[tokio::test]
    async fn resubmits_what_a_previous_run_left_unanswered() {
        // A previous run recorded the block and wrote its hex, but never heard back.
        let harness = Harness::new("restart");
        let found = block(1);
        std::fs::write(harness.dir.join(format!("{}.hex", found.hash)), &found.hex).unwrap();
        let row = found.clone();
        harness
            .store
            .commit(move |t| blocks::insert(t, &row, 0))
            .await
            .unwrap();

        // The block reached the node after all, so this run's resubmission is a duplicate.
        harness.node.set_submit_answer(Some("duplicate"));
        let _blocks = harness.spawn();
        harness.answered().await;
        assert_eq!(harness.node.submitted(), [found.hex]);
        assert_eq!(
            harness.row(found.hash).await,
            ("submitted".into(), Some("duplicate".into()))
        );
    }

    /// The block's status and result once its answer is recorded.
    async fn answer(harness: &Harness, hash: BlockHash) -> (String, Option<String>) {
        tokio::time::timeout(Duration::from_secs(10), async {
            loop {
                let row = harness.row(hash).await;
                if row.1.is_some() {
                    return row;
                }
                tokio::time::sleep(Duration::from_millis(10)).await;
            }
        })
        .await
        .expect("no answer recorded within 10s")
    }

    #[tokio::test]
    async fn a_hung_node_delays_neither_the_others_nor_the_record() {
        let harness = Harness::fleet("hung", 3);
        harness.others[0].set_submit_hang(Some(Duration::from_secs(5)));
        let blocks = harness.spawn();
        let start = Instant::now();
        blocks.send(block(1)).unwrap();
        assert_eq!(
            answer(&harness, block(1).hash).await,
            ("submitted".into(), Some("accepted".into()))
        );
        assert!(
            start.elapsed() < Duration::from_secs(2),
            "{:?}",
            start.elapsed()
        );
        assert_eq!(harness.node.submitted(), [block(1).hex]);
        assert_eq!(harness.others[1].submitted(), [block(1).hex]);
    }

    #[tokio::test]
    async fn success_on_one_node_is_recorded_once_whatever_the_others_answer() {
        let harness = Harness::fleet("mixed", 3);
        harness.node.set_submit_answer(Some("duplicate"));
        harness.others[0].set_submit_answer(Some("high-hash"));
        let blocks = harness.spawn();
        blocks.send(block(1)).unwrap();
        let (status, result) = answer(&harness, block(1).hash).await;
        assert_eq!(
            status, "submitted",
            "a reject on one node leaves the block found"
        );
        assert!(
            matches!(result.as_deref(), Some("duplicate" | "accepted")),
            "{result:?}"
        );
        let rows = harness
            .store
            .commit(|t| {
                t.query_row("SELECT COUNT(*) FROM blocks", [], |row| {
                    row.get::<_, i64>(0)
                })
            })
            .await
            .unwrap();
        assert_eq!(rows, 1);
    }

    #[tokio::test]
    async fn a_block_every_answering_node_rejects_is_rejected() {
        let harness = Harness::fleet("rejected", 3);
        harness.node.set_submit_answer(Some("bad-txns"));
        harness.others[0].set_submit_answer(Some("bad-txns"));
        harness.others[1].set_failure(Some(NodeError::Refused("down".into())));
        let blocks = harness.spawn();
        blocks.send(block(1)).unwrap();
        assert_eq!(
            answer(&harness, block(1).hash).await,
            ("rejected".into(), Some("bad-txns".into()))
        );
    }

    #[tokio::test]
    async fn a_block_no_node_answers_is_resubmitted_to_every_node() {
        let harness = Harness::fleet("unanswered", 2);
        for node in [&harness.node, &harness.others[0]] {
            node.set_failure(Some(NodeError::Refused("down".into())));
        }
        let blocks = harness.spawn();
        blocks.send(block(1)).unwrap();
        assert_eq!(harness.row(block(1).hash).await, ("submitted".into(), None));

        harness.others[0].set_failure(None);
        assert_eq!(
            answer(&harness, block(1).hash).await,
            ("submitted".into(), Some("accepted".into()))
        );
        assert_eq!(harness.others[0].submitted(), [block(1).hex]);
    }

    const UNANSWERED: &str = "block submission unanswered";

    /// Waits for a line without letting the paused clock run ahead of the store's thread.
    async fn logged(log: &Captured, text: &str) {
        while log.lines(Level::INFO, text).is_empty() {
            tokio::task::yield_now().await;
        }
    }

    #[tokio::test(start_paused = true)]
    async fn an_unanswered_block_is_an_error_repeated_once_a_minute_until_a_node_answers() {
        let log = capture();
        let harness = Harness::new("repeats");
        harness
            .node
            .set_failure(Some(NodeError::Refused("down".into())));
        let blocks = harness.spawn();
        for n in [1, 2] {
            blocks.send(block(n)).unwrap();
        }
        while log.lines(Level::ERROR, UNANSWERED).len() < 2 {
            tokio::task::yield_now().await;
        }
        let first = &log.lines(Level::ERROR, UNANSWERED)[0];
        let hash = block(1).hash;
        assert!(
            first.contains(&format!(
                "hash={hash} age_secs=0 attempts=1 waiting=1 nodes=1"
            )),
            "{first}"
        );
        assert!(!log.text().contains("CRITICAL"));

        tokio::time::sleep(Duration::from_millis(150_500)).await;
        let lines = log.lines(Level::ERROR, UNANSWERED);
        assert_eq!(
            lines.len(),
            4,
            "one for each block, then two repeats: {lines:?}"
        );
        for (line, minute) in lines[2..].iter().zip([1, 2]) {
            assert!(line.contains(&format!("hash={hash}")), "the oldest: {line}");
            assert!(line.contains("waiting=2"), "{line}");
            assert!(
                line.contains(&format!("age_secs={}", 60 * minute)),
                "{line}"
            );
        }

        harness.node.set_submit_answer(Some("duplicate"));
        harness.node.set_failure(None);
        tokio::time::sleep(Duration::from_secs(1)).await;
        logged(&log, "block resubmitted").await;
        let back = &log.lines(Level::INFO, "block resubmitted")[0];
        assert!(
            back.contains(&format!("hash={hash} answer=\"duplicate\"")),
            "{back}"
        );
    }

    #[tokio::test(start_paused = true)]
    async fn a_block_no_node_could_be_asked_about_says_so() {
        let log = capture();
        let harness = Harness::fleet("nobody", 2);
        harness.status.send_modify(|status| {
            for node in &mut status.nodes {
                node.standing = Standing::Quarantined;
            }
        });
        let blocks = harness.spawn();
        blocks.send(block(1)).unwrap();
        logged(&log, UNANSWERED).await;
        let [line] = &log.lines(Level::ERROR, UNANSWERED)[..] else {
            panic!("{}", log.text());
        };
        assert!(line.contains("no node could be asked"), "{line}");
        assert!(harness.node.submitted().is_empty());
    }

    #[tokio::test(start_paused = true)]
    async fn a_block_left_by_an_earlier_run_is_as_old_as_its_find() {
        let log = capture();
        let harness = Harness::new("age");
        harness
            .node
            .set_failure(Some(NodeError::Refused("down".into())));
        let (found, lost) = (block(1), block(2));
        std::fs::write(harness.dir.join(format!("{}.hex", found.hash)), &found.hex).unwrap();
        let at = telemetry::unix(SystemTime::now()) - 7_200;
        for row in [found, lost.clone()] {
            let insert = harness.store.commit(move |t| blocks::insert(t, &row, at));
            insert.await.unwrap();
        }
        let _blocks = harness.spawn();
        logged(&log, UNANSWERED).await;
        let line = &log.lines(Level::ERROR, UNANSWERED)[0];
        let age: u64 = line.split("age_secs=").nth(1).unwrap()[..4]
            .parse()
            .unwrap();
        assert!((7_200..7_210).contains(&age), "{line}");
        // The one whose hex is gone is named with the file that is missing.
        let gone = &log.lines(Level::ERROR, "cannot resubmit an unanswered block")[0];
        assert!(gone.contains(&format!("{}.hex", lost.hash)), "{gone}");
    }

    #[tokio::test]
    async fn a_quarantined_node_gets_nothing() {
        let harness = Harness::fleet("quarantine", 2);
        harness
            .status
            .send_modify(|status| status.nodes[1].standing = Standing::Quarantined);
        let blocks = harness.spawn();
        blocks.send(block(1)).unwrap();
        answer(&harness, block(1).hash).await;
        assert_eq!(harness.node.submitted(), [block(1).hex]);
        assert!(harness.others[0].submitted().is_empty());
    }
}
