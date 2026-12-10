//! Admission: how many Stratum connections a client address may hold, and the pool in all, and the hashrate a
//! connection, V1 or V2, may show before it is sent away. A pool that serves an easy test chain needs both,
//! since a miner far faster than the chain's difficulty would otherwise take every block and run the chain's
//! clock ahead. A V2 connection is judged over all its channels, so a proxy carrying a farm is held as one.

use std::{
    collections::{HashMap, VecDeque},
    fmt,
    net::IpAddr,
    sync::{Arc, Mutex},
    time::{Duration, Instant},
};

use crate::config;

/// How long a connection's hashrate is measured over: it is first judged once connected this long.
pub const MEASURED_OVER: Duration = Duration::from_secs(60);

/// The connections every listener admits, under `[admission]`.
pub struct Admission {
    limits: config::Admission,
    state: Mutex<State>,
}

#[derive(Default)]
struct State {
    open: HashMap<IpAddr, u32>,
    total: u32,
    /// Addresses sent away for their hashrate, and until when.
    refused: HashMap<IpAddr, Instant>,
}

/// Why a connection is not admitted.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Refusal {
    PerAddress,
    Total,
    /// Its address was sent away for its hashrate a while ago.
    Refused,
}

impl Refusal {
    /// Its metric label.
    pub fn as_str(self) -> &'static str {
        match self {
            Refusal::PerAddress => "address",
            Refusal::Total => "pool",
            Refusal::Refused => "sent_away",
        }
    }
}

impl fmt::Display for Refusal {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(match self {
            Refusal::PerAddress => "the address holds as many connections as it may",
            Refusal::Total => "the pool holds as many connections as it may",
            Refusal::Refused => "the address was sent away for its hashrate",
        })
    }
}

/// An admitted connection's place, given back when it is dropped.
pub struct Permit {
    admission: Arc<Admission>,
    ip: IpAddr,
}

impl Drop for Permit {
    fn drop(&mut self) {
        let mut state = self.admission.state.lock().unwrap();
        state.total -= 1;
        if let Some(open) = state.open.get_mut(&self.ip) {
            *open -= 1;
            if *open == 0 {
                state.open.remove(&self.ip);
            }
        }
    }
}

impl Admission {
    pub fn new(limits: config::Admission) -> Arc<Self> {
        Arc::new(Admission {
            limits,
            state: Mutex::default(),
        })
    }

    /// Admits a connection from `ip` at `now`, or says why not.
    pub fn admit(self: &Arc<Self>, ip: IpAddr, now: Instant) -> Result<Permit, Refusal> {
        let mut state = self.state.lock().unwrap();
        state.refused.retain(|_, until| *until > now);
        if state.refused.contains_key(&ip) {
            return Err(Refusal::Refused);
        }
        let open = state.open.get(&ip).copied().unwrap_or(0);
        if self
            .limits
            .connections_per_ip
            .is_some_and(|max| open >= max)
        {
            return Err(Refusal::PerAddress);
        }
        if self
            .limits
            .max_connections
            .is_some_and(|max| state.total >= max)
        {
            return Err(Refusal::Total);
        }
        state.total += 1;
        *state.open.entry(ip).or_default() += 1;
        Ok(Permit {
            admission: self.clone(),
            ip,
        })
    }

    /// The hashrate a connection may show, in hashes a second, and what it is told when over it.
    pub fn ceiling(&self) -> Option<(f64, &str)> {
        let rate = self.limits.max_hash_rate?;
        Some((rate, &self.limits.over_message))
    }

    /// Refuses `ip`'s connections from `now` for the configured time, once one of them went over the ceiling.
    pub fn send_away(&self, ip: IpAddr, now: Instant) {
        let mut state = self.state.lock().unwrap();
        state.refused.insert(ip, now + self.limits.refusal);
    }
}

/// The hashrate a connection's accepted shares show over the last [`MEASURED_OVER`].
pub struct Meter {
    since: Instant,
    shares: VecDeque<(Instant, f64)>,
    hashes: f64,
}

impl Meter {
    pub fn new(now: Instant) -> Self {
        Meter {
            since: now,
            shares: VecDeque::new(),
            hashes: 0.0,
        }
    }

    /// Records a share accepted at `now`, worth `hashes`, the expected hashes for its difficulty.
    pub fn record(&mut self, now: Instant, hashes: f64) {
        self.shares.push_back((now, hashes));
        self.hashes += hashes;
        self.forget(now);
    }

    /// The hashrate over the last [`MEASURED_OVER`]; None until the connection has been open that long.
    pub fn rate(&mut self, now: Instant) -> Option<f64> {
        if now.saturating_duration_since(self.since) < MEASURED_OVER {
            return None;
        }
        self.forget(now);
        Some(self.hashes / MEASURED_OVER.as_secs_f64())
    }

    fn forget(&mut self, now: Instant) {
        while let Some(&(at, hashes)) = self.shares.front() {
            if now.saturating_duration_since(at) < MEASURED_OVER {
                break;
            }
            self.shares.pop_front();
            self.hashes -= hashes;
        }
    }
}

#[cfg(test)]
mod tests {
    use std::net::Ipv4Addr;

    use super::*;

    fn limits(per_ip: Option<u32>, total: Option<u32>) -> config::Admission {
        config::Admission {
            connections_per_ip: per_ip,
            max_connections: total,
            max_hash_rate: Some(1e12),
            over_message: "Over 1 TH/s: use the next pool".into(),
            refusal: Duration::from_secs(3600),
        }
    }

    const A: IpAddr = IpAddr::V4(Ipv4Addr::new(192, 0, 2, 1));
    const B: IpAddr = IpAddr::V4(Ipv4Addr::new(192, 0, 2, 2));

    #[test]
    fn holds_each_address_and_the_pool_to_their_limits() {
        let admission = Admission::new(limits(Some(2), Some(3)));
        let now = Instant::now();
        let a1 = admission.admit(A, now).unwrap();
        let _a2 = admission.admit(A, now).unwrap();
        assert_eq!(admission.admit(A, now).err(), Some(Refusal::PerAddress));
        let _b1 = admission.admit(B, now).unwrap();
        assert_eq!(admission.admit(B, now).err(), Some(Refusal::Total));

        drop(a1);
        assert!(
            admission.admit(B, now).is_ok(),
            "a closed connection frees its place"
        );
    }

    #[test]
    fn an_address_sent_away_is_refused_until_its_time_is_up() {
        let admission = Admission::new(limits(None, None));
        let now = Instant::now();
        admission.send_away(A, now);
        assert_eq!(admission.admit(A, now).err(), Some(Refusal::Refused));
        assert!(admission.admit(B, now).is_ok());
        let later = now + Duration::from_secs(3600);
        assert!(admission.admit(A, later).is_ok());
    }

    #[test]
    fn measures_the_last_minute_once_the_first_is_over() {
        let start = Instant::now();
        let mut meter = Meter::new(start);
        // 2 TH/s: a share worth 2e13 hashes every 10 s.
        for second in (10..=120).step_by(10) {
            let now = start + Duration::from_secs(second);
            meter.record(now, 2e13);
            let rate = meter.rate(now);
            if second < 60 {
                assert_eq!(rate, None, "at {second} s");
            } else {
                let rate = rate.unwrap();
                assert!((rate - 2e12).abs() < 1e9, "{rate} at {second} s");
            }
        }
        // A quiet minute later, nothing is left in the window.
        assert_eq!(meter.rate(start + Duration::from_secs(181)), Some(0.0));
    }
}
