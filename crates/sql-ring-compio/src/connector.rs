//! TCP connector for compio.

use std::io;

use compio::net::TcpStream;
use sql_ring_core::Connector;

use crate::CompioIo;

/// Opens TCP connections with compio (`io_uring` on Linux, IOCP on Windows).
///
/// Host names are resolved by compio's `ToSocketAddrsAsync`, so IPv4, IPv6 and
/// DNS names all work. `TCP_NODELAY` is enabled because a database client is a
/// request/response protocol where Nagle only adds latency.
#[derive(Debug, Clone, Copy, Default)]
pub struct CompioConnector;

impl Connector for CompioConnector {
    type Io = CompioIo;

    async fn connect(&self, address: &str) -> io::Result<Self::Io> {
        // `TcpStream::connect` takes `impl ToSocketAddrsAsync`, which is
        // implemented for `String`/`str` (not for `&str`), hence the clone.
        let stream = TcpStream::connect(address.to_owned()).await?;
        stream.set_nodelay(true)?;
        Ok(CompioIo::new(stream))
    }
}
