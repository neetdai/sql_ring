//! Real-TCP tests for the compio adapter.
//!
//! These exercise the actual ring (IOCP on Windows, io_uring on Linux): buffer
//! length semantics, EOF, shutdown and `Buffered` framing over a real socket.

use std::net::SocketAddr;

use bytes::BytesMut;
use compio::net::TcpListener;
use futures_util::future::join;
use sql_ring_compio::{CompioConnector, CompioIo};
use sql_ring_core::{Buffered, Connector, Io};

async fn loopback_listener() -> (TcpListener, SocketAddr) {
    let listener = TcpListener::bind("127.0.0.1:0".to_owned())
        .await
        .expect("bind loopback");
    let address = listener.local_addr().expect("local address");
    (listener, address)
}

#[compio::test]
async fn round_trip_over_real_tcp() {
    let (listener, address) = loopback_listener().await;

    let server = async move {
        let (stream, _) = listener.accept().await.expect("accept");
        let mut stream = CompioIo::new(stream);
        let (result, buffer) = stream.read(BytesMut::with_capacity(64)).await;
        let read = result.expect("server read");
        // The runtime must report the length on the returned buffer; this is
        // the property `Buffered::fill` relies on.
        assert_eq!(&buffer[..read], b"ping");
        let (result, _) = stream.write(BytesMut::from(&b"pong"[..])).await;
        result.expect("server write");
        stream.shutdown().await.expect("server shutdown");
    };

    let client = async move {
        let mut client = CompioConnector
            .connect(&address.to_string())
            .await
            .expect("connect");

        let (result, _) = client.write(BytesMut::from(&b"ping"[..])).await;
        result.expect("client write");

        let mut received = Vec::new();
        loop {
            let (result, buffer) = client.read(BytesMut::with_capacity(32)).await;
            let read = result.expect("client read");
            if read == 0 {
                break;
            }
            received.extend_from_slice(&buffer[..read]);
        }
        received
    };

    let ((), received) = join(server, client).await;
    assert_eq!(received, b"pong");
}

#[compio::test]
async fn read_reports_end_of_stream() {
    let (listener, address) = loopback_listener().await;

    let server = async move {
        let (stream, _) = listener.accept().await.expect("accept");
        drop(stream);
    };

    let client = async move {
        let mut client = CompioConnector
            .connect(&address.to_string())
            .await
            .expect("connect");
        let (result, buffer) = client.read(BytesMut::with_capacity(8)).await;
        assert_eq!(result.expect("read"), 0);
        assert!(buffer.is_empty());
    };

    let ((), ()) = join(server, client).await;
}

#[compio::test]
async fn buffered_frames_survive_tcp_segmentation() {
    let (listener, address) = loopback_listener().await;

    let server = async move {
        let (stream, _) = listener.accept().await.expect("accept");
        let mut buffered = Buffered::new(CompioIo::new(stream));
        while buffered.buffered() < 11 {
            let read = buffered.fill().await.expect("fill");
            assert!(read > 0, "unexpected end of stream");
        }
        assert_eq!(&buffered.buffer()[..], b"hello world");
    };

    let client = async move {
        let mut client = CompioConnector
            .connect(&address.to_string())
            .await
            .expect("connect");
        let (result, _) = client.write(BytesMut::from(&b"hello "[..])).await;
        result.expect("first write");
        let (result, _) = client.write(BytesMut::from(&b"world"[..])).await;
        result.expect("second write");
        client.shutdown().await.expect("shutdown");
    };

    let ((), ()) = join(server, client).await;
}
