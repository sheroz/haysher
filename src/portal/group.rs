//! The group's totals: this instance's figures plus each counted member's, for the stats page's Round and
//! Regions cards and `GET /api/v1/group` (API reference section 2.11), both from one model. Without
//! `show_members` it names no member; with it, it lists each instance by its label, never by a member's name
//! or URL.
//!
//! The group's blocks and stats, `GET /api/v1/group/blocks` and `GET /api/v1/group/stats` (sections 2.13 and
//! 2.14), merge this instance's lists with each member's last read, each row naming its instance the same way.
//! This instance's own lists are read through the same shapes as a member's, so the two merge alike.

use std::{cmp::Reverse, collections::HashMap};

use serde::Serialize;

use super::{
    Portal,
    blocks::{LIMIT, hash_difficulty},
    pool::Overview,
};
use crate::{
    config,
    group::{
        BlockRow, CountryRow, Figures, Members, MinerRow, RateRow, RoundStart, ShareRow, StatsRows,
    },
    pool::blocks::Finders,
    store::StoreError,
    telemetry::round,
};

/// The group resource.
#[derive(Debug, Serialize)]
pub struct GroupTotals {
    pub name: String,
    /// This instance and its members.
    pub instances: usize,
    /// Those whose figures are in the totals, this instance always among them.
    pub reporting: usize,
    pub hash_rate: f64,
    pub devices: u64,
    pub blocks_found: u64,
    /// The largest of the counted instances' best shares, each of its own round; None while none has one.
    pub round_best_share: Option<f64>,
    /// With `show_members`, each instance: this one first, then the members in config order.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub members: Option<Vec<Instance>>,
}

/// An instance as the card lists it.
#[derive(Debug, PartialEq, Serialize)]
pub struct Instance {
    pub label: String,
    /// The origin of its portal; None for this instance, or a member without one.
    pub link: Option<String>,
    /// Whether it is this instance.
    pub this: bool,
    /// Whether its figures count now; this instance always does.
    pub reporting: bool,
    /// Its figures while it is reporting.
    pub hash_rate: Option<f64>,
    pub devices: Option<u64>,
    pub blocks_found: Option<u64>,
    /// Where its round starts while it is reporting; None too from a member on a version without it.
    pub round: Option<RoundStart>,
}

impl Instance {
    fn new(
        label: String,
        link: Option<String>,
        this: bool,
        figures: Option<Figures>,
        round: Option<RoundStart>,
    ) -> Self {
        Instance {
            label,
            link,
            this,
            reporting: figures.is_some(),
            hash_rate: figures.map(|f| f.hash_rate),
            devices: figures.map(|f| f.devices),
            blocks_found: figures.map(|f| f.blocks_found),
            round: figures.and(round),
        }
    }
}

impl GroupTotals {
    /// The totals of this instance's `own` figures and those of the members `members` count now, each instance
    /// listed with where its round starts, this one's at `round`.
    pub fn of(members: &Members, own: Figures, round: RoundStart) -> Self {
        let (configured, counted) = members.counted();
        let total = counted.iter().fold(own, |sum, figures| sum + *figures);
        GroupTotals {
            name: members.name.clone(),
            instances: configured + 1,
            reporting: counted.len() + 1,
            hash_rate: total.hash_rate,
            devices: total.devices,
            blocks_found: total.blocks_found,
            round_best_share: total.round_best_share,
            members: members
                .labels
                .as_ref()
                .zip(members.listed())
                .map(|(labels, listed)| {
                    std::iter::once(Instance::new(
                        labels.own.clone(),
                        None,
                        true,
                        Some(own),
                        Some(round),
                    ))
                    .chain(listed.into_iter().map(|member| {
                        Instance::new(
                            member.label,
                            member.link,
                            false,
                            member.figures,
                            member.round,
                        )
                    }))
                    .collect()
                }),
        }
    }
}

impl Overview {
    /// The figures a member reads from this instance's pool resource.
    pub fn figures(&self) -> Figures {
        Figures {
            hash_rate: self.pools.iter().map(|pool| pool.hash_rate).sum(),
            devices: self.pools.iter().map(|pool| pool.devices as u64).sum(),
            blocks_found: self.blocks_found,
            round_best_share: self.round_best_share,
        }
    }
}

/// The instance a row of a group list came from: whether it is this one, so a page links only its own rows to
/// its own pages, and with `show_members` its label and its portal's origin; None without it, so no member is
/// named.
#[derive(Debug, Clone, PartialEq, Serialize)]
pub struct Named {
    pub label: Option<String>,
    pub link: Option<String>,
    pub this: bool,
}

/// A row of a group list: the instance's own row, the name its pool has there where the row has a pool, and
/// the instance it came from.
#[derive(Debug, Serialize)]
pub struct GroupRow<T> {
    #[serde(flatten)]
    pub row: T,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub pool_name: Option<String>,
    pub instance: Named,
}

/// The group's blocks resource.
#[derive(Debug, Serialize)]
pub struct GroupBlocks {
    pub blocks: Vec<GroupRow<BlockRow>>,
}

/// The order requested for the group's blocks.
#[derive(Clone, Copy)]
pub enum BlockOrder {
    Height,
    FoundAt,
}

/// The group's stats resource: `GET /api/v1/stats`'s shape, its lists merged.
#[derive(Debug, Serialize)]
pub struct GroupStats {
    /// Where each counted instance's round starts, this one first.
    pub rounds: Vec<GroupRow<RoundStart>>,
    pub best_shares: GroupShares,
    pub hash_rates: Vec<GroupRow<RateRow>>,
    pub miners: Vec<MinerRow>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub countries: Option<Vec<CountryRow>>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub country_min_workers: Option<usize>,
    /// Who made each country database the counted instances read, for the credits their licences ask for.
    #[serde(skip_serializing_if = "Vec::is_empty")]
    pub country_sources: Vec<String>,
    pub limits: config::Stats,
    pub fleets: u64,
    pub workers: u64,
}

#[derive(Debug, Serialize)]
pub struct GroupShares {
    pub round: Vec<GroupRow<ShareRow>>,
    pub last_24h: Vec<GroupRow<ShareRow>>,
}

/// One instance's part of a group list: who it is, and its pools' names by id.
struct Part<'a> {
    instance: Named,
    pool_names: &'a HashMap<String, String>,
}

impl Part<'_> {
    fn row<T>(&self, row: T, pool: Option<&str>) -> GroupRow<T> {
        GroupRow {
            row,
            pool_name: pool.map(|id| {
                self.pool_names
                    .get(id)
                    .cloned()
                    .unwrap_or_else(|| id.to_owned())
            }),
            instance: self.instance.clone(),
        }
    }
}

/// Each instance as group lists name it, this one first, then the members in config order.
fn named(members: &Members) -> Vec<Named> {
    let count = members.counted().0 + 1;
    (0..count)
        .map(|n| {
            let (label, link) = match (&members.labels, n) {
                (None, _) => (None, None),
                (Some(labels), 0) => (Some(labels.own.clone()), None),
                (Some(labels), n) => {
                    let (label, link) = &labels.members[n - 1];
                    (Some(label.clone()), link.clone())
                }
            };
            Named {
                label,
                link,
                this: n == 0,
            }
        })
        .collect()
}

/// `lists`, one an instance in instance order, merged by `key`, highest first, ties in instance order, and cut
/// to `max`.
fn merged<T>(
    lists: impl IntoIterator<Item = Vec<GroupRow<T>>>,
    key: impl Fn(&T) -> f64,
    max: usize,
) -> Vec<GroupRow<T>> {
    let mut rows: Vec<GroupRow<T>> = lists.into_iter().flatten().collect();
    rows.sort_by(|a, b| key(&b.row).total_cmp(&key(&a.row)));
    rows.truncate(max);
    rows
}

/// During a rolling upgrade, a single unknown time keeps the entire list in height order.
fn merged_blocks(
    mut rows: Vec<GroupRow<BlockRow>>,
    order: BlockOrder,
    limit: u32,
) -> Vec<GroupRow<BlockRow>> {
    if matches!(order, BlockOrder::FoundAt) && rows.iter().all(|row| row.row.found_at.is_some()) {
        rows.sort_by_key(|row| Reverse((row.row.found_at, row.row.height)));
    } else {
        rows.sort_by_key(|row| Reverse(row.row.height));
    }
    rows.truncate(limit as usize);
    rows
}

/// Miner types summed across instances regardless of case: the first `max` by hashrate, the rest with each
/// instance's "Other", then "Unknown". A type is spelt as the first instance listing it spells it.
fn summed_miners<'a>(lists: impl IntoIterator<Item = &'a [MinerRow]>, max: usize) -> Vec<MinerRow> {
    let mut types: HashMap<Option<String>, MinerRow> = HashMap::new();
    let mut other: Option<MinerRow> = None;
    let mut unknown: Option<MinerRow> = None;
    let add = |sum: &mut MinerRow, row: &MinerRow| {
        sum.workers += row.workers;
        sum.hash_rate += row.hash_rate;
        sum.best = sum.best.max(row.best);
    };
    let fresh = |kind: &str, miner: Option<String>| MinerRow {
        kind: kind.to_owned(),
        miner,
        workers: 0,
        hash_rate: 0.0,
        best: 0.0,
    };
    for row in lists.into_iter().flatten() {
        let sum = match (row.kind.as_str(), &row.miner) {
            ("type", Some(miner)) => types
                .entry(round::type_key(Some(miner)))
                .or_insert_with(|| fresh("type", Some(miner.clone()))),
            ("unknown", _) => unknown.get_or_insert_with(|| fresh("unknown", None)),
            _ => other.get_or_insert_with(|| fresh("other", None)),
        };
        add(sum, row);
    }
    let mut named: Vec<(Option<String>, MinerRow)> = types.into_iter().collect();
    named.sort_by(|(a, x), (b, y)| {
        y.hash_rate
            .total_cmp(&x.hash_rate)
            .then(y.workers.cmp(&x.workers))
            .then_with(|| a.cmp(b))
    });
    let folded: Vec<(Option<String>, MinerRow)> = named.split_off(named.len().min(max));
    for (_, row) in folded {
        add(other.get_or_insert_with(|| fresh("other", None)), &row);
    }
    named
        .into_iter()
        .map(|(_, row)| row)
        .chain(other)
        .chain(unknown)
        .collect()
}

/// Countries summed across instances by code: the first `max` by workers, the rest with each instance's
/// "Elsewhere", then "Unknown". A country under one instance's minimum stays in its "Elsewhere".
fn summed_countries<'a>(
    lists: impl IntoIterator<Item = &'a [CountryRow]>,
    max: usize,
) -> Vec<CountryRow> {
    let mut known: HashMap<String, CountryRow> = HashMap::new();
    let mut elsewhere: Option<CountryRow> = None;
    let mut unknown: Option<CountryRow> = None;
    let fresh = |kind: &str| CountryRow {
        kind: kind.to_owned(),
        country: None,
        name: None,
        workers: 0,
        hash_rate: 0.0,
    };
    for row in lists.into_iter().flatten() {
        let sum = match (row.kind.as_str(), &row.country) {
            ("country", Some(code)) => known.entry(code.clone()).or_insert_with(|| CountryRow {
                country: Some(code.clone()),
                name: row.name.clone(),
                ..fresh("country")
            }),
            ("unknown", _) => unknown.get_or_insert_with(|| fresh("unknown")),
            _ => elsewhere.get_or_insert_with(|| fresh("elsewhere")),
        };
        sum.workers += row.workers;
        sum.hash_rate += row.hash_rate;
    }
    let mut shown: Vec<CountryRow> = known.into_values().collect();
    shown.sort_by(|x, y| {
        y.workers
            .cmp(&x.workers)
            .then(y.hash_rate.total_cmp(&x.hash_rate))
            .then_with(|| x.country.cmp(&y.country))
    });
    for row in shown.split_off(shown.len().min(max)) {
        let sum = elsewhere.get_or_insert_with(|| fresh("elsewhere"));
        sum.workers += row.workers;
        sum.hash_rate += row.hash_rate;
    }
    shown.into_iter().chain(elsewhere).chain(unknown).collect()
}

impl GroupStats {
    /// The group's stats from each counted instance's, this one's first, each with its part.
    fn of(
        parts: Vec<(Part, StatsRows)>,
        limits: config::Stats,
        country_min_workers: Option<usize>,
    ) -> Self {
        let shares = |pick: fn(&StatsRows) -> &Vec<ShareRow>, max| {
            merged(
                parts.iter().map(|(part, stats)| {
                    pick(stats)
                        .iter()
                        .map(|row| part.row(row.clone(), Some(&row.pool)))
                        .collect()
                }),
                |row: &ShareRow| row.best,
                max,
            )
        };
        let mut country_sources: Vec<String> = Vec::new();
        for (_, stats) in &parts {
            if let Some(source) = &stats.country_source
                && !country_sources.contains(source)
            {
                country_sources.push(source.clone());
            }
        }
        let with_countries: Vec<&[CountryRow]> = parts
            .iter()
            .filter_map(|(_, stats)| stats.countries.as_deref())
            .collect();
        GroupStats {
            rounds: parts
                .iter()
                .map(|(part, stats)| part.row(stats.round, None))
                .collect(),
            best_shares: GroupShares {
                round: shares(|stats| &stats.best_shares.round, limits.best_shares_round),
                last_24h: shares(|stats| &stats.best_shares.last_24h, limits.best_shares_24h),
            },
            hash_rates: merged(
                parts.iter().map(|(part, stats)| {
                    stats
                        .hash_rates
                        .iter()
                        .map(|row| part.row(row.clone(), None))
                        .collect()
                }),
                |row: &RateRow| row.hash_rate,
                limits.hash_rates,
            ),
            miners: summed_miners(
                parts.iter().map(|(_, stats)| stats.miners.as_slice()),
                limits.miner_types,
            ),
            countries: (!with_countries.is_empty())
                .then(|| summed_countries(with_countries, limits.countries)),
            country_min_workers,
            country_sources,
            limits,
            fleets: parts.iter().map(|(_, stats)| stats.fleets).sum(),
            workers: parts.iter().map(|(_, stats)| stats.workers).sum(),
        }
    }
}

impl Portal {
    /// The group's totals now, this instance's figures read as the overview reads them; None without
    /// `[group]`.
    pub async fn group_totals(&self) -> Result<Option<GroupTotals>, StoreError> {
        let Some(members) = &self.group else {
            return Ok(None);
        };
        let overview = self.overview(None).await?;
        let round = RoundStart {
            started_at: overview.round.started_at,
            since_block: overview.round.since_block,
        };
        Ok(Some(GroupTotals::of(members, overview.figures(), round)))
    }

    /// This instance's pools' names by id.
    fn pool_names(&self) -> HashMap<String, String> {
        self.pools
            .iter()
            .map(|pool| (pool.id.to_string(), pool.name.clone()))
            .collect()
    }

    /// This instance's and each member's last blocks, ordered before limiting, with ties in instance order.
    /// None without `[group]`.
    pub async fn group_blocks(
        &self,
        limit: u32,
        order: BlockOrder,
    ) -> Result<Option<GroupBlocks>, StoreError> {
        let Some(members) = &self.group else {
            return Ok(None);
        };
        let own: Vec<BlockRow> = serde_json::to_value(self.blocks(Finders::All, LIMIT).await?)
            .and_then(serde_json::from_value)
            .expect("a block reads as a member's does");
        let own_names = self.pool_names();
        let reads = members.reads();
        let names = named(members);
        let rows = std::iter::once((own, &own_names))
            .chain(
                reads
                    .iter()
                    .map(|read| (read.blocks.clone(), &read.pool_names)),
            )
            .zip(names)
            .flat_map(|((blocks, pool_names), instance)| {
                let part = Part {
                    instance,
                    pool_names,
                };
                blocks.into_iter().map(move |mut block| {
                    // A member on an older release sends no hash difficulty; its hash gives it.
                    if block.hash_difficulty.is_none() {
                        block.hash_difficulty = block.hash.parse().ok().map(hash_difficulty);
                    }
                    let pool = block.pool.clone();
                    part.row(block, Some(&pool))
                })
            })
            .collect();
        Ok(Some(GroupBlocks {
            blocks: merged_blocks(rows, order, limit),
        }))
    }

    /// The group's stats: this instance's and each counted member's; None without `[group]`.
    pub fn group_stats(&self) -> Option<GroupStats> {
        let members = self.group.as_ref()?;
        let own: StatsRows = serde_json::to_value(self.stats())
            .and_then(serde_json::from_value)
            .expect("the stats read as a member's do");
        let own_names = self.pool_names();
        let reads = members.reads();
        let parts = std::iter::once((Some(own), &own_names))
            .chain(
                reads
                    .iter()
                    .map(|read| (read.stats.clone(), &read.pool_names)),
            )
            .zip(named(members))
            .filter_map(|((stats, pool_names), instance)| {
                Some((
                    Part {
                        instance,
                        pool_names,
                    },
                    stats?,
                ))
            })
            .collect();
        Some(GroupStats::of(
            parts,
            self.stats_limits,
            self.geo.as_ref().map(|_| self.country_min_workers),
        ))
    }
}

#[cfg(test)]
mod tests {
    use std::time::{Duration, Instant};

    use super::*;
    use crate::group::Labels;

    fn figures(hash_rate: f64, devices: u64, blocks_found: u64) -> Figures {
        Figures {
            hash_rate,
            devices,
            blocks_found,
            round_best_share: None,
        }
    }

    #[test]
    fn adds_the_instance_and_each_counted_member() {
        let refresh = Duration::from_secs(30);
        let now = Instant::now();
        let members = Members::holding(
            "Haysher Group",
            refresh,
            vec![
                Some((figures(2e12, 3, 4), now - refresh)),
                // Its last answer is three refreshes old, and no longer counts.
                Some((figures(9e12, 9, 9), now - refresh * 3)),
                // Never answered.
                None,
            ],
        );
        let totals = GroupTotals::of(&members, figures(1e12, 1, 2), RoundStart::default());
        assert_eq!(totals.name, "Haysher Group");
        assert_eq!((totals.instances, totals.reporting), (4, 2));
        assert_eq!(
            (totals.hash_rate, totals.devices, totals.blocks_found),
            (3e12, 4, 6)
        );
    }

    #[test]
    fn lists_each_instance_by_label_with_show_members() {
        let refresh = Duration::from_secs(30);
        let now = Instant::now();
        let answers = vec![Some((figures(2e12, 3, 4), now - refresh)), None];
        let plain = GroupTotals::of(
            &Members::holding("Group", refresh, answers.clone()),
            figures(1e12, 1, 2),
            RoundStart::default(),
        );
        assert_eq!(
            plain.members, None,
            "without show_members, no member is named"
        );
        assert!(
            !serde_json::to_string(&plain).unwrap().contains("members"),
            "nor is the key sent"
        );

        let started = |at, block| RoundStart {
            started_at: Some(at),
            since_block: block,
        };
        let members = Members::holding("Group", refresh, answers)
            .labelled(Labels {
                own: "US East".into(),
                members: vec![
                    (
                        "Second site".into(),
                        Some("https://pool.example.com".into()),
                    ),
                    ("Japan".into(), None),
                ],
            })
            .rounded(0, started(1_700_000_100, Some(899)))
            // Its round was read once, but it does not report now.
            .rounded(1, started(1_700_000_200, None));
        let totals = GroupTotals::of(&members, figures(1e12, 1, 2), started(1_700_000_000, None));
        assert_eq!(
            totals.members.unwrap(),
            [
                Instance::new(
                    "US East".into(),
                    None,
                    true,
                    Some(figures(1e12, 1, 2)),
                    Some(started(1_700_000_000, None))
                ),
                Instance::new(
                    "Second site".into(),
                    Some("https://pool.example.com".into()),
                    false,
                    Some(figures(2e12, 3, 4)),
                    Some(started(1_700_000_100, Some(899)))
                ),
                Instance {
                    label: "Japan".into(),
                    link: None,
                    this: false,
                    reporting: false,
                    hash_rate: None,
                    devices: None,
                    blocks_found: None,
                    round: None,
                },
            ]
        );
    }

    #[test]
    fn with_no_member_counted_the_totals_are_the_instances_own() {
        let members = Members::holding("Group", Duration::from_secs(30), vec![None]);
        let totals = GroupTotals::of(&members, figures(1e12, 1, 2), RoundStart::default());
        assert_eq!((totals.instances, totals.reporting), (2, 1));
        assert_eq!(
            (totals.hash_rate, totals.devices, totals.blocks_found),
            (1e12, 1, 2)
        );
    }

    fn share(address: &str, best: f64) -> ShareRow {
        ShareRow {
            short_address: Some(address.into()),
            best,
            miner: Some("bitaxe".into()),
            hash_rate: Some(1.2e12),
            pool: "solo".into(),
            at: 1_700_000_000,
        }
    }

    fn miner(kind: &str, name: Option<&str>, workers: u64, hash_rate: f64, best: f64) -> MinerRow {
        MinerRow {
            kind: kind.into(),
            miner: name.map(Into::into),
            workers,
            hash_rate,
            best,
        }
    }

    fn country(kind: &str, code: Option<&str>, workers: u64) -> CountryRow {
        CountryRow {
            kind: kind.into(),
            country: code.map(Into::into),
            name: code.map(|code| format!("{code} land")),
            workers,
            hash_rate: workers as f64,
        }
    }

    fn block(height: u32) -> BlockRow {
        BlockRow {
            height,
            found_at: Some(1_798_761_598),
            hash: format!("{height:064x}"),
            pool: "solo".into(),
            transport: Some("V1".into()),
            finder: None,
            miner: None,
            status: "confirmed_immature".into(),
            finder_sats: None,
            pool_sats: None,
            allocated_sats: None,
            blocks_to_maturity: Some(42),
            hash_rate: None,
            hash_difficulty: None,
            network_difficulty: None,
            finder_short_address: None,
        }
    }

    #[test]
    fn blocks_sort_by_recorded_second_then_height_unless_a_time_is_missing() {
        let rows = |old_member: bool| {
            [
                (10, Some(998), true),
                (11, Some(998), true),
                (11, Some(998), false),
                (9, Some(999), false),
                (12, (!old_member).then_some(997), false),
            ]
            .map(|(height, found_at, this)| GroupRow {
                row: BlockRow {
                    found_at,
                    ..block(height)
                },
                pool_name: None,
                instance: Named {
                    label: None,
                    link: None,
                    this,
                },
            })
            .into()
        };
        let top = merged_blocks(rows(false), BlockOrder::FoundAt, 1);
        assert_eq!(top[0].row.height, 9);
        let ranked = merged_blocks(rows(false), BlockOrder::FoundAt, 5);
        assert_eq!(
            ranked
                .iter()
                .map(|row| (row.row.height, row.instance.this))
                .collect::<Vec<_>>(),
            [(9, false), (11, true), (11, false), (10, true), (12, false)],
        );
        let mixed = merged_blocks(rows(true), BlockOrder::FoundAt, 2);
        assert_eq!(mixed[0].row.height, 12);
        assert_eq!(mixed[0].row.found_at, None);
        assert_eq!((mixed[1].row.height, mixed[1].instance.this), (11, true));
    }

    fn labelled(members: Members) -> Members {
        members.labelled(Labels {
            own: "US East".into(),
            members: vec![("Europe".into(), Some("https://eu.example.com".into()))],
        })
    }

    #[test]
    fn a_members_stats_count_as_its_figures_do_and_its_blocks_stay() {
        let refresh = Duration::from_secs(30);
        let now = Instant::now();
        let members = Members::holding("Group", refresh, vec![None, None])
            .read(
                0,
                vec![block(5)],
                Some((StatsRows::default(), now - refresh)),
                &[("solo", "Solo")],
            )
            .read(
                1,
                vec![block(7)],
                Some((StatsRows::default(), now - refresh * 3)),
                &[],
            );
        let reads = members.reads();
        assert!(reads[0].stats.is_some());
        assert_eq!(reads[1].stats, None, "three refreshes old");
        assert_eq!(reads[1].blocks, [block(7)], "a found block stays listed");
        assert_eq!(reads[0].pool_names["solo"], "Solo");
    }

    #[test]
    fn lists_merge_highest_first_with_ties_in_instance_order_and_stop_at_the_limit() {
        let names = HashMap::from([("solo".to_owned(), "Solo".to_owned())]);
        let none = HashMap::new();
        let members = labelled(Members::holding(
            "Group",
            Duration::from_secs(30),
            vec![None],
        ));
        let instances = named(&members);
        let own = Part {
            instance: instances[0].clone(),
            pool_names: &names,
        };
        let member = Part {
            instance: instances[1].clone(),
            pool_names: &none,
        };
        let row = |part: &Part, height| part.row(block(height), Some("solo"));
        let rows = merged_blocks(
            vec![
                row(&own, 10),
                row(&own, 8),
                row(&member, 10),
                row(&member, 9),
                row(&member, 1),
            ],
            BlockOrder::Height,
            4,
        );
        let summary: Vec<(u32, &str, Option<&str>)> = rows
            .iter()
            .map(|row| {
                (
                    row.row.height,
                    row.instance.label.as_deref().unwrap(),
                    row.pool_name.as_deref(),
                )
            })
            .collect();
        assert_eq!(
            summary,
            [
                (10, "US East", Some("Solo")),
                (10, "Europe", Some("solo")),
                (9, "Europe", Some("solo")),
                (8, "US East", Some("Solo")),
            ],
            "a member's pool unnamed there shows its id"
        );
        assert_eq!(
            rows[1].instance.link.as_deref(),
            Some("https://eu.example.com")
        );
        assert!(rows[0].instance.this && !rows[1].instance.this);

        let plain = Members::holding("Group", Duration::from_secs(30), vec![None]);
        let unlabelled = |this| Named {
            label: None,
            link: None,
            this,
        };
        assert_eq!(
            named(&plain),
            [unlabelled(true), unlabelled(false)],
            "without show_members, no instance is named, but each row says whether it is this one"
        );
    }

    #[test]
    fn miner_types_sum_regardless_of_case_and_fold_past_the_limit() {
        let us = [
            miner("type", Some("bitaxe"), 2, 4.0, 10.0),
            miner("type", Some("Avalon"), 1, 3.0, 0.0),
            miner("other", None, 1, 1.0, 7.0),
            miner("unknown", None, 1, 0.5, 0.0),
        ];
        let eu = [
            miner("type", Some("BitAxe"), 3, 6.0, 20.0),
            miner("type", Some("nerdqaxe"), 1, 2.0, 30.0),
            miner("unknown", None, 2, 1.0, 1.0),
        ];
        let rows = summed_miners([us.as_slice(), eu.as_slice()], 2);
        assert_eq!(
            rows,
            [
                miner("type", Some("bitaxe"), 5, 10.0, 20.0),
                miner("type", Some("Avalon"), 1, 3.0, 0.0),
                miner("other", None, 2, 3.0, 30.0),
                miner("unknown", None, 3, 1.5, 1.0),
            ],
            "spelt as the first instance spells it; nerdqaxe folds into Other"
        );
        assert_eq!(
            rows.iter().map(|row| row.workers).sum::<u64>(),
            11,
            "every worker counted once"
        );
    }

    #[test]
    fn countries_sum_by_code_and_keep_each_instances_elsewhere() {
        let us = [
            country("country", Some("US"), 4),
            country("elsewhere", None, 2),
        ];
        let eu = [
            country("country", Some("TR"), 3),
            country("country", Some("US"), 1),
            country("country", Some("DE"), 1),
            country("unknown", None, 1),
        ];
        let rows = summed_countries([us.as_slice(), eu.as_slice()], 2);
        let summary: Vec<(&str, Option<&str>, u64)> = rows
            .iter()
            .map(|row| (row.kind.as_str(), row.country.as_deref(), row.workers))
            .collect();
        assert_eq!(
            summary,
            [
                ("country", Some("US"), 5),
                ("country", Some("TR"), 3),
                ("elsewhere", None, 3),
                ("unknown", None, 1),
            ]
        );
    }

    #[test]
    fn the_group_stats_merge_each_counted_instances() {
        let names = HashMap::from([("solo".to_owned(), "Solo".to_owned())]);
        let members = labelled(Members::holding(
            "Group",
            Duration::from_secs(30),
            vec![None],
        ));
        let instances = named(&members);
        let stats = |best: Vec<ShareRow>, workers, source: Option<&str>| StatsRows {
            round: RoundStart {
                started_at: Some(1_700_000_000 + workers),
                since_block: None,
            },
            best_shares: crate::group::ShareLists {
                round: best,
                last_24h: vec![],
            },
            hash_rates: vec![RateRow {
                short_address: Some("bc1qaa…aaaa".into()),
                hash_rate: workers as f64,
                estimating: false,
                workers,
            }],
            miners: vec![miner("type", Some("bitaxe"), workers, workers as f64, 1.0)],
            countries: source.map(|_| vec![country("country", Some("TR"), workers)]),
            country_source: source.map(Into::into),
            fleets: 1,
            workers,
        };
        let group = GroupStats::of(
            vec![
                (
                    Part {
                        instance: instances[0].clone(),
                        pool_names: &names,
                    },
                    stats(vec![share("bc1qaa…aaaa", 5.0)], 2, None),
                ),
                (
                    Part {
                        instance: instances[1].clone(),
                        pool_names: &names,
                    },
                    stats(
                        vec![share("bc1qaa…aaaa", 9.0), share("bc1qbb…bbbb", 1.0)],
                        3,
                        Some("dbip"),
                    ),
                ),
            ],
            config::Stats::default(),
            None,
        );
        assert_eq!(
            (group.fleets, group.workers),
            (2, 5),
            "a fleet on two instances counts on each"
        );
        assert_eq!(group.rounds.len(), 2);
        assert_eq!(group.rounds[1].row.started_at, Some(1_700_000_003));
        let bests: Vec<(f64, &str)> = group
            .best_shares
            .round
            .iter()
            .map(|row| (row.row.best, row.instance.label.as_deref().unwrap()))
            .collect();
        assert_eq!(bests, [(9.0, "Europe"), (5.0, "US East"), (1.0, "Europe")]);
        assert_eq!(
            group.best_shares.round[0].pool_name.as_deref(),
            Some("Solo")
        );
        assert_eq!(group.hash_rates[0].row.hash_rate, 3.0);
        assert_eq!(group.miners, [miner("type", Some("bitaxe"), 5, 5.0, 1.0)]);
        assert_eq!(group.countries.as_ref().unwrap()[0].workers, 3);
        assert_eq!(group.country_sources, ["dbip"]);

        let json = serde_json::to_value(&group).unwrap();
        assert!(
            json["hash_rates"][0].get("pool_name").is_none(),
            "a row without a pool names none"
        );
        assert_eq!(json["rounds"][0]["instance"]["label"], "US East");
        assert_eq!(
            json["best_shares"]["round"][0]["short_address"],
            "bc1qaa…aaaa"
        );
    }
}
