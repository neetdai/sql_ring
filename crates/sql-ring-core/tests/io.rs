//! `Buffered` framing over an in-memory transport: short writes, incremental
//! fills, edge-of-stream and wake-ups.

use std::cell::RefCell;
use std::future::Future;
use std::rc::Rc;
use std::task::{Context, Poll};

use bytes::BytesMut;
use futures_executor::LocalPool;
use futures_util::task::{LocalSpawnExt, noop_waker};
use sql_ring_core::{BufResult, Buffered, Io};
use sql_ring_testkit::{Duplex, block_on};

/// A transport that accepts at most `limit` bytes per write, so
/// `Buffered::write_all` must loop.
struct ChunkedIo {
    inner: Duplex,
    limit: usize,
}

impl Io for ChunkedIo {
    fn read(&mut self, buffer: BytesMut) -> impl Future<Output = BufResult<usize, BytesMut>> {
        self.inner.read(buffer)
    }

    fn write(&mut self, mut buffer: BytesMut) -> impl Future<Output = BufResult<usize, BytesMut>> {
        let limit = self.limit;
        let inner = &mut self.inner;
        async move {
            let written = buffer.len().min(limit);
            // Send only the prefix, then hand the original buffer back: this is
            // exactly the "short write" shape a real socket may produce.
            let rest = buffer.split_off(written);
            let (result, mut sent) = inner.write(buffer).await;
            sent.unsplit(rest);
            (result, sent)
        }
    }

    fn shutdown(&mut self) -> impl Future<Output = std::io::Result<()>> {
        self.inner.shutdown()
    }
}

fn poll_once<F: Future>(mut future: std::pin::Pin<&mut F>) -> Poll<F::Output> {
    let waker = noop_waker();
    let mut cx = Context::from_waker(&waker);
    future.as_mut().poll(&mut cx)
}

fn read_available(io: &mut Duplex, wanted: usize) -> Vec<u8> {
    let mut collected = Vec::new();
    while collected.len() < wanted {
        let (result, buffer) = block_on(io.read(BytesMut::with_capacity(64)));
        let read = result.expect("read succeeds");
        if read == 0 {
            break;
        }
        collected.extend_from_slice(&buffer[..read]);
    }
    collected
}

#[test]
fn write_all_survives_short_writes() {
    let (client, mut server) = Duplex::pair();
    let mut buffered = Buffered::new(ChunkedIo {
        inner: client,
        limit: 3,
    });

    let returned = block_on(buffered.write_all(BytesMut::from(&b"hello world"[..])))
        .expect("write_all loops until everything is written");
    assert!(returned.is_empty(), "the emptied buffer is reusable");
    assert_eq!(read_available(&mut server, 11), b"hello world");
}

#[test]
fn fill_is_incremental_and_lossless() {
    let (mut client, server) = Duplex::pair();
    let mut buffered = Buffered::with_chunk_size(server, 4);

    block_on(client.write(BytesMut::from(&b"0123456789"[..])))
        .0
        .expect("write");

    let mut seen = Vec::new();
    while seen.len() < 10 {
        let read = block_on(buffered.fill()).expect("fill succeeds");
        assert!(read > 0);
        assert!(read <= 4, "the chunk size is respected: {read}");
        seen.extend_from_slice(&buffered.buffer()[..]);
        let consumed = buffered.buffered();
        let _ = buffered.buffer_mut().split_to(consumed);
    }
    assert_eq!(seen, b"0123456789");
}

#[test]
fn fill_reports_end_of_stream() {
    let (client, server) = Duplex::pair();
    let mut buffered = Buffered::new(server);
    drop(client);
    let read = block_on(buffered.fill()).expect("a clean EOF is not an error");
    assert_eq!(read, 0);
}

#[test]
fn write_all_of_an_empty_buffer_is_a_no_op() {
    let (client, _server) = Duplex::pair();
    let mut buffered = Buffered::new(client);
    let returned = block_on(buffered.write_all(BytesMut::new())).expect("no-op write");
    assert!(returned.is_empty());
}

#[test]
fn a_pending_fill_is_woken_by_a_write() {
    let (mut client, server) = Duplex::pair();
    let mut buffered = Buffered::new(server);

    let observed: Rc<RefCell<Option<usize>>> = Rc::new(RefCell::new(None));
    let mut local = LocalPool::new();
    {
        let observed = Rc::clone(&observed);
        local
            .spawner()
            .spawn_local(async move {
                let read = buffered.fill().await.expect("fill succeeds");
                *observed.borrow_mut() = Some(read);
            })
            .unwrap();
    }
    local.run_until_stalled();
    assert!(observed.borrow().is_none(), "the fill must be waiting");

    block_on(client.write(BytesMut::from(&b"x"[..])))
        .0
        .expect("write");
    local.run_until_stalled();
    assert_eq!(*observed.borrow(), Some(1));
}

#[test]
fn a_queued_fill_is_ready_without_a_waker_when_data_exists() {
    let (mut client, server) = Duplex::pair();
    let mut buffered = Buffered::new(server);
    block_on(client.write(BytesMut::from(&b"ab"[..])))
        .0
        .expect("write");

    let mut fill = Box::pin(buffered.fill());
    match poll_once(fill.as_mut()) {
        Poll::Ready(Ok(2)) => {}
        other => panic!("expected two buffered bytes, got {other:?}"),
    }
    drop(fill);
    assert_eq!(&buffered.buffer()[..], b"ab");
}
