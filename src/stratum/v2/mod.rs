//! The Stratum V2 front-end: Noise-encrypted SV2 frames, a listener per pool, and one task per
//! connection holding its channels.

pub mod authority;
mod channel;
mod message;
mod session;
mod transport;

use std::{net::SocketAddr, sync::Arc, time::Instant};

use tracing::Instrument;

use self::authority::Authority;
use super::{Context, Listener, Transport};
use crate::{mining::pool::Pool, task};

/// The transport every V2 session carries.
pub const TRANSPORT: Transport = Transport::V2Native;

/// Binds `bind` for `pool` and accepts connections in the background, each certified by `authority`. The
/// listener is bound when this returns.
pub async fn listen(
    bind: SocketAddr,
    pool: Arc<Pool>,
    context: Arc<Context>,
    authority: Arc<Authority>,
) -> std::io::Result<SocketAddr> {
    let listener = Listener::bind(bind, pool.clone(), TRANSPORT).await?;
    let local = listener.bind;
    tracing::info!(bind = %local, pool = %pool.id, transport = %TRANSPORT, "V2 listening");
    task::spawn("V2 listener", accept(listener, pool, context, authority));
    Ok(local)
}

async fn accept(
    mut listener: Listener,
    pool: Arc<Pool>,
    context: Arc<Context>,
    authority: Arc<Authority>,
) {
    loop {
        let (stream, peer) = listener.accept().await;
        let permit = match context.admission.admit(peer.ip(), Instant::now()) {
            Ok(permit) => permit,
            Err(refusal) => {
                // Dropping the stream closes it.
                tracing::debug!(%peer, pool = %pool.id, %refusal, "V2 connection refused");
                crate::metrics::connection_refused(&pool.id, TRANSPORT, refusal);
                continue;
            }
        };
        // Acknowledgements are small frames; do not hold them back for coalescing.
        let _ = stream.set_nodelay(true);
        super::keep_alive(&stream, peer);
        let (pool, context, authority) = (pool.clone(), context.clone(), authority.clone());
        let span = super::span(peer, &pool.id, TRANSPORT);
        let session = async move {
            session::run(stream, peer, pool, context, authority).await;
            drop(permit);
        };
        tokio::spawn(session.instrument(span));
    }
}
