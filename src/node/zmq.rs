//! The ZMQ hashblock subscriber. It only wakes the template task, so a fault is logged
//! and the long poll carries on alone.

use std::time::Duration;

use bitcoin::{BlockHash, hashes::Hash};
use futures_util::StreamExt;
use tokio::{sync::watch, time::Instant};
use zeromq::{Socket, SocketEvent, SocketRecv, SubSocket, ZmqMessage};

use crate::log::Lasting;

const RETRY: Duration = Duration::from_secs(5);

/// A node's endpoint, and whether it is lost, for the log.
struct Subscriber {
    node: String,
    endpoint: String,
    lost: Lasting,
}

/// Subscribes to `endpoint` of `node` and publishes the hash of each new block.
pub fn spawn(node: String, endpoint: String) -> watch::Receiver<Option<BlockHash>> {
    let (tips, receiver) = watch::channel(None);
    let subscriber = Subscriber {
        node,
        endpoint,
        lost: Lasting::default(),
    };
    tokio::spawn(subscriber.run(tips));
    receiver
}

impl Subscriber {
    async fn run(mut self, tips: watch::Sender<Option<BlockHash>>) {
        loop {
            let error = self.listen(&tips).await;
            if tips.is_closed() {
                return;
            }
            self.lost(&error);
            tokio::time::sleep(RETRY).await;
        }
    }

    /// Listens until the socket fails or nobody is subscribed, and returns why.
    async fn listen(&mut self, tips: &watch::Sender<Option<BlockHash>>) -> String {
        let mut socket = SubSocket::new();
        // The library connects a lost socket again by itself, and tells of it only here.
        let mut events = socket.monitor();
        if let Err(e) = socket.connect(&self.endpoint).await {
            return e.to_string();
        }
        if let Err(e) = socket.subscribe("hashblock").await {
            return e.to_string();
        }
        let (node, endpoint) = (&self.node, &self.endpoint);
        tracing::info!(node, endpoint, "ZMQ hashblock subscribed");
        self.back();
        loop {
            let message = tokio::select! {
                message = socket.recv() => match message {
                    Ok(message) => message,
                    Err(e) => return e.to_string(),
                },
                Some(event) = events.next() => {
                    match event {
                        SocketEvent::Disconnected(_) => self.lost("the node closed the connection"),
                        SocketEvent::Connected(..) => self.back(),
                        _ => {}
                    }
                    continue;
                }
            };
            match block_hash(&message) {
                Some(hash) => {
                    if tips.send(Some(hash)).is_err() {
                        return "no subscribers".into();
                    }
                }
                None => {
                    let (node, endpoint) = (&self.node, &self.endpoint);
                    tracing::warn!(node, endpoint, "ignoring a malformed ZMQ hashblock message");
                }
            }
        }
    }

    fn lost(&mut self, reason: &str) {
        if let Some(failures) = self.lost.failed(Instant::now().into_std()) {
            tracing::warn!(
                node = self.node,
                endpoint = self.endpoint,
                reason,
                failures,
                "ZMQ hashblock not connected, trying again; the long poll carries on alone"
            );
        }
    }

    fn back(&mut self) {
        if let Some(ended) = self.lost.recovered() {
            tracing::info!(
                node = self.node,
                endpoint = self.endpoint,
                failures = ended.failures,
                "ZMQ hashblock connected again"
            );
        }
    }
}

/// A hashblock message is the topic, the hash in display byte order, and a sequence number.
fn block_hash(message: &ZmqMessage) -> Option<BlockHash> {
    if message.get(0)?.as_ref() != b"hashblock" {
        return None;
    }
    let mut bytes: [u8; 32] = message.get(1)?.as_ref().try_into().ok()?;
    bytes.reverse();
    Some(BlockHash::from_byte_array(bytes))
}

#[cfg(test)]
mod tests {
    use std::str::FromStr;

    use bitcoin::hex::FromHex;
    use tracing::Level;
    use zeromq::{PubSocket, SocketSend};

    use super::*;
    use crate::log::testing::capture;

    fn message(hash: [u8; 32]) -> ZmqMessage {
        let mut message = ZmqMessage::from(b"hashblock".to_vec());
        message.push_back(hash.to_vec().into());
        message
    }

    /// Publishes `hash` until the subscriber, which takes a moment to reach a new publisher, has it.
    async fn publish(
        publisher: &mut PubSocket,
        tips: &mut watch::Receiver<Option<BlockHash>>,
        hash: [u8; 32],
    ) {
        tokio::time::timeout(Duration::from_secs(10), async {
            while *tips.borrow_and_update() != block_hash(&message(hash)) {
                publisher.send(message(hash)).await.unwrap();
                tokio::time::sleep(Duration::from_millis(20)).await;
            }
        })
        .await
        .expect("no hash within 10s");
    }

    #[tokio::test]
    async fn a_lost_publisher_is_logged_once_each_way_and_its_hashes_arrive_again() {
        let log = capture();
        let mut publisher = PubSocket::new();
        let endpoint = publisher
            .bind("tcp://127.0.0.1:0")
            .await
            .unwrap()
            .to_string();
        let mut tips = spawn("b".into(), endpoint.clone());
        publish(&mut publisher, &mut tips, [1; 32]).await;
        assert!(log.lines(Level::WARN, "ZMQ").is_empty(), "{}", log.text());

        publisher.close().await;
        let lost = || log.lines(Level::WARN, "ZMQ hashblock not connected");
        while lost().is_empty() {
            tokio::time::sleep(Duration::from_millis(20)).await;
        }
        // Long enough for the library to try, and fail, to connect.
        tokio::time::sleep(Duration::from_millis(500)).await;
        let mut publisher = PubSocket::new();
        publisher.bind(&endpoint).await.unwrap();
        publish(&mut publisher, &mut tips, [2; 32]).await;
        let back = log.lines(Level::INFO, "ZMQ hashblock connected again");
        for lines in [lost(), back] {
            assert_eq!(lines.len(), 1, "{}", log.text());
            assert!(
                lines[0].contains(&format!("node=\"b\" endpoint=\"{endpoint}\"")),
                "{lines:?}"
            );
        }
    }

    #[test]
    fn reads_the_hash_in_display_order() {
        let display = "0000000000000000000075dcebb46d61c09c92dc5253eb8121aee1a25e18d5e8";
        let mut message = ZmqMessage::from(b"hashblock".to_vec());
        message.push_back(Vec::<u8>::from_hex(display).unwrap().into());
        message.push_back(vec![1, 0, 0, 0].into());
        assert_eq!(
            block_hash(&message),
            Some(BlockHash::from_str(display).unwrap())
        );
    }
}
