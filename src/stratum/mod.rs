//! The Stratum front-ends and what they share: one context, one username parser, and one share check, so V1
//! and V2 are wire-format adapters over the same core.

pub mod admission;
pub mod username;
pub mod v1;
pub mod v2;

use std::{
    collections::HashSet,
    fmt,
    net::SocketAddr,
    sync::Arc,
    time::{Duration, Instant, SystemTime},
};

use bitcoin::{Amount, BlockHash, ScriptBuf, Target, hashes::Hash};
use tokio::{
    net::{TcpListener, TcpStream},
    sync::{mpsc, watch},
};

use self::username::Username;
use crate::{
    config,
    geo::{Country, Geo},
    log::Lasting,
    metrics,
    mining::{
        block,
        extranonce::ExtranonceAllocator,
        job::{Job, JobCache, Submission},
        pool::{Pool, PoolId},
        share::{self, Checked},
        target,
    },
    node::template::Work,
    pool::{
        blocks::FoundBlock,
        journal::{self, Entry, Journal},
    },
    telemetry::{
        self, Choices, Link, Listing, Reject, Telemetry,
        fleet::{self, Fleets, Member},
        handle::{Handle, HandleKey},
    },
};

/// How long a connection may be silent both ways before TCP probes the miner, how often it probes, and how many
/// probes may go unanswered: a miner that vanished without closing, such as a device that lost power or
/// restarted, is closed about 90 seconds after its last traffic. Without it, a pool that sends no new work
/// for a while, such as a test chain with no blocks coming, would hold the connection, and its admission slot,
/// until it next wrote to it.
const KEEPALIVE_IDLE: Duration = Duration::from_secs(60);
const KEEPALIVE_INTERVAL: Duration = Duration::from_secs(10);
const KEEPALIVE_PROBES: u32 = 3;

/// The span of a connection's session, which every line logged in it carries. At the error level, so that a
/// filter which shows warnings alone shows whose they are.
fn span(peer: SocketAddr, pool: &PoolId, transport: Transport) -> tracing::Span {
    tracing::error_span!("miner", %peer, %pool, %transport)
}

/// Turns on TCP keepalive for an accepted miner connection. A failure is logged and the connection kept.
pub(crate) fn keep_alive(stream: &TcpStream, peer: SocketAddr) {
    let keepalive = socket2::TcpKeepalive::new()
        .with_time(KEEPALIVE_IDLE)
        .with_interval(KEEPALIVE_INTERVAL)
        .with_retries(KEEPALIVE_PROBES);
    if let Err(e) = socket2::SockRef::from(stream).set_tcp_keepalive(&keepalive) {
        tracing::warn!(%peer, "TCP keepalive not set: {e}");
    }
}

/// How long a listener that cannot accept waits before it tries again.
const ACCEPT_RETRY: Duration = Duration::from_millis(100);

/// A pool's listener for one protocol.
pub(crate) struct Listener {
    listener: TcpListener,
    pub bind: SocketAddr,
    pool: Arc<Pool>,
    transport: Transport,
    failing: Lasting,
}

impl Listener {
    pub async fn bind(
        bind: SocketAddr,
        pool: Arc<Pool>,
        transport: Transport,
    ) -> std::io::Result<Listener> {
        let listener = TcpListener::bind(bind).await?;
        Ok(Listener {
            bind: listener.local_addr()?,
            listener,
            pool,
            transport,
            failing: Lasting::default(),
        })
    }

    /// Waits for the next connection, through any failure to take one.
    pub async fn accept(&mut self) -> (TcpStream, SocketAddr) {
        loop {
            let failure = match self.listener.accept().await {
                Ok(accepted) => {
                    if let Some(ended) = self.failing.recovered() {
                        tracing::info!(
                            pool = %self.pool.id,
                            transport = %self.transport,
                            bind = %self.bind,
                            failures = ended.failures,
                            seconds = ended.lasted.as_secs(),
                            "accepting connections again"
                        );
                    }
                    return accepted;
                }
                Err(e) => e,
            };
            if let Some(failures) = self.failing.failed(Instant::now()) {
                tracing::error!(
                    pool = %self.pool.id,
                    transport = %self.transport,
                    bind = %self.bind,
                    failures,
                    "cannot accept connections: {failure}"
                );
            }
            // Out of file descriptors, most likely: back off rather than spin.
            tokio::time::sleep(ACCEPT_RETRY).await;
        }
    }
}

/// What every session, on every listener of either protocol, shares.
pub struct Context {
    /// The addresses a username may name.
    pub addresses: username::Accepted,
    /// The connections every listener admits, and the hashrate a V1 connection may show.
    pub admission: Arc<admission::Admission>,
    /// Whether the pool serves a fixed-target test chain, where a V1 miner may fix its share difficulty with
    /// `fixed-d=N`. Elsewhere vardiff always holds, so no miner can fix a difficulty far below its rate.
    pub test_chain: bool,
    pub vardiff: config::Vardiff,
    pub extranonces: Arc<ExtranonceAllocator>,
    pub work: watch::Receiver<Work>,
    pub jobs: JobCache,
    /// What a finder leaves of the miner portion pays it, and all of it in a pool that cannot pay a finder.
    pub pool_wallet: ScriptBuf,
    /// The submitter, which takes every block a share finds.
    pub blocks: mpsc::UnboundedSender<FoundBlock>,
    /// How long a connection may go without authorizing (V1) or opening a channel (V2) before it is closed.
    pub authorize_timeout: Duration,
    /// Derives each worker's handle.
    pub handles: HandleKey,
    pub telemetry: Arc<Telemetry>,
    /// Records each worker in its address's fleet.
    pub fleets: Fleets,
    /// Takes every accepted share of a pool that can pay a pool output before it is acknowledged.
    pub journal: Journal,
    /// Each connection's country, from its peer address; None without `[geo]`.
    pub geo: Option<Arc<Geo>>,
}

/// The protocol a session speaks, carried beside its pool for the portal and metrics to tag.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, PartialOrd, Ord)]
pub enum Transport {
    V1,
    V2Native,
}

impl Transport {
    /// Its user-facing label.
    pub fn as_str(self) -> &'static str {
        match self {
            Transport::V1 => "V1",
            Transport::V2Native => "V2-native",
        }
    }

    /// The transport `as_str` names.
    pub fn parse(text: &str) -> Option<Self> {
        [Transport::V1, Transport::V2Native]
            .into_iter()
            .find(|transport| transport.as_str() == text)
    }
}

impl fmt::Display for Transport {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(self.as_str())
    }
}

/// Who a session mines for: set when a V1 session authorizes, and per SV2 channel. It holds the worker's
/// telemetry connection, which dropping it closes.
pub struct Worker {
    pub username: Username,
    pub pool: Arc<Pool>,
    pub transport: Transport,
    pub handle: Handle,
    pub link: Link,
}

/// Why the shared share check refused a share that matched one of its session's jobs.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Rejection {
    /// A header hash the session already accepted, under whichever job, or one the journal already holds.
    Duplicate,
    LowDifficulty,
    /// A share the journal could not take: a commit failed, so none is credited until the pool restarts.
    Unavailable,
}

impl Context {
    /// The worker `username` names, mining in `pool` over `transport`, recorded in its fleet with the miner
    /// type `vendor`, if the miner named one, from a connection in `country`.
    pub fn worker(
        &self,
        username: Username,
        pool: &Arc<Pool>,
        transport: Transport,
        vendor: Option<String>,
        country: Option<Country>,
    ) -> Worker {
        let handle = self.handles.handle(&pool.id, &username);
        let fleet = self
            .handles
            .fleet(&username.address, username.secret.as_ref());
        let private = username.secret.is_some();
        self.fleets.record(
            fleet,
            username.address.to_string(),
            private,
            Member {
                handle,
                pool: pool.id.clone(),
                worker: username.worker.clone(),
                first_seen: telemetry::unix(SystemTime::now()),
                vendor: vendor.clone(),
            },
        );
        let link = self.telemetry.connect(handle, pool.id.clone(), transport);
        // The whole address stays out of telemetry: the stats lists hold its shortened form only, and none
        // for a private fleet.
        self.telemetry.describe(
            handle,
            Listing {
                fleet,
                short_address: (!private).then(|| fleet::shortened(&username.address.to_string())),
                miner: vendor,
                country,
            },
        );
        let options = &username.options;
        self.telemetry.choose(
            handle,
            Choices {
                part: options.part,
                asked_name: options.name,
                name_written: !username.worker.is_empty() && pool.writes_name(options.name),
            },
        );
        Worker {
            link,
            handle,
            username,
            pool: pool.clone(),
            transport,
        }
    }

    /// The country of a connection from `peer`, looked up when it opens; the address itself is kept nowhere.
    pub fn country(&self, peer: SocketAddr) -> Option<Country> {
        self.geo.as_ref()?.country(peer.ip())
    }

    /// Records a share refused as `class` on a listener of `pool` over `transport`, on `worker` when the
    /// share was for it.
    pub fn rejected(
        &self,
        pool: &PoolId,
        transport: Transport,
        worker: Option<&Worker>,
        class: Reject,
    ) {
        metrics::share_rejected(pool, transport, class);
        if let Some(worker) = worker {
            worker.link.rejected(class);
        }
    }

    /// The share check both front-ends run once a share has matched a job and passed the protocol's own
    /// checks: hash the header, refuse a duplicate or a miss of `target`, and send a block to the submitter
    /// before anything else. `seen` holds the header hashes the session accepted since its last clean
    /// job; a share that passes joins it. It is not yet accepted: [`Context::credit`] does that.
    ///
    /// A block is never refused as low difficulty. On mainnet the network target is far harder than any
    /// share target, so a block always meets its share target; on a test chain whose block target is easier
    /// than the share target, a block that misses the share target is still submitted and passes.
    pub fn check_share(
        &self,
        worker: &Worker,
        seen: &mut HashSet<BlockHash>,
        job: &Job,
        submission: &Submission,
        mask: u32,
        target: Target,
    ) -> Result<Checked, Rejection> {
        let checked = share::check(&job.header(submission, mask), target);
        if seen.contains(&checked.hash) {
            self.rejected(
                &worker.pool.id,
                worker.transport,
                Some(worker),
                Reject::Duplicate,
            );
            return Err(Rejection::Duplicate);
        }
        if !checked.meets_target && !checked.is_block {
            self.rejected(
                &worker.pool.id,
                worker.transport,
                Some(worker),
                Reject::LowDifficulty,
            );
            return Err(Rejection::LowDifficulty);
        }
        seen.insert(checked.hash);
        if checked.is_block {
            // Once: a resent copy is refused above as a duplicate.
            let (finder_sats, pool_sats) = job.paid();
            let found = FoundBlock {
                hash: checked.hash,
                height: job.height,
                pool: job.pool.clone(),
                worker: worker.username.worker.clone(),
                transport: worker.transport,
                handle: worker.handle,
                finder_sats,
                pool_sats,
                hex: block::assemble(job, submission, mask),
            };
            tracing::info!(
                hash = %found.hash,
                height = found.height,
                worker = %found.worker,
                handle = %found.handle,
                "share is a block"
            );
            if self.blocks.send(found).is_err() {
                tracing::error!(hash = %checked.hash, "CRITICAL: block lost: the submitter stopped");
            }
        }
        Ok(checked)
    }

    /// Accepts a share that passed [`Context::check_share`] on job `job_id`, at `target`: at once when its job
    /// pays no pool output, so it earns from no window, and otherwise once its
    /// journal commit is written, so it is in the journal before the miner hears it was accepted. A block
    /// that missed `target` is credited at its job's network target, the one it met.
    pub async fn credit(
        &self,
        worker: &Worker,
        job: &Job,
        job_id: u64,
        target: Target,
        checked: &Checked,
    ) -> Result<(), Rejection> {
        let target = if checked.meets_target {
            target
        } else {
            Target::from_compact(job.bits)
        };
        if job.paid().1 > Amount::ZERO {
            let entry = Entry {
                pool: worker.pool.id.clone(),
                address: worker.username.address.to_string(),
                handle: worker.handle,
                template: job.template,
                job: job_id,
                bits: job.bits,
                miner_sats: job.split.miner,
                pool_sats: job.paid().1,
                target,
                proof: checked.hash,
                accepted_at: telemetry::unix(SystemTime::now()),
                block: checked.is_block,
            };
            match self.journal.record(entry).await {
                Ok(_) => {}
                Err(journal::Refusal::Duplicate) => {
                    self.rejected(
                        &worker.pool.id,
                        worker.transport,
                        Some(worker),
                        Reject::Duplicate,
                    );
                    return Err(Rejection::Duplicate);
                }
                Err(journal::Refusal::Failed) => return Err(Rejection::Unavailable),
            }
        }
        // Credited at the target, never at the hash's own difficulty.
        let reached = target::difficulty(Target::from_le_bytes(checked.hash.to_byte_array()));
        worker.link.accepted(
            target::work(target),
            reached,
            checked.is_block.then_some(job.height),
        );
        metrics::share_accepted(&worker.pool.id, worker.transport);
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[tokio::test]
    async fn an_accepted_connection_is_probed_after_a_minute_of_silence() {
        let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
        let _client = tokio::net::TcpStream::connect(listener.local_addr().unwrap())
            .await
            .unwrap();
        let (stream, peer) = listener.accept().await.unwrap();
        keep_alive(&stream, peer);
        let socket = socket2::SockRef::from(&stream);
        assert!(socket.keepalive().unwrap());
        assert_eq!(
            socket.tcp_keepalive_time().unwrap(),
            Duration::from_secs(60)
        );
        assert_eq!(
            socket.tcp_keepalive_interval().unwrap(),
            Duration::from_secs(10)
        );
        assert_eq!(socket.tcp_keepalive_retries().unwrap(), 3);
    }

    #[test]
    fn transports_carry_the_c1_labels() {
        assert_eq!(v1::TRANSPORT.as_str(), "V1");
        assert_eq!(v2::TRANSPORT.as_str(), "V2-native");
    }
}
