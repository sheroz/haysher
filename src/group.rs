//! The group's members, read from the server. Each member's public
//! `GET /api/v1/pool` is fetched every refresh, and its last good answer counts in the group's totals for three
//! refreshes. Only a member's own figures are read, never its group's, so no figure counts twice. With
//! `show_members`, each member's label and last figures are listed too.
//!
//! A member that answers is also read for the group's stats and blocks: its `GET /api/v1/stats` every refresh,
//! counted as its figures are, and its `GET /api/v1/blocks` whenever its chain tip or blocks found move, since
//! a block row changes only then. Its last good blocks stay listed while it does not answer: a found block
//! stays found.

use std::{
    collections::HashMap,
    fmt, ops,
    sync::{Arc, Mutex},
    time::{Duration, Instant},
};

use reqwest::StatusCode;
use serde::{Deserialize, Serialize, de::DeserializeOwned};
use tokio::time::MissedTickBehavior;

use crate::{config, metrics};

/// How long a member's fetch may take, its body included.
const FETCH_TIMEOUT: Duration = Duration::from_secs(5);

/// The largest pool or stats answer read: each is a few kilobytes.
const MAX_BODY: usize = 64 * 1024;

/// The largest blocks answer read: 200 blocks are under 100 KiB.
const MAX_BLOCKS_BODY: usize = 256 * 1024;

/// The blocks read from a member, as many as one list holds.
const BLOCKS_READ: u32 = 200;

/// How many refreshes a good answer counts for, so one missed poll changes nothing.
const FRESH_REFRESHES: u32 = 3;

/// An instance's figures, as its overview counts them.
#[derive(Debug, Clone, Copy, Default, PartialEq)]
pub struct Figures {
    /// Each pool's hashrate summed, in H/s.
    pub hash_rate: f64,
    /// Each pool's workers with a live connection, summed.
    pub devices: u64,
    /// Blocks found, the node's refusals aside.
    pub blocks_found: u64,
    /// The best share any worker reached in the instance's round, since its own last block; None before one.
    pub round_best_share: Option<f64>,
}

impl ops::Add for Figures {
    type Output = Figures;

    /// The sums, and the larger best share.
    fn add(self, other: Figures) -> Figures {
        Figures {
            hash_rate: self.hash_rate + other.hash_rate,
            devices: self.devices + other.devices,
            blocks_found: self.blocks_found + other.blocks_found,
            round_best_share: match (self.round_best_share, other.round_best_share) {
                (Some(a), Some(b)) => Some(a.max(b)),
                (a, b) => a.or(b),
            },
        }
    }
}

/// A block as `GET /api/v1/blocks` lists it, on this instance or a member.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct BlockRow {
    pub height: u32,
    pub found_at: Option<u64>,
    pub hash: String,
    pub pool: String,
    pub transport: Option<String>,
    pub finder: Option<String>,
    pub miner: Option<String>,
    pub status: String,
    pub finder_sats: Option<u64>,
    pub pool_sats: Option<u64>,
    pub allocated_sats: Option<u64>,
    pub blocks_to_maturity: Option<i64>,
    /// A member on a release from before these were given sends none of them.
    #[serde(default)]
    pub hash_rate: Option<f64>,
    #[serde(default)]
    pub hash_difficulty: Option<f64>,
    #[serde(default)]
    pub network_difficulty: Option<f64>,
    #[serde(default)]
    pub finder_short_address: Option<String>,
}

#[derive(Deserialize)]
struct BlockList {
    blocks: Vec<BlockRow>,
}

/// The stats as `GET /api/v1/stats` gives them, on this instance or a member: the parts the group merges.
#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
pub struct StatsRows {
    pub round: RoundStart,
    pub best_shares: ShareLists,
    pub hash_rates: Vec<RateRow>,
    pub miners: Vec<MinerRow>,
    /// None without a country database.
    pub countries: Option<Vec<CountryRow>>,
    pub country_source: Option<String>,
    pub fleets: u64,
    pub workers: u64,
}

/// Where an instance's round starts.
#[derive(Debug, Clone, Copy, Default, PartialEq, Serialize, Deserialize)]
pub struct RoundStart {
    pub started_at: Option<u64>,
    pub since_block: Option<u32>,
}

#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
pub struct ShareLists {
    pub round: Vec<ShareRow>,
    pub last_24h: Vec<ShareRow>,
}

/// A fleet's best share.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct ShareRow {
    pub short_address: Option<String>,
    pub best: f64,
    pub miner: Option<String>,
    /// The finder's 10-minute hashrate then; None from an instance whose version does not send it.
    #[serde(default)]
    pub hash_rate: Option<f64>,
    pub pool: String,
    pub at: u64,
}

/// A fleet's hashrate now.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct RateRow {
    pub short_address: Option<String>,
    pub hash_rate: f64,
    pub estimating: bool,
    pub workers: u64,
}

/// A miner type's connected workers: `kind` is `type`, `other`, or `unknown`.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct MinerRow {
    pub kind: String,
    pub miner: Option<String>,
    pub workers: u64,
    pub hash_rate: f64,
    pub best: f64,
}

/// A country's connected workers: `kind` is `country`, `elsewhere`, or `unknown`.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct CountryRow {
    pub kind: String,
    pub country: Option<String>,
    pub name: Option<String>,
    pub workers: u64,
    pub hash_rate: f64,
}

impl StatsRows {
    /// Whether every figure is a count or rate the stats page can show: finite and not negative.
    fn sound(&self) -> bool {
        let sound = |value: f64| value.is_finite() && value >= 0.0;
        let shares = self
            .best_shares
            .round
            .iter()
            .chain(&self.best_shares.last_24h);
        shares
            .flat_map(|row| [Some(row.best), row.hash_rate])
            .flatten()
            .all(sound)
            && self.hash_rates.iter().map(|row| row.hash_rate).all(sound)
            && self
                .miners
                .iter()
                .all(|row| sound(row.hash_rate) && sound(row.best))
            && self
                .countries
                .iter()
                .flatten()
                .map(|row| row.hash_rate)
                .all(sound)
    }
}

/// What the group last read from a member beyond its figures.
#[derive(Debug, Clone, Default)]
pub struct Reads {
    /// Its blocks, newest first, kept from its last good answer whether or not it reports now.
    pub blocks: Vec<BlockRow>,
    /// Its stats while they count, as its figures do; None otherwise.
    pub stats: Option<StatsRows>,
    /// Its pools' names by id, from its last pool resource.
    pub pool_names: HashMap<String, String>,
}

/// A member's reads, with when its stats were asked for.
#[derive(Debug, Clone, Default)]
struct Held {
    blocks: Vec<BlockRow>,
    stats: Option<(StatsRows, Instant)>,
    pool_names: HashMap<String, String>,
    /// Where its round starts, from its last pool resource; None from a version without it.
    round: Option<RoundStart>,
}

/// A member's last good answer and the start of the poll that asked for it; None before its first.
type Answer = Option<(Figures, Instant)>;

/// The group's name and its members' last good answers, shared by the pollers and the portal.
#[derive(Clone)]
pub struct Members {
    /// The overview card's heading.
    pub name: String,
    /// With `show_members`, the labels the card lists the instances by; None without it.
    pub labels: Option<Arc<Labels>>,
    refresh: Duration,
    /// Each member's last good answer and when it arrived, in config order.
    slots: Arc<Mutex<Vec<Answer>>>,
    /// Each member's last good stats, blocks, and pool names, in config order.
    held: Arc<Mutex<Vec<Held>>>,
}

/// The instances' labels, public text: this instance's, then each member's with its portal's origin, in
/// config order. A member's name and URL are never among them.
#[derive(Debug, PartialEq)]
pub struct Labels {
    pub own: String,
    pub members: Vec<(String, Option<String>)>,
}

/// A member as the card lists it: its label, its portal's origin, and its figures and round start if they
/// count now.
#[derive(Debug, Clone, PartialEq)]
pub struct Listed {
    pub label: String,
    pub link: Option<String>,
    pub figures: Option<Figures>,
    pub round: Option<RoundStart>,
}

impl Members {
    /// With `show_members`, each member in config order, with its figures while they count.
    pub fn listed(&self) -> Option<Vec<Listed>> {
        let labels = self.labels.as_ref()?;
        let now = Instant::now();
        let rounds: Vec<Option<RoundStart>> = self
            .held
            .lock()
            .unwrap()
            .iter()
            .map(|held| held.round)
            .collect();
        let slots = self.slots.lock().unwrap();
        Some(
            labels
                .members
                .iter()
                .zip(slots.iter())
                .zip(rounds)
                .map(|(((label, link), answer), round)| {
                    let figures = answer
                        .filter(|(_, at)| self.fresh(*at, now))
                        .map(|(figures, _)| figures);
                    Listed {
                        label: label.clone(),
                        link: link.clone(),
                        figures,
                        round: figures.and(round),
                    }
                })
                .collect(),
        )
    }

    /// How many members are configured, and the figures of each one counted now.
    pub fn counted(&self) -> (usize, Vec<Figures>) {
        let now = Instant::now();
        let slots = self.slots.lock().unwrap();
        let counted = slots
            .iter()
            .flatten()
            .filter(|(_, at)| self.fresh(*at, now))
            .map(|(figures, _)| *figures)
            .collect();
        (slots.len(), counted)
    }

    /// What was last read from each member beyond its figures, in config order, its stats only while they
    /// count.
    pub fn reads(&self) -> Vec<Reads> {
        let now = Instant::now();
        self.held
            .lock()
            .unwrap()
            .iter()
            .map(|held| Reads {
                blocks: held.blocks.clone(),
                stats: held
                    .stats
                    .as_ref()
                    .filter(|(_, at)| self.fresh(*at, now))
                    .map(|(stats, _)| stats.clone()),
                pool_names: held.pool_names.clone(),
            })
            .collect()
    }

    /// Members holding `answers`, in config order, polled by no one.
    #[cfg(test)]
    pub(crate) fn holding(name: &str, refresh: Duration, answers: Vec<Answer>) -> Self {
        Members {
            name: name.to_owned(),
            labels: None,
            refresh,
            held: Arc::new(Mutex::new(vec![Held::default(); answers.len()])),
            slots: Arc::new(Mutex::new(answers)),
        }
    }

    /// The same members, member `slot`'s pool resource having given `round`.
    #[cfg(test)]
    pub(crate) fn rounded(self, slot: usize, round: RoundStart) -> Self {
        self.held.lock().unwrap()[slot].round = Some(round);
        self
    }

    /// The same members, member `slot` having been read for `blocks`, and for `stats` at `at`.
    #[cfg(test)]
    pub(crate) fn read(
        self,
        slot: usize,
        blocks: Vec<BlockRow>,
        stats: Option<(StatsRows, Instant)>,
        pool_names: &[(&str, &str)],
    ) -> Self {
        let mut held = self.held.lock().unwrap();
        held[slot] = Held {
            blocks,
            stats,
            pool_names: pool_names
                .iter()
                .map(|(id, name)| ((*id).to_owned(), (*name).to_owned()))
                .collect(),
            round: held[slot].round,
        };
        drop(held);
        self
    }

    /// The same members, listed by `labels` as with `show_members`.
    #[cfg(test)]
    pub(crate) fn labelled(self, labels: Labels) -> Self {
        Members {
            labels: Some(Arc::new(labels)),
            ..self
        }
    }

    /// Whether an answer that arrived `at` still counts `now`.
    fn fresh(&self, at: Instant, now: Instant) -> bool {
        now.duration_since(at) < self.refresh * FRESH_REFRESHES
    }
}

/// Polls each of `group`'s members in the background, counting answers on `network`.
pub fn spawn(group: &config::Group, network: config::Network) -> Members {
    let members = Members {
        name: group.name.clone(),
        labels: group.show_members.then(|| {
            Arc::new(Labels {
                own: group.label.clone().unwrap_or_default(),
                members: group
                    .members
                    .iter()
                    .map(|member| {
                        (
                            member.label.clone().unwrap_or_default(),
                            member.link.clone(),
                        )
                    })
                    .collect(),
            })
        }),
        refresh: group.refresh,
        slots: Arc::new(Mutex::new(vec![None; group.members.len()])),
        held: Arc::new(Mutex::new(vec![Held::default(); group.members.len()])),
    };
    let client = client(FETCH_TIMEOUT);
    for (slot, member) in group.members.iter().enumerate() {
        metrics::set_group_member_up(&member.name, false);
        tokio::spawn(poll(
            client.clone(),
            member.name.clone(),
            member.url.clone(),
            network.chain(),
            members.clone(),
            slot,
        ));
    }
    members
}

/// The members' HTTP client, apart from the nodes' RPC client. It follows no redirect, so a member's URL names
/// its API itself.
fn client(timeout: Duration) -> reqwest::Client {
    reqwest::Client::builder()
        .timeout(timeout)
        .redirect(reqwest::redirect::Policy::none())
        .user_agent(format!("haysher/{}", crate::VERSION))
        .build()
        .expect("the HTTP client builds")
}

/// Fetches member `name`, whose API is at `origin`, every refresh, a fetch waiting for the last, from now on.
/// Its moves into and out of the totals are logged once and measured.
async fn poll(
    client: reqwest::Client,
    name: String,
    origin: String,
    network: &'static str,
    members: Members,
    slot: usize,
) {
    let pool_url = format!("{origin}/api/v1/pool");
    let stats_url = format!("{origin}/api/v1/stats");
    let blocks_url = format!("{origin}/api/v1/blocks?limit={BLOCKS_READ}");
    let mut ticks = tokio::time::interval(members.refresh);
    ticks.set_missed_tick_behavior(MissedTickBehavior::Delay);
    let mut counted = None;
    // The tip and blocks found the blocks were last read at; None before a good read.
    let mut blocks_read_at = None;
    // Whether the last stats and blocks reads succeeded, so each failure and recovery is logged once.
    let (mut stats_good, mut blocks_good) = (true, true);
    loop {
        // An answer counts from the poll that asked for it, and each poll judges the member at its start, so
        // the log and the metric follow the totals, which judge when read, within a fetch's time.
        let polled = ticks.tick().await.into_std();
        let answer = fetch(&client, &pool_url, network).await;
        if let Ok(answered) = &answer {
            {
                let mut held = members.held.lock().unwrap();
                held[slot].pool_names = answered.pool_names.clone();
                held[slot].round = answered.round;
            }
            let stats = read::<StatsRows>(&client, &stats_url, MAX_BODY)
                .await
                .and_then(|stats| stats.sound().then_some(stats).ok_or(Refusal::Malformed));
            if let Ok(stats) = &stats {
                members.held.lock().unwrap()[slot].stats = Some((stats.clone(), polled));
            }
            logged(&name, "stats", &stats, &mut stats_good);
            let at = (answered.tip, answered.figures.blocks_found);
            if blocks_read_at != Some(at) {
                let blocks = read::<BlockList>(&client, &blocks_url, MAX_BLOCKS_BODY).await;
                if let Ok(list) = &blocks {
                    members.held.lock().unwrap()[slot].blocks = list.blocks.clone();
                    blocks_read_at = Some(at);
                }
                logged(&name, "blocks", &blocks, &mut blocks_good);
            }
        }
        let last = {
            let mut slots = members.slots.lock().unwrap();
            if let Ok(answered) = &answer {
                slots[slot] = Some((answered.figures, polled));
            }
            slots[slot]
        };
        let up = last.is_some_and(|(_, at)| members.fresh(at, polled));
        if counted == Some(up) {
            continue;
        }
        match &answer {
            Ok(_) => tracing::info!(member = %name, "group member counted in the totals"),
            Err(reason) => tracing::warn!(member = %name, %reason, "group member not counted"),
        }
        metrics::set_group_member_up(&name, up);
        counted = Some(up);
    }
}

/// Logs a failed stats or blocks read of member `name` once, and its recovery once, by `good`, which holds
/// whether the last read succeeded. A failed read leaves the last good one in place.
fn logged<T>(name: &str, what: &str, read: &Result<T, Refusal>, good: &mut bool) {
    match read {
        Ok(_) if !*good => tracing::info!(member = %name, "group member's {what} read again"),
        Err(reason) if *good => {
            tracing::warn!(member = %name, %reason, "group member's {what} not read, the last kept");
        }
        _ => {}
    }
    *good = read.is_ok();
}

/// Why a member's answer does not count.
#[derive(Debug, PartialEq)]
enum Refusal {
    Timeout,
    Unreachable,
    Failed,
    /// Any status but 200, a redirect's included.
    Status(u16),
    /// An answer over this many bytes.
    TooLarge(usize),
    /// Not the resource asked for.
    Malformed,
    /// A pool resource on another network.
    Network(String),
}

impl fmt::Display for Refusal {
    fn fmt(&self, f: &mut fmt::Formatter) -> fmt::Result {
        match self {
            Refusal::Timeout => write!(f, "timed out"),
            Refusal::Unreachable => write!(f, "cannot connect"),
            Refusal::Failed => write!(f, "request failed"),
            Refusal::Status(status) => write!(f, "status {status}"),
            Refusal::TooLarge(max) => write!(f, "answer over {max} bytes"),
            Refusal::Malformed => write!(f, "not the resource asked for"),
            Refusal::Network(network) => write!(f, "on network {network:?}"),
        }
    }
}

impl From<reqwest::Error> for Refusal {
    fn from(e: reqwest::Error) -> Self {
        if e.is_timeout() {
            Refusal::Timeout
        } else if e.is_connect() {
            Refusal::Unreachable
        } else {
            Refusal::Failed
        }
    }
}

/// The parts of a member's pool resource the group adds up; the rest is ignored, so members on other versions
/// still read each other.
#[derive(Deserialize)]
struct PoolResource {
    network: String,
    /// None during the member's outage.
    chain: Option<ChainTip>,
    pools: Vec<PoolFigures>,
    blocks_found: u64,
    round_best_share: Option<f64>,
    /// Absent from a version before it.
    #[serde(default)]
    round: Option<RoundStart>,
}

#[derive(Deserialize)]
struct ChainTip {
    tip_height: u32,
}

#[derive(Deserialize)]
struct PoolFigures {
    id: Option<String>,
    name: Option<String>,
    hash_rate: f64,
    devices: u64,
}

/// What a member's pool resource gives the group.
#[derive(Debug, PartialEq)]
struct Answered {
    figures: Figures,
    /// Its chain tip's height; None during its outage.
    tip: Option<u32>,
    /// Its pools' names by id.
    pool_names: HashMap<String, String>,
    /// Where its round starts; None from a version without it.
    round: Option<RoundStart>,
}

/// The JSON answer at `url`, of at most `max` bytes.
async fn read<T: DeserializeOwned>(
    client: &reqwest::Client,
    url: &str,
    max: usize,
) -> Result<T, Refusal> {
    let mut response = client.get(url).send().await?;
    if response.status() != StatusCode::OK {
        return Err(Refusal::Status(response.status().as_u16()));
    }
    if response
        .content_length()
        .is_some_and(|length| length > max as u64)
    {
        return Err(Refusal::TooLarge(max));
    }
    let mut body = Vec::new();
    while let Some(chunk) = response.chunk().await? {
        if body.len() + chunk.len() > max {
            return Err(Refusal::TooLarge(max));
        }
        body.extend_from_slice(&chunk);
    }
    serde_json::from_slice(&body).map_err(|_| Refusal::Malformed)
}

/// A member's figures from its pool resource at `url`, if it answers one on `network`.
async fn fetch(client: &reqwest::Client, url: &str, network: &str) -> Result<Answered, Refusal> {
    let resource: PoolResource = read(client, url, MAX_BODY).await?;
    if resource.network != network {
        return Err(Refusal::Network(resource.network));
    }
    let hash_rate: f64 = resource.pools.iter().map(|pool| pool.hash_rate).sum();
    if !(hash_rate.is_finite() && resource.pools.iter().all(|pool| pool.hash_rate >= 0.0)) {
        return Err(Refusal::Malformed);
    }
    if resource
        .round_best_share
        .is_some_and(|best| !(best.is_finite() && best >= 0.0))
    {
        return Err(Refusal::Malformed);
    }
    Ok(Answered {
        figures: Figures {
            hash_rate,
            devices: resource.pools.iter().map(|pool| pool.devices).sum(),
            blocks_found: resource.blocks_found,
            round_best_share: resource.round_best_share,
        },
        tip: resource.chain.map(|chain| chain.tip_height),
        round: resource.round,
        pool_names: resource
            .pools
            .into_iter()
            .filter_map(|pool| Some((pool.id?, pool.name?)))
            .collect(),
    })
}

#[cfg(test)]
mod tests {
    use std::sync::atomic::{AtomicBool, AtomicU32, Ordering};

    use axum::{
        Router,
        body::{Body, Bytes},
        http::{StatusCode, header},
        response::{IntoResponse, Redirect},
        routing::get,
    };
    use futures_util::stream;
    use serde_json::json;
    use tokio::net::TcpListener;

    use super::*;

    /// A pool resource as `GET /api/v1/pool` gives it, abridged, with a field the group does not read.
    fn resource(network: &str) -> serde_json::Value {
        json!({
            "network": network,
            "version": "v0.1.9+63b44726",
            "outage": false,
            "chain": { "tip_height": 900, "network_difficulty": 1.0 },
            "pools": [
                { "id": "solo", "name": "Solo", "hash_rate": 1.5e12, "devices": 2, "worker_names": false },
                { "id": "pooled", "name": "Pooled", "hash_rate": 0.5e12, "devices": 1 }
            ],
            "payouts": null,
            "blocks_found": 4,
            "round_best_share": 3.5e9
        })
    }

    /// A stats resource as `GET /api/v1/stats` gives it, abridged.
    fn stats(network_rate: f64) -> serde_json::Value {
        json!({
            "round": { "started_at": 1_700_000_000, "since_block": null },
            "best_shares": {
                "round": [{ "short_address": "bc1qaa…aaaa", "best": 3.5e9, "miner": "bitaxe", "pool": "solo", "at": 1_700_000_060 }],
                "last_24h": []
            },
            "hash_rates": [{ "short_address": "bc1qaa…aaaa", "hash_rate": network_rate, "estimating": false, "workers": 2 }],
            "miners": [{ "kind": "type", "miner": "bitaxe", "workers": 2, "hash_rate": network_rate, "best": 3.5e9 }],
            "limits": { "best_shares_round": 10, "best_shares_24h": 10, "hash_rates": 10, "miner_types": 10, "countries": 10 },
            "fleets": 1,
            "workers": 2
        })
    }

    /// A blocks resource as `GET /api/v1/blocks` gives it, its one block at `height`.
    fn blocks(height: u32) -> serde_json::Value {
        json!({ "blocks": [{
            "height": height, "hash": "00ab", "pool": "solo", "transport": "V1", "finder": "abcdabcdabcdabcd",
            "miner": "bitaxe", "status": "confirmed_immature", "finder_sats": 312_500_000, "pool_sats": null,
            "allocated_sats": null, "blocks_to_maturity": 42
        }]})
    }

    /// Serves `router` on a loopback port, returning its origin.
    async fn serve(router: Router) -> String {
        let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
        let origin = format!("http://{}", listener.local_addr().unwrap());
        tokio::spawn(async move { axum::serve(listener, router).await.unwrap() });
        origin
    }

    /// What a member answering with `router` at `/api/v1/pool` counts as on regtest, with a short timeout.
    async fn fetched(router: Router) -> Result<Figures, Refusal> {
        let origin = serve(router).await;
        let client = client(Duration::from_millis(300));
        fetch(&client, &format!("{origin}/api/v1/pool"), "regtest")
            .await
            .map(|answered| answered.figures)
    }

    fn answering(body: serde_json::Value) -> Router {
        Router::new().route(
            "/api/v1/pool",
            get(move || async move { axum::Json(body.clone()) }),
        )
    }

    #[tokio::test]
    async fn sums_a_members_pools_and_ignores_the_rest() {
        assert_eq!(
            fetched(answering(resource("regtest"))).await,
            Ok(Figures {
                hash_rate: 2e12,
                devices: 3,
                blocks_found: 4,
                round_best_share: Some(3.5e9),
            })
        );
        let origin = serve(answering(resource("regtest"))).await;
        let client = client(Duration::from_millis(300));
        let answered = fetch(&client, &format!("{origin}/api/v1/pool"), "regtest")
            .await
            .unwrap();
        assert_eq!(answered.tip, Some(900));
        assert_eq!(answered.pool_names["pooled"], "Pooled");
        assert_eq!(answered.round, None, "a version without round");
    }

    #[tokio::test]
    async fn reads_where_a_members_round_starts() {
        let mut body = resource("regtest");
        body["round"] = json!({ "started_at": 1_700_000_000, "since_block": 899 });
        let origin = serve(answering(body)).await;
        let client = client(Duration::from_millis(300));
        let answered = fetch(&client, &format!("{origin}/api/v1/pool"), "regtest")
            .await
            .unwrap();
        assert_eq!(
            answered.round,
            Some(RoundStart {
                started_at: Some(1_700_000_000),
                since_block: Some(899),
            })
        );
    }

    #[tokio::test]
    async fn a_members_best_share_reads_back_exactly() {
        // A value the default float parser reads one step off: the group's best share must be the member's own.
        let mut body = resource("regtest");
        body["round_best_share"] = json!(4.2045536402158507e-10);
        let figures = fetched(answering(body)).await.unwrap();
        assert_eq!(figures.round_best_share, Some(4.2045536402158507e-10));
    }

    #[test]
    fn the_sum_keeps_the_larger_best_share() {
        let best = |round_best_share| Figures {
            round_best_share,
            ..Figures::default()
        };
        assert_eq!(
            (best(Some(2.0)) + best(Some(5.0))).round_best_share,
            Some(5.0)
        );
        assert_eq!((best(None) + best(Some(5.0))).round_best_share, Some(5.0));
        assert_eq!((best(Some(2.0)) + best(None)).round_best_share, Some(2.0));
        assert_eq!((best(None) + best(None)).round_best_share, None);
    }

    #[tokio::test]
    async fn refuses_what_is_not_a_pool_resource() {
        let mut missing = resource("regtest");
        missing["pools"][1]
            .as_object_mut()
            .unwrap()
            .remove("devices");
        assert_eq!(fetched(answering(missing)).await, Err(Refusal::Malformed));
        let mut negative = resource("regtest");
        negative["pools"][0]["hash_rate"] = json!(-1.0);
        assert_eq!(fetched(answering(negative)).await, Err(Refusal::Malformed));
        let mut best = resource("regtest");
        best["round_best_share"] = json!(-2.0);
        assert_eq!(fetched(answering(best)).await, Err(Refusal::Malformed));
        let html = Router::new().route("/api/v1/pool", get(|| async { "<html></html>" }));
        assert_eq!(fetched(html).await, Err(Refusal::Malformed));
        assert_eq!(
            fetched(answering(json!({ "error": "not_found" }))).await,
            Err(Refusal::Malformed)
        );
    }

    #[tokio::test]
    async fn refuses_another_network() {
        assert_eq!(
            fetched(answering(resource("main"))).await,
            Err(Refusal::Network("main".into()))
        );
    }

    #[tokio::test]
    async fn refuses_a_status_or_a_redirect() {
        let down = Router::new().route(
            "/api/v1/pool",
            get(|| async { StatusCode::SERVICE_UNAVAILABLE }),
        );
        assert_eq!(fetched(down).await, Err(Refusal::Status(503)));
        let moved = Router::new()
            .route(
                "/api/v1/pool",
                get(|| async { Redirect::temporary("/elsewhere") }),
            )
            .route(
                "/elsewhere",
                get(|| async { axum::Json(resource("regtest")) }),
            );
        assert_eq!(fetched(moved).await, Err(Refusal::Status(307)));
        assert_eq!(fetched(Router::new()).await, Err(Refusal::Status(404)));
    }

    #[tokio::test]
    async fn refuses_a_slow_or_unreachable_member() {
        let slow = Router::new().route(
            "/api/v1/pool",
            get(|| async {
                tokio::time::sleep(Duration::from_secs(2)).await;
                axum::Json(resource("regtest"))
            }),
        );
        assert_eq!(fetched(slow).await, Err(Refusal::Timeout));
        // A port nothing listens on any more.
        let closed = TcpListener::bind("127.0.0.1:0").await.unwrap();
        let url = format!("http://{}/api/v1/pool", closed.local_addr().unwrap());
        drop(closed);
        let client = client(Duration::from_millis(300));
        assert_eq!(
            fetch(&client, &url, "regtest").await,
            Err(Refusal::Unreachable)
        );
    }

    #[tokio::test]
    async fn refuses_too_large_an_answer_with_or_without_its_length() {
        let padded = || {
            let mut padded = resource("regtest");
            padded["padding"] = json!("x".repeat(MAX_BODY));
            padded.to_string()
        };
        let sized = Router::new().route("/api/v1/pool", get(move || async move { padded() }));
        assert_eq!(fetched(sized).await, Err(Refusal::TooLarge(MAX_BODY)));
        // Chunked, so no Content-Length warns before the body is read.
        let streamed = Router::new().route(
            "/api/v1/pool",
            get(|| async {
                let chunks =
                    (0..20).map(|_| Ok::<_, std::io::Error>(Bytes::from(vec![b' '; 8192])));
                (
                    [(header::CONTENT_TYPE, "application/json")],
                    Body::from_stream(stream::iter(chunks)),
                )
                    .into_response()
            }),
        );
        assert_eq!(fetched(streamed).await, Err(Refusal::TooLarge(MAX_BODY)));
    }

    #[tokio::test]
    async fn a_member_counts_for_three_refreshes_and_rejoins_at_its_next_answer() {
        let answering = Arc::new(AtomicBool::new(true));
        let switch = answering.clone();
        let origin = serve(Router::new().route(
            "/api/v1/pool",
            get(move || {
                let answering = switch.load(Ordering::SeqCst);
                async move {
                    if answering {
                        axum::Json(resource("regtest")).into_response()
                    } else {
                        StatusCode::SERVICE_UNAVAILABLE.into_response()
                    }
                }
            }),
        ))
        .await;
        let refresh = Duration::from_millis(100);
        let group = config::Group {
            name: "Group".into(),
            refresh,
            members: vec![config::Member {
                name: "stub".into(),
                url: origin,
                label: None,
                link: None,
            }],
            label: None,
            show_members: false,
        };
        let members = spawn(&group, config::Network::Regtest);
        let counted = || members.counted().1.len();
        let wait_for = |n: usize, within: Duration| async move {
            let start = Instant::now();
            while counted() != n {
                assert!(start.elapsed() < within, "never {n} counted");
                tokio::time::sleep(Duration::from_millis(10)).await;
            }
            start.elapsed()
        };

        wait_for(1, refresh * 2).await;
        assert_eq!(members.counted().0, 1);
        answering.store(false, Ordering::SeqCst);
        // Still counted through two missed polls, then gone once three refreshes have passed.
        let gone = wait_for(0, refresh * 6).await;
        assert!(gone >= refresh * 2, "left after {gone:?}");
        answering.store(true, Ordering::SeqCst);
        wait_for(1, refresh * 2).await;
    }

    #[test]
    fn unsound_stats_are_refused() {
        let sound: StatsRows = serde_json::from_value(stats(1e12)).unwrap();
        assert!(sound.sound());
        let mut negative = sound.clone();
        negative.hash_rates[0].hash_rate = -1.0;
        assert!(!negative.sound());
        let mut infinite = sound;
        infinite.miners[0].best = f64::INFINITY;
        assert!(!infinite.sound());
    }

    #[tokio::test]
    async fn reads_a_members_stats_every_refresh_and_its_blocks_when_they_can_change() {
        let tip = Arc::new(AtomicU32::new(900));
        let answering = Arc::new(AtomicBool::new(true));
        let blocks_read = Arc::new(AtomicU32::new(0));
        let (pool_tip, pool_up, stats_up, counter) = (
            tip.clone(),
            answering.clone(),
            answering.clone(),
            blocks_read.clone(),
        );
        let origin = serve(
            Router::new()
                .route(
                    "/api/v1/pool",
                    get(move || {
                        let mut body = resource("regtest");
                        body["chain"]["tip_height"] = json!(pool_tip.load(Ordering::SeqCst));
                        let up = pool_up.load(Ordering::SeqCst);
                        async move {
                            if up {
                                axum::Json(body).into_response()
                            } else {
                                StatusCode::SERVICE_UNAVAILABLE.into_response()
                            }
                        }
                    }),
                )
                .route(
                    "/api/v1/stats",
                    get(move || {
                        let up = stats_up.load(Ordering::SeqCst);
                        async move {
                            if up {
                                axum::Json(stats(1e12)).into_response()
                            } else {
                                StatusCode::SERVICE_UNAVAILABLE.into_response()
                            }
                        }
                    }),
                )
                .route(
                    "/api/v1/blocks",
                    get(move || {
                        let n = counter.fetch_add(1, Ordering::SeqCst);
                        async move { axum::Json(blocks(800 + n)) }
                    }),
                ),
        )
        .await;
        let refresh = Duration::from_millis(100);
        let group = config::Group {
            name: "Group".into(),
            refresh,
            members: vec![config::Member {
                name: "stub".into(),
                url: origin,
                label: None,
                link: None,
            }],
            label: None,
            show_members: false,
        };
        let members = spawn(&group, config::Network::Regtest);
        let start = Instant::now();
        while members.reads()[0].stats.is_none() || members.reads()[0].blocks.is_empty() {
            assert!(start.elapsed() < refresh * 8, "never read");
            tokio::time::sleep(Duration::from_millis(10)).await;
        }
        let reads = &members.reads()[0];
        assert_eq!(reads.stats.as_ref().unwrap().workers, 2);
        assert_eq!(reads.blocks[0].height, 800);
        assert_eq!(reads.pool_names["solo"], "Solo");
        // Refreshes at the same tip and count do not read the blocks again.
        tokio::time::sleep(refresh * 3).await;
        assert_eq!(blocks_read.load(Ordering::SeqCst), 1);
        // A new tip does.
        tip.store(901, Ordering::SeqCst);
        tokio::time::sleep(refresh * 3).await;
        assert_eq!(blocks_read.load(Ordering::SeqCst), 2);
        assert_eq!(members.reads()[0].blocks[0].height, 801);

        // A member that stops answering keeps its blocks, and its stats stop counting with its figures.
        answering.store(false, Ordering::SeqCst);
        tokio::time::sleep(refresh * 5).await;
        let reads = &members.reads()[0];
        assert_eq!(reads.stats, None);
        assert_eq!(reads.blocks[0].height, 801);
    }
}
