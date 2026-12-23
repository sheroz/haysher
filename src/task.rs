//! The background tasks the pool cannot do its work without. A task that panics is gone, while the rest of the
//! process would run on without it, so the pool stops with an error instead, for its supervisor to start it
//! again. A miner's session, or a page's request, is no such task: its panic ends it alone.

use std::sync::LazyLock;

use tokio::sync::watch;

/// The first task that panicked.
static DIED: LazyLock<watch::Sender<Option<&'static str>>> =
    LazyLock::new(|| watch::Sender::new(None));

/// Runs `task` in the background as `name`. Returning is no fault: a task ends once nothing needs it, and the
/// payout worker when it halts.
pub fn spawn(name: &'static str, task: impl Future<Output = ()> + Send + 'static) {
    let task = tokio::spawn(task);
    tokio::spawn(async move {
        if task.await.is_err_and(|e| e.is_panic()) {
            panicked(name);
        }
    });
}

/// Records that `name` panicked.
pub fn panicked(name: &'static str) {
    DIED.send_if_modified(|died| {
        let first = died.is_none();
        died.get_or_insert(name);
        first
    });
}

/// Waits for a task to panic, and returns its name; at once if one has.
pub async fn died() -> &'static str {
    let mut died = DIED.subscribe();
    let died = died.wait_for(Option::is_some).await;
    died.ok()
        .and_then(|name| *name)
        .expect("the sender is static")
}

#[cfg(test)]
mod tests {
    use std::time::Duration;

    use super::*;

    #[tokio::test]
    async fn only_a_panic_counts_as_a_death() {
        spawn("returns", async {});
        let early = tokio::time::timeout(Duration::from_millis(50), died()).await;
        assert!(early.is_err(), "a task may return");
        spawn("panics", async { panic!("on purpose") });
        assert_eq!(died().await, "panics");
        assert_eq!(died().await, "panics", "still known later");
    }
}
