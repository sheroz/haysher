//! One device as the worker and fleet pages show it: its live values when telemetry holds it, and
//! what the rollups and fleets record, read together. A device telemetry no longer holds, after a restart or
//! once idle, shows as offline with its best share and last share from the rollups; the two sources are never
//! blended into one number.

use std::{
    collections::HashMap,
    sync::{Arc, Mutex},
    time::SystemTime,
};

use bitcoin::Target;
use serde::Serialize;

use super::{
    Portal,
    api::{Figure, Lacking, Rates},
    figures::Odds,
};
use crate::{
    mining::{
        pool::{Pool, PoolId},
        target,
    },
    node::template::Work,
    pool::blocks,
    store::{Reader, StoreError},
    stratum::Transport,
    telemetry::{
        Live, Status, Telemetry,
        handle::Handle,
        rollup::{self, History, Rate, Windows},
        unix,
    },
};

/// What the portal knows of a device that has mined here.
pub struct Device {
    pub handle: Handle,
    pub live: Option<Live>,
    pub history: Option<History>,
    pub windows: Windows,
    pub best_share_24h: Option<f64>,
    /// Blocks it found, the node's refusals aside.
    pub blocks: u64,
    /// Its accepted and refused shares since it first mined here: the store's totals and the shares
    /// telemetry has not written yet.
    accepted: u64,
    rejected: u64,
}

impl Device {
    pub fn pool(&self) -> &PoolId {
        match (&self.live, &self.history) {
            (Some(live), _) => &live.pool,
            (None, Some(history)) => &history.pool,
            (None, None) => unreachable!("a device has one or the other"),
        }
    }

    pub fn transports(&self) -> Vec<Transport> {
        match (&self.live, &self.history) {
            (Some(live), _) => live.transports.clone(),
            (None, Some(history)) => history.transport.into_iter().collect(),
            (None, None) => Vec::new(),
        }
    }

    pub fn connections(&self) -> usize {
        self.live.as_ref().map_or(0, |live| live.connections)
    }

    /// Unix seconds of the last accepted share.
    pub fn last_share(&self) -> Option<u64> {
        let history = self.history.as_ref().and_then(|h| h.last_share);
        match &self.live {
            Some(live) => live.last_share.map(|(at, _)| unix(at)).or(history),
            None => history,
        }
    }

    pub fn difficulty(&self) -> Option<f64> {
        self.live.as_ref()?.difficulty
    }

    pub fn last_accepted(&self) -> Option<(SystemTime, f64)> {
        self.live.as_ref()?.last_share
    }

    /// Unix seconds when it was last seen: from telemetry while it holds the device, and from the store after.
    pub fn last_seen(&self) -> u64 {
        match (&self.live, &self.history) {
            (Some(live), _) => unix(live.last_seen),
            (None, Some(history)) => history.last_seen,
            (None, None) => 0,
        }
    }

    pub fn status(&self, now: u64) -> Status {
        Status::new(
            self.connections() > 0,
            self.last_share(),
            self.last_seen(),
            now,
        )
    }

    pub fn best_share(&self) -> f64 {
        let history = self.history.as_ref().map_or(0.0, |h| h.best_share);
        self.live
            .as_ref()
            .map_or(history, |live| live.best_share.max(history))
    }

    /// The hashrate over the last 10 minutes, from telemetry. After the engine restarted, telemetry fills its
    /// window afresh while the device's stored run goes on, so until it has filled, the rollups' 10 minutes stand
    /// in once they have: up to a period older, and without the shares of the period the engine stopped in.
    pub fn rate(&self) -> Rate {
        match &self.live {
            Some(live) if live.estimating && !self.windows.ten_minutes.estimating => {
                self.windows.ten_minutes
            }
            Some(live) => Rate {
                hash_rate: live.hash_rate,
                estimating: live.estimating,
                span_secs: live.span.as_secs(),
                shares: live.shares,
            },
            None => Rate::NONE,
        }
    }

    /// The hashrate over the last minute, from telemetry.
    pub fn minute_rate(&self) -> Rate {
        match &self.live {
            Some(live) => Rate {
                hash_rate: live.minute_hash_rate,
                estimating: live.minute_estimating,
                span_secs: live.minute_span.as_secs(),
                shares: live.minute_shares,
            },
            None => Rate::NONE,
        }
    }

    /// Unix seconds when it first connected here, from its fleet row.
    pub fn first_seen(&self) -> Option<u64> {
        self.history.as_ref().and_then(|h| h.first_seen)
    }

    /// Unix seconds when its current session began; none while disconnected.
    pub fn connected_since(&self) -> Option<u64> {
        self.live
            .as_ref()
            .and_then(|live| live.connected_since)
            .map(unix)
    }

    pub fn accepted(&self) -> u64 {
        self.accepted
    }

    pub fn rejected(&self) -> u64 {
        self.rejected
    }
}

/// The network the current template mines on.
pub struct Chain {
    /// The height of the block the template builds.
    pub height: u32,
    pub difficulty: f64,
}

/// The portal's reader serializes batches. Cache only the current period, including
/// negative results. A commit during that period changes the worker's through stamp.
#[derive(Default)]
pub struct DailyBests(Mutex<Day>);

#[derive(Default)]
struct Day {
    until: u64,
    values: HashMap<Handle, (u64, Option<f64>)>,
}

impl DailyBests {
    fn get(
        &self,
        handle: Handle,
        until: u64,
        through: u64,
        read: impl FnOnce() -> rusqlite::Result<Option<f64>>,
    ) -> rusqlite::Result<Option<f64>> {
        {
            let mut day = self.0.lock().unwrap();
            if day.until != until {
                day.until = until;
                day.values.clear();
            }
            if let Some(&(stamp, value)) = day.values.get(&handle)
                && stamp == through
            {
                return Ok(value);
            }
        }
        let value = read()?;
        let mut day = self.0.lock().unwrap();
        if day.until == until && (day.values.len() < 8192 || day.values.contains_key(&handle)) {
            day.values.insert(handle, (through, value));
        }
        Ok(value)
    }
}

/// The devices among `handles` that have mined here, in the same order, from the store and from telemetry, whose
/// rollup periods last `period` seconds.
async fn devices(
    reader: &Reader,
    telemetry: &Telemetry,
    period: u64,
    daily: Arc<DailyBests>,
    handles: Vec<Handle>,
) -> Result<Vec<Device>, StoreError> {
    let now = unix(SystemTime::now());
    let until = now - now % period;
    let stored = reader
        .read(move |connection| {
            let snapshot = connection.unchecked_transaction()?;
            let connection = &snapshot;
            handles
                .into_iter()
                .map(|handle| {
                    let totals = rollup::totals(connection, handle)?;
                    let history = rollup::history(connection, handle, period)?;
                    // Unknown handles have no rollups and should never occupy cache space.
                    let best = if history.is_some() {
                        daily.get(handle, until, totals.through, || {
                            rollup::best_day(connection, handle, until)
                        })?
                    } else {
                        None
                    };
                    Ok((
                        handle,
                        history,
                        rollup::windows(connection, handle, now, period)?,
                        blocks::found_by(connection, handle)?,
                        totals,
                        best,
                    ))
                })
                .collect::<rusqlite::Result<Vec<_>>>()
        })
        .await?;
    Ok(stored
        .into_iter()
        .filter_map(
            |(handle, history, windows, blocks, totals, best_share_24h)| {
                let live = telemetry.live(handle);
                let (accepted, rejected) = telemetry.unflushed(handle, totals.through);
                (live.is_some() || history.is_some()).then_some(Device {
                    handle,
                    live,
                    history,
                    windows,
                    best_share_24h,
                    blocks,
                    accepted: totals.accepted + accepted,
                    rejected: totals.rejected + rejected,
                })
            },
        )
        .collect())
}

impl Portal {
    /// The devices among `handles` that have mined here, in the same order.
    pub async fn devices(&self, handles: Vec<Handle>) -> Result<Vec<Device>, StoreError> {
        devices(
            &self.reader,
            &self.telemetry,
            self.rollup_secs,
            self.daily.clone(),
            handles,
        )
        .await
    }

    /// The device `handle` names, or None if it never mined here.
    pub async fn device(&self, handle: Handle) -> Result<Option<Device>, StoreError> {
        Ok(self.devices(vec![handle]).await?.pop())
    }

    /// The current template's height and network difficulty; none during an outage.
    pub fn chain(&self) -> Option<Chain> {
        match &*self.work.borrow() {
            Work::Template(template) => Some(Chain {
                height: template.block.height,
                difficulty: target::difficulty(Target::from_compact(template.block.bits)),
            }),
            Work::None => None,
        }
    }
}

/// The figures of solo mining: the odds of a block, and the best share's scale.
#[derive(Debug, Clone, Serialize)]
pub struct Solo {
    /// The odds over a day, a month, and a year, and the waits; or why there are none.
    pub odds: Figure<Chances>,
    /// While the day's hashrate is estimating, so are the odds: they then take a shorter window's rate.
    pub estimating: bool,
    /// The best share as a fraction of the network difficulty; None during an outage.
    pub best_vs_network: Option<f64>,
    /// In a pool that pays its finder only a part of a block, the rest to the pool output: the odds are of
    /// that payout.
    pub finder_payout: bool,
}

/// The chance of a block over a day, a month, and a year, and the waits for one, in seconds.
#[derive(Debug, Clone, Copy, Serialize)]
pub struct Chances {
    pub day: f64,
    pub month: f64,
    pub year: f64,
    pub median_wait_secs: f64,
    pub average_wait_secs: f64,
}

/// The hashrate the odds take from `rates`: the longest complete window of those the portal shows, the hour,
/// the last 10 minutes, and the last minute, so the odds always match a figure on the page. None in the device's
/// first minute, when no window is complete and the minute's figure still rises from 0. The day is left out: it
/// would count a device's downtime, and read nothing for a day after any pause.
pub fn odds_rate(rates: &Rates) -> Rate {
    [rates.hour, rates.ten_minutes, rates.minute]
        .into_iter()
        .find(|rate| !rate.estimating)
        .unwrap_or(Rate::NONE)
}

impl Solo {
    /// From the hashrates `rates` (as [`odds_rate`] takes them) and the best share of a device mining in
    /// `pool`, against the current template; None in a pool that cannot pay a finder, or one no longer
    /// configured, which mines no more.
    pub fn of(
        pool: Option<&Pool>,
        rates: &Rates,
        best_share: f64,
        chain: Option<&Chain>,
    ) -> Option<Self> {
        let pool = pool.filter(|pool| pool.can_pay_finder())?;
        let odds = match chain {
            None => Figure::missing(Lacking::Template),
            Some(chain) => match Odds::new(odds_rate(rates).hash_rate, chain.difficulty) {
                None => Figure::missing(Lacking::HashRate),
                Some(odds) => Figure::Known(Chances {
                    day: odds.day,
                    month: odds.month,
                    year: odds.year,
                    median_wait_secs: odds.median,
                    average_wait_secs: odds.average,
                }),
            },
        };
        Some(Solo {
            odds,
            // Until the odds take the hour: a shorter window moves more.
            estimating: rates.hour.estimating,
            best_vs_network: chain.map(|chain| best_share / chain.difficulty),
            finder_payout: pool.can_pay_pool(),
        })
    }
}

/// The four windows of a device's hashrate: from telemetry over 1 and 10 minutes, the rollups standing in for the
/// 10 minutes after a restart ([`Device::rate`]), and from the rollups over the hour and the day.
pub fn rates(device: &Device) -> Rates {
    Rates {
        minute: device.minute_rate(),
        ten_minutes: device.rate(),
        hour: device.windows.hour,
        day: device.windows.day,
    }
}

#[cfg(test)]
mod tests {
    use std::time::{Duration, Instant};

    use super::*;
    use crate::{
        config::{PPM, Portion},
        mining::pool::tests::{id, paying},
        store::{DATABASE, Store},
        telemetry::{Reject, WINDOW, rollup::write},
    };

    #[test]
    fn day_cache_rechecks_after_commit_or_rollover_even_when_idle() {
        let cache = DailyBests::default();
        let a = "aaaaaaaaaaaaaaaa".parse().unwrap();
        assert_eq!(cache.get(a, 60, 0, || Ok(None)).unwrap(), None);
        cache.get(a, 60, 0, || panic!("cached absence")).unwrap();
        assert_eq!(cache.get(a, 60, 60, || Ok(Some(9.0))).unwrap(), Some(9.0));
        cache.get(a, 60, 60, || panic!("cached record")).unwrap();
        assert!(
            cache
                .get(a, 120, 60, || Err(rusqlite::Error::InvalidQuery))
                .is_err()
        );
        assert_eq!(cache.get(a, 120, 60, || Ok(None)).unwrap(), None);
    }

    fn rate(hash_rate: f64, estimating: bool) -> Rate {
        Rate {
            hash_rate,
            estimating,
            span_secs: 600,
            shares: 60,
        }
    }

    fn windows(hour: Rate, ten_minutes: Rate, minute: Rate) -> Rates {
        Rates {
            minute,
            ten_minutes,
            hour,
            day: rate(0.3e12, true),
        }
    }

    #[test]
    fn the_odds_step_through_the_windows_the_page_shows() {
        let first_minute = windows(Rate::NONE, rate(1.1e12, true), rate(0.4e12, true));
        assert_eq!(odds_rate(&first_minute), Rate::NONE);
        let minute = windows(Rate::NONE, rate(1.1e12, true), rate(1.2e12, false));
        assert_eq!(odds_rate(&minute), rate(1.2e12, false));
        let ten = windows(rate(1.0e12, true), rate(1.1e12, false), rate(1.2e12, false));
        assert_eq!(odds_rate(&ten), rate(1.1e12, false));
        let hour = windows(
            rate(1.0e12, false),
            rate(1.1e12, false),
            rate(1.2e12, false),
        );
        assert_eq!(odds_rate(&hour), rate(1.0e12, false));
        // Offline past its run: its last minutes hold nothing, so no odds.
        let offline = windows(Rate::NONE, rate(0.0, false), rate(0.0, false));
        assert_eq!(odds_rate(&offline).hash_rate, 0.0);
    }

    #[test]
    fn the_odds_are_estimating_until_they_take_the_hour() {
        let pool = paying("solo", Portion::Ppm(PPM));
        let chain = Chain {
            height: 1,
            difficulty: 1e14,
        };
        let solo = |rates: &Rates| Solo::of(Some(&pool), rates, 0.0, Some(&chain)).unwrap();
        let minute = windows(Rate::NONE, rate(1.1e12, true), rate(1.2e12, false));
        assert!(solo(&minute).estimating);
        assert!(matches!(solo(&minute).odds, Figure::Known(_)));
        let hour = windows(
            rate(1.0e12, false),
            rate(1.1e12, false),
            rate(1.2e12, false),
        );
        assert!(!solo(&hour).estimating);
        let first_minute = windows(Rate::NONE, rate(1.1e12, true), rate(0.4e12, true));
        assert!(matches!(
            solo(&first_minute).odds,
            Figure::Unavailable {
                unavailable: Lacking::HashRate
            }
        ));
    }

    /// A fresh database, its writer, and a reader.
    fn database(name: &str) -> (Store, Reader) {
        let dir =
            std::env::temp_dir().join(format!("haysher-device-{}-{name}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        let path = dir.join(DATABASE);
        (Store::open(&path).unwrap(), Reader::open(&path).unwrap())
    }

    /// The accepted and refused shares the portal shows for `handle`.
    async fn counts(reader: &Reader, telemetry: &Telemetry, handle: Handle) -> (u64, u64) {
        let device = devices(reader, telemetry, 60, Default::default(), vec![handle])
            .await
            .unwrap()
            .pop()
            .expect("it has mined here");
        (device.accepted(), device.rejected())
    }

    /// Writes the rollup rows telemetry has finished, as the rollup task does.
    async fn write_rollups(store: &Store, telemetry: &Telemetry) {
        let rows = telemetry.finished(u64::MAX);
        store
            .commit(move |t| write(t, u64::MAX, &rows))
            .await
            .unwrap();
    }

    #[tokio::test]
    async fn counts_every_share_it_ever_had_through_writes_disconnects_and_restarts() {
        let (store, reader) = database("counts");
        let telemetry = Telemetry::new(60);
        let handle: Handle = "a".repeat(16).parse().unwrap();
        let link = telemetry.connect(handle, id("solo"), Transport::V1);
        for _ in 0..3 {
            link.accepted(1.0, 1.0, None);
        }
        link.rejected(Reject::Stale);
        assert_eq!(counts(&reader, &telemetry, handle).await, (3, 1));

        let rows = telemetry.finished(u64::MAX);
        assert_eq!(
            counts(&reader, &telemetry, handle).await,
            (3, 1),
            "taken out for writing, not written yet"
        );
        store
            .commit(move |t| write(t, u64::MAX, &rows))
            .await
            .unwrap();
        assert_eq!(
            counts(&reader, &telemetry, handle).await,
            (3, 1),
            "written, and counted once"
        );

        link.accepted(1.0, 1.0, None);
        link.accepted(1.0, 1.0, None);
        drop(link);
        telemetry.evict(Instant::now() + WINDOW + Duration::from_secs(1));
        assert!(telemetry.live(handle).is_none(), "telemetry forgot it");
        assert_eq!(
            counts(&reader, &telemetry, handle).await,
            (5, 1),
            "disconnected and forgotten"
        );

        write_rollups(&store, &telemetry).await;
        let restarted = Telemetry::new(60);
        assert_eq!(
            counts(&reader, &restarted, handle).await,
            (5, 1),
            "after a restart"
        );
    }

    #[tokio::test]
    async fn reads_the_stored_ten_minutes_while_telemetry_refills_after_a_restart() {
        let (store, reader) = database("restart");
        let (a, b): (Handle, Handle) = (
            "a".repeat(16).parse().unwrap(),
            "b".repeat(16).parse().unwrap(),
        );
        // Device a has mined 60 work a minute for 20 minutes, the minute in progress included, so the last 10
        // whole minutes hold 10 rows whichever minute the read falls in.
        let now = unix(SystemTime::now());
        let minute = now - now % 60;
        store
            .commit(move |t| {
                for m in 0..=20 {
                    t.execute(
                        "INSERT INTO rollups VALUES (?1, ?2, 'solo', 'V1', 1, 60.0, 0, 0, 0, 0, 0, 1.0)",
                        rusqlite::params![(minute - 60 * m) as i64, a.to_string()],
                    )?;
                }
                Ok(())
            })
            .await
            .unwrap();
        // The engine restarted: telemetry holds a's share since, and b's, a device that has only now started.
        let telemetry = Telemetry::new(60);
        let _links = [a, b].map(|handle| {
            let link = telemetry.connect(handle, id("solo"), Transport::V1);
            link.accepted(60.0, 1.0, None);
            link
        });
        let read = devices(&reader, &telemetry, 60, Default::default(), vec![a, b])
            .await
            .unwrap();
        let (a, b) = (&read[0], &read[1]);

        assert!(a.live.as_ref().unwrap().estimating, "telemetry refills");
        assert_eq!(
            a.rate(),
            Rate {
                hash_rate: 1.0,
                estimating: false,
                span_secs: 600,
                shares: 10
            },
            "the stored 10 minutes stand in"
        );
        assert_eq!(
            (b.rate().estimating, b.rate().shares),
            (true, 1),
            "no stored run that long, so telemetry's"
        );
    }
}
