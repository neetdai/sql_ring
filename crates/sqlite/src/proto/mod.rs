//! Hand-written SQLite database file format parser: **sans-io** and **zero-copy**.
//!
//! SQLite has no wire protocol. The "protocol layer" of this driver is the
//! on-disk database file format: the 100-byte header, B-tree pages and cells,
//! the record format, overflow page chains, and (later) the WAL file. This
//! module owns only those byte-level structures. It never opens a file, starts
//! a thread, or depends on compio: the caller supplies page bytes and decides
//! where they come from.
//!
//! # Scope
//!
//! - **Database header** ([`DatabaseHeader`]): page size, encodings, freelist
//!   and schema fields.
//! - **Varints** ([`decode_varint`]): SQLite's 1–9 byte big-endian integers.
//! - **B-tree pages** ([`BtreePage`], [`PageType`]): the page header, cell
//!   pointer array, and cell accessors.
//! - **Cells** ([`Cell`]): table leaf/interior and index leaf/interior cells,
//!   including the local-payload split and overflow page pointer.
//! - **Payloads** ([`local_payload_size`], [`decode_overflow_page`]): the
//!   overflow threshold rules and one overflow page view.
//! - **Records** ([`Record`], [`Value`]): the serial-type header and typed
//!   values.
//!
//! # Zero-copy and validation
//!
//! Every decoded view borrows the caller's buffer: cells borrow the page,
//! records borrow the payload, and text/blob values borrow the record body.
//! Validation happens once when a page, cell, or record is parsed; iterating a
//! validated record performs no allocation.
//!
//! Text values are returned as raw bytes. SQLite stores text in the
//! database encoding from [`DatabaseHeader::text_encoding`] (UTF-8, UTF-16LE,
//! or UTF-16BE); decoding that bytes-to-`str` step is the caller's job.
//!
//! # Not included yet
//!
//! WAL frames, freelist walking, the B-tree search algorithm, and the SQL
//! virtual machine belong to later layers. This module only turns bytes into
//! validated views of the database format.
//!
//! # Examples
//!
//! Parse a one-column record and read its value:
//!
//! ```
//! use ring_orm_sqlite::proto::{Record, Value};
//!
//! // header size = 2, one serial type 1 (8-bit integer), body = 42
//! let payload = [0x02, 0x01, 0x2A];
//! let record = Record::parse(&payload)?;
//! assert_eq!(record.len(), 1);
//! assert_eq!(record.get(0), Some(Value::Integer(42)));
//! # Ok::<(), ring_orm_sqlite::Error>(())
//! ```
//!
//! Decode a table leaf cell whose payload is the record above:
//!
//! ```
//! use ring_orm_sqlite::proto::{Cell, PageType};
//!
//! // payload size = 3, rowid = 1, then the 3 payload bytes
//! let bytes = [0x03, 0x01, 0x02, 0x01, 0x2A];
//! let Cell::TableLeaf(cell) = Cell::parse(&bytes, PageType::TableLeaf, 512)? else {
//!     panic!("expected a table leaf cell");
//! };
//! assert_eq!(cell.rowid, 1);
//! assert_eq!(cell.local_payload, [0x02, 0x01, 0x2A]);
//! # Ok::<(), ring_orm_sqlite::Error>(())
//! ```

mod cell;
mod cursor;
mod header;
mod page;
mod payload;
mod record;
mod varint;

pub use cell::{Cell, IndexInteriorCell, IndexLeafCell, TableInteriorCell, TableLeafCell};
pub use header::{DatabaseHeader, HEADER_SIZE, MAGIC, TextEncoding};
pub use page::{BtreePage, PageType};
pub use payload::{
    OverflowPage, PayloadKind, decode_overflow_page, local_payload_size, overflow_page_count,
};
pub use record::{Record, RecordIter, Value};
pub use varint::{MAX_VARINT_BYTES, decode_varint};
