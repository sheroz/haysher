//! The Stratum V1 front-end: a listener, and one task per connection.

mod message;
mod session;

use std::{net::SocketAddr, sync::Arc, time::Instant};

use tracing::Instrument;

use super::{Context, Listener, Transport};
use crate::{mining::pool::Pool, task};

/// The transport every V1 session carries.
pub const TRANSPORT: Transport = Transport::V1;

/// Binds `bind` for `pool` and accepts connections in the background. The listener is bound when this
/// returns.
pub async fn listen(
    bind: SocketAddr,
    pool: Arc<Pool>,
    context: Arc<Context>,
) -> std::io::Result<SocketAddr> {
    let listener = Listener::bind(bind, pool.clone(), TRANSPORT).await?;
    let local = listener.bind;
    tracing::info!(bind = %local, pool = %pool.id, transport = %TRANSPORT, "V1 listening");
    task::spawn("V1 listener", accept(listener, pool, context));
    Ok(local)
}

async fn accept(mut listener: Listener, pool: Arc<Pool>, context: Arc<Context>) {
    loop {
        let (stream, peer) = listener.accept().await;
        let permit = match context.admission.admit(peer.ip(), Instant::now()) {
            Ok(permit) => permit,
            Err(refusal) => {
                // Dropping the stream closes it.
                tracing::debug!(%peer, pool = %pool.id, %refusal, "V1 connection refused");
                crate::metrics::connection_refused(&pool.id, TRANSPORT, refusal);
                continue;
            }
        };
        // Replies are single small lines; do not hold them back for coalescing.
        let _ = stream.set_nodelay(true);
        super::keep_alive(&stream, peer);
        let (pool, context) = (pool.clone(), context.clone());
        let span = super::span(peer, &pool.id, TRANSPORT);
        let session = async move {
            session::run(stream, peer, pool, context).await;
            drop(permit);
        };
        tokio::spawn(session.instrument(span));
    }
}
