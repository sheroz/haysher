//! Whether a node may source templates, from getblockchaininfo and the outcome of every call to it (a node on
//! another chain is quarantined, and a hard fault takes it out). The selector (`fleet.rs`) weighs the nodes against each other.

use std::time::Instant;

use bitcoin::CompactTarget;
use tokio::sync::watch;

use super::{BlockchainInfo, NodeClient, NodeError};
use crate::{config::Network, log::Lasting};

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum State {
    /// No getblockchaininfo answer yet, so the chain is unchecked.
    Starting,
    Healthy,
    InIbd,
    Outage(Outage),
    /// The node is on another chain. Only a restart with the right config clears it.
    WrongChain {
        chain: String,
    },
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Outage {
    Refused,
    /// A call timed out: a hung node counts as down.
    Hung,
    /// The node answered, but not with a usable result.
    Failed,
}

pub struct NodeHealth {
    /// The node's name, for the log.
    name: String,
    network: Network,
    /// The bits every template must carry, on a fixed-target test chain.
    bits: Option<CompactTarget>,
    state: State,
    /// The state, published for the portal's health check.
    published: watch::Sender<State>,
    /// Whether the last template call failed. The next health check may still find the node healthy, which is no
    /// recovery: the log tells of one once a template arrives.
    template_failed: bool,
    template_failures: Lasting,
    /// Whether the log told of `state`.
    told: bool,
    /// Whether the log's last word on the node was a fault.
    faulty: bool,
}

impl NodeHealth {
    pub fn new(name: String, network: Network, bits: Option<CompactTarget>) -> Self {
        crate::metrics::set_node_state(&name, State::Starting.label());
        NodeHealth {
            name,
            network,
            bits,
            state: State::Starting,
            published: watch::Sender::new(State::Starting),
            template_failed: false,
            template_failures: Lasting::default(),
            told: true,
            faulty: false,
        }
    }

    /// The state as it changes.
    pub fn watch(&self) -> watch::Receiver<State> {
        self.published.subscribe()
    }

    pub fn state(&self) -> &State {
        &self.state
    }

    pub fn may_issue_work(&self) -> bool {
        self.state == State::Healthy
    }

    /// Calls getblockchaininfo and feeds its outcome. Returns whether the state changed.
    pub async fn check(&mut self, node: &impl NodeClient) -> bool {
        let info = node.getblockchaininfo().await;
        self.observe_info(&info)
    }

    /// Feeds a getblockchaininfo outcome. Returns whether the state changed.
    pub fn observe_info(&mut self, info: &Result<BlockchainInfo, NodeError>) -> bool {
        match info {
            Ok(info) if info.chain != self.network.chain() => self.set(
                State::WrongChain {
                    chain: info.chain.clone(),
                },
                None,
            ),
            Ok(info) if info.initialblockdownload => self.set(State::InIbd, None),
            Ok(_) => self.set(State::Healthy, None),
            Err(e) => self.observe_error(e),
        }
    }

    /// Feeds the bits of a template. On a fixed-target test chain, a node whose template carries other bits
    /// runs other consensus rules, so it is on another chain: quarantined like one. Returns whether it was.
    pub fn observe_bits(&mut self, bits: CompactTarget) -> bool {
        if self.bits.is_none_or(|expected| expected == bits) {
            return false;
        }
        self.set(
            State::WrongChain {
                chain: format!(
                    "{} with bits {:08x}",
                    self.network.chain(),
                    bits.to_consensus()
                ),
            },
            None,
        );
        true
    }

    /// The chain the config names, as the log gives it.
    fn expected(&self) -> String {
        match self.bits {
            Some(bits) => format!(
                "{} with bits {:08x}",
                self.network.chain(),
                bits.to_consensus()
            ),
            None => self.network.chain().to_owned(),
        }
    }

    /// Feeds the outcome of any other call. Only a failure changes the state: recovery is for
    /// getblockchaininfo to show. Returns whether the state changed.
    pub fn observe_call<T>(&mut self, result: &Result<T, NodeError>) -> bool {
        match result {
            Ok(_) => false,
            Err(e) => self.observe_error(e),
        }
    }

    /// Feeds a failed template call, at `now`.
    pub fn observe_template_failure(&mut self, e: &NodeError, now: Instant) {
        self.template_failed = true;
        let failures = self.template_failures.failed(now);
        self.change(
            State::Outage(outage(e)),
            Some(e),
            failures.is_some(),
            failures,
        );
    }

    /// Feeds a template that arrived, which ends a run of failed calls.
    pub fn observe_template(&mut self) {
        if !std::mem::take(&mut self.template_failed) {
            return;
        }
        let ended = self.template_failures.recovered();
        if self.state != State::Healthy {
            return;
        }
        self.told = true;
        if std::mem::take(&mut self.faulty) {
            let failures = ended.map(|ended| ended.failures);
            tracing::info!(node = self.name, failures, "node healthy");
        }
    }

    fn observe_error(&mut self, e: &NodeError) -> bool {
        self.set(State::Outage(outage(e)), Some(e))
    }

    fn set(&mut self, next: State, cause: Option<&NodeError>) -> bool {
        let tell = next != State::Healthy || !self.template_failed;
        self.change(next, cause, tell, None)
    }

    /// Moves to `next`, and logs it: above debug if `tell`, once for each stay in a state. `failures` is how
    /// many template calls failed, when one did.
    fn change(
        &mut self,
        next: State,
        cause: Option<&NodeError>,
        tell: bool,
        failures: Option<u64>,
    ) -> bool {
        if matches!(self.state, State::WrongChain { .. }) {
            return false;
        }
        let changed = self.state != next;
        if changed {
            self.told = false;
        }
        if tell && !self.told {
            self.tell(&next, cause, failures);
        } else if changed {
            tracing::debug!(
                node = self.name,
                state = next.label(),
                "node state changed while its templates fail: {}",
                describe(cause)
            );
        }
        if changed {
            crate::metrics::set_node_state(&self.name, next.label());
            self.published.send_replace(next.clone());
            self.state = next;
        }
        changed
    }

    fn tell(&mut self, next: &State, cause: Option<&NodeError>, failures: Option<u64>) {
        self.told = true;
        self.faulty = *next != State::Healthy;
        let node = &self.name;
        match next {
            State::Starting => {}
            State::Healthy => tracing::info!(node, "node healthy"),
            State::InIbd => tracing::warn!(node, "node in initial block download"),
            State::Outage(Outage::Refused) => {
                tracing::warn!(
                    node,
                    failures,
                    "node refused the connection: {}",
                    describe(cause)
                )
            }
            State::Outage(Outage::Hung) => {
                tracing::warn!(node, failures, "node hung: {}", describe(cause))
            }
            State::Outage(Outage::Failed) => {
                tracing::warn!(node, failures, "node call failed: {}", describe(cause))
            }
            State::WrongChain { chain } => tracing::error!(
                node,
                "node is on chain {chain}, but the config names {}; quarantined until restarted with \
                 the right config",
                self.expected()
            ),
        }
    }
}

fn outage(e: &NodeError) -> Outage {
    match e {
        NodeError::Refused(_) => Outage::Refused,
        NodeError::Timeout(_) => Outage::Hung,
        NodeError::Rpc { .. } | NodeError::Protocol(_) | NodeError::Credentials { .. } => {
            Outage::Failed
        }
    }
}

impl State {
    /// The state's name on the metrics endpoint, one of [`crate::metrics::NODE_STATES`].
    pub fn label(&self) -> &'static str {
        match self {
            State::Starting => "starting",
            State::Healthy => "healthy",
            State::InIbd => "ibd",
            State::Outage(Outage::Refused) => "refused",
            State::Outage(Outage::Hung) => "hung",
            State::Outage(Outage::Failed) => "failed",
            State::WrongChain { .. } => "wrong_chain",
        }
    }
}

fn describe(cause: Option<&NodeError>) -> String {
    cause.map(ToString::to_string).unwrap_or_default()
}

#[cfg(test)]
mod tests {
    use std::time::Duration;

    use tracing::Level;

    use super::*;
    use crate::{config::PRIMARY, log::testing::capture, node::fake::FakeNode};

    fn healthy() -> (FakeNode, NodeHealth) {
        let node = FakeNode::regtest();
        let health = NodeHealth::new(PRIMARY.into(), Network::Regtest, None);
        assert!(!health.may_issue_work(), "no work before the chain check");
        (node, health)
    }

    async fn checked(node: &FakeNode, health: &mut NodeHealth) -> bool {
        health.check(node).await;
        health.may_issue_work()
    }

    #[tokio::test]
    async fn issues_work_on_a_synced_node_of_the_right_chain() {
        let (node, mut health) = healthy();
        assert!(checked(&node, &mut health).await);
    }

    #[tokio::test]
    async fn wrong_chain_issues_no_work_for_the_life_of_the_process() {
        let (node, _) = healthy();
        let mut health = NodeHealth::new(PRIMARY.into(), Network::Main, None);
        assert!(!checked(&node, &mut health).await);
        assert_eq!(
            health.state(),
            &State::WrongChain {
                chain: "regtest".into()
            }
        );

        let mut main = node.info();
        main.chain = "main".into();
        node.set_info(main);
        assert!(
            !checked(&node, &mut health).await,
            "a matching chain later does not clear it"
        );
    }

    #[tokio::test]
    async fn a_template_with_other_bits_quarantines_a_test_chain_node() {
        let node = FakeNode::regtest();
        let fixed = CompactTarget::from_consensus(0x1b06_8db2);
        let mut health = NodeHealth::new(PRIMARY.into(), Network::Regtest, Some(fixed));
        assert!(checked(&node, &mut health).await);
        assert!(!health.observe_bits(fixed));
        assert!(health.may_issue_work());

        assert!(health.observe_bits(node.template().bits));
        assert_eq!(
            health.state(),
            &State::WrongChain {
                chain: "regtest with bits 207fffff".into()
            }
        );
        assert!(
            !checked(&node, &mut health).await,
            "a healthy chain check does not clear it"
        );

        let mut plain = NodeHealth::new(PRIMARY.into(), Network::Regtest, None);
        assert!(checked(&node, &mut plain).await);
        assert!(
            !plain.observe_bits(fixed),
            "any bits pass without a test chain"
        );
    }

    #[tokio::test]
    async fn ibd_issues_no_work_until_it_ends() {
        let (node, mut health) = healthy();
        let mut info = node.info();
        info.initialblockdownload = true;
        node.set_info(info.clone());
        assert!(!checked(&node, &mut health).await);
        assert_eq!(health.state(), &State::InIbd);

        info.initialblockdownload = false;
        node.set_info(info);
        assert!(checked(&node, &mut health).await);
    }

    #[tokio::test]
    async fn refused_and_hung_calls_issue_no_work_until_recovery() {
        for (failure, outage) in [
            (
                NodeError::Refused("connection refused".into()),
                Outage::Refused,
            ),
            (NodeError::Timeout(Duration::from_secs(10)), Outage::Hung),
        ] {
            let (node, mut health) = healthy();
            assert!(checked(&node, &mut health).await);

            node.set_failure(Some(failure));
            assert!(!checked(&node, &mut health).await);
            assert_eq!(health.state(), &State::Outage(outage));

            node.set_failure(None);
            assert!(checked(&node, &mut health).await);
        }
    }

    #[tokio::test]
    async fn a_failed_template_call_is_an_outage() {
        let (node, mut health) = healthy();
        assert!(checked(&node, &mut health).await);
        node.set_failure(Some(NodeError::Timeout(Duration::from_secs(120))));
        let template = crate::node::NodeClient::getblocktemplate(&node, None).await;
        assert!(health.observe_call(&template));
        assert!(!health.may_issue_work());
    }

    #[tokio::test]
    async fn reports_each_transition_once() {
        let (node, mut health) = healthy();
        assert!(health.check(&node).await);
        assert!(!health.check(&node).await);

        node.set_failure(Some(NodeError::Refused("first".into())));
        assert!(health.check(&node).await);
        node.set_failure(Some(NodeError::Refused("second".into())));
        assert!(
            !health.check(&node).await,
            "the same outage again is no transition"
        );
        node.set_failure(Some(NodeError::Timeout(Duration::from_secs(1))));
        assert!(
            health.check(&node).await,
            "a hung node is a different outage"
        );
    }

    /// A second outage within a minute of the first, which the failed template call sees before the health check
    /// does: the check still logs it, since the call's own line was held back.
    #[tokio::test]
    async fn an_outage_is_logged_though_a_template_call_saw_it_first() {
        let log = capture();
        let (node, mut health) = healthy();
        checked(&node, &mut health).await;
        let start = Instant::now();
        for second in [0, 20] {
            let refused = NodeError::Refused("on purpose".into());
            health.observe_template_failure(&refused, start + Duration::from_secs(second));
            node.set_failure(Some(refused));
            assert!(!checked(&node, &mut health).await);
            node.set_failure(None);
            assert!(checked(&node, &mut health).await);
            health.observe_template();
        }
        assert_eq!(
            log.lines(Level::WARN, "node refused the connection").len(),
            2
        );
        assert_eq!(log.lines(Level::INFO, "node healthy").len(), 3);
    }
}
