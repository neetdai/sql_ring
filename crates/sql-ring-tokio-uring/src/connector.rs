//! TCP connector for `tokio-uring`.

use std::io;

use sql_ring_core::Connector;
use tokio_uring::net::TcpStream;

use crate::TokioUringIo;

/// Opens TCP connections with `tokio-uring`.
///
/// `tokio_uring::net::TcpStream::connect` only accepts a resolved
/// [`std::net::SocketAddr`], so names are resolved with `tokio::net::lookup_host`
/// first. `TCP_NODELAY` is enabled for request/response latency.
#[derive(Debug, Clone, Copy, Default)]
pub struct TokioUringConnector;

impl Connector for TokioUringConnector {
    type Io = TokioUringIo;

    async fn connect(&self, address: &str) -> io::Result<Self::Io> {
        let mut resolved = tokio::net::lookup_host(address).await?;
        let addr = resolved.next().ok_or_else(|| {
            io::Error::new(
                io::ErrorKind::AddrNotAvailable,
                "the address did not resolve to any socket address",
            )
        })?;
        let stream = TcpStream::connect(addr).await?;
        stream.set_nodelay(true)?;
        Ok(TokioUringIo::new(stream))
    }
}
