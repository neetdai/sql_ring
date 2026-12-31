//! B-tree cell decoding.
//!
//! Each page type has its own cell layout:
//!
//! | Page type | Cell bytes |
//! | --- | --- |
//! | table leaf (`0x0D`) | `payload-size varint`, `rowid varint`, payload |
//! | table interior (`0x05`) | `left-child u32`, `rowid varint` |
//! | index leaf (`0x0A`) | `payload-size varint`, payload |
//! | index interior (`0x02`) | `left-child u32`, `payload-size varint`, payload |
//!
//! A payload consists of the local bytes stored in the cell followed by a
//! 4-byte first-overflow-page number when the payload does not fit. The number
//! of local bytes is computed by [`local_payload_size`].
//!
//! All fields are validated when the cell is parsed, and payloads borrow the
//! caller's page buffer.

use ring_orm_db::{Error, Result};

use super::cursor::{Cursor, usize_from_u64};
use super::page::PageType;
use super::payload::{PayloadKind, local_payload_size};

/// A table B-tree leaf cell.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct TableLeafCell<'a> {
    /// Rowid of the row stored in this cell.
    pub rowid: i64,
    /// Full payload size in bytes, including overflow pages.
    pub payload_size: usize,
    /// Payload bytes stored directly in the cell.
    pub local_payload: &'a [u8],
    /// First overflow page number, or `None` when the payload is local only.
    pub overflow: Option<u32>,
    /// Number of cell bytes consumed, starting from the cell pointer.
    pub consumed: usize,
}

/// A table B-tree interior cell.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct TableInteriorCell {
    /// Page number of the left child.
    pub left_child: u32,
    /// Largest rowid in the left child subtree.
    pub rowid: i64,
    /// Number of cell bytes consumed, starting from the cell pointer.
    pub consumed: usize,
}

/// An index B-tree leaf cell.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct IndexLeafCell<'a> {
    /// Full payload size in bytes, including overflow pages.
    pub payload_size: usize,
    /// Payload bytes stored directly in the cell.
    pub local_payload: &'a [u8],
    /// First overflow page number, or `None` when the payload is local only.
    pub overflow: Option<u32>,
    /// Number of cell bytes consumed, starting from the cell pointer.
    pub consumed: usize,
}

/// An index B-tree interior cell.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct IndexInteriorCell<'a> {
    /// Page number of the left child.
    pub left_child: u32,
    /// Full payload size in bytes, including overflow pages.
    pub payload_size: usize,
    /// Payload bytes stored directly in the cell.
    pub local_payload: &'a [u8],
    /// First overflow page number, or `None` when the payload is local only.
    pub overflow: Option<u32>,
    /// Number of cell bytes consumed, starting from the cell pointer.
    pub consumed: usize,
}

/// A decoded cell, discriminated by the page type it came from.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Cell<'a> {
    /// A table leaf cell.
    TableLeaf(TableLeafCell<'a>),
    /// A table interior cell.
    TableInterior(TableInteriorCell),
    /// An index leaf cell.
    IndexLeaf(IndexLeafCell<'a>),
    /// An index interior cell.
    IndexInterior(IndexInteriorCell<'a>),
}

impl<'a> Cell<'a> {
    /// Parses one cell according to `page_type`.
    ///
    /// `cell` is the slice returned by [`super::BtreePage::cell`]; bytes after
    /// the cell are ignored. `usable_size` is the usable page size
    /// (`page_size - reserved_bytes`) used for the payload threshold rules.
    ///
    /// # Errors
    ///
    /// Returns [`Error::Protocol`] when a varint or fixed-width field is
    /// truncated, a length does not fit in `usize`, a payload size or overflow
    /// pointer is invalid, an overflow or child page number is zero, or
    /// `usable_size` is outside the SQLite range.
    pub fn parse(cell: &'a [u8], page_type: PageType, usable_size: usize) -> Result<Self> {
        let mut cursor = Cursor::new(cell);
        match page_type {
            PageType::TableLeaf => {
                let payload_size = usize_from_u64(
                    cursor.varint("table leaf payload size")?,
                    "table leaf payload size",
                )?;
                let rowid = cursor.varint("table leaf rowid")? as i64;
                let (local_payload, overflow) = read_payload(
                    &mut cursor,
                    payload_size,
                    usable_size,
                    PayloadKind::TableLeaf,
                    "table leaf payload",
                )?;
                Ok(Self::TableLeaf(TableLeafCell {
                    rowid,
                    payload_size,
                    local_payload,
                    overflow,
                    consumed: cursor.position(),
                }))
            }
            PageType::TableInterior => {
                let left_child = read_page_number(&mut cursor, "table interior left child")?;
                let rowid = cursor.varint("table interior rowid")? as i64;
                Ok(Self::TableInterior(TableInteriorCell {
                    left_child,
                    rowid,
                    consumed: cursor.position(),
                }))
            }
            PageType::IndexLeaf => {
                let payload_size = usize_from_u64(
                    cursor.varint("index leaf payload size")?,
                    "index leaf payload size",
                )?;
                let (local_payload, overflow) = read_payload(
                    &mut cursor,
                    payload_size,
                    usable_size,
                    PayloadKind::Index,
                    "index leaf payload",
                )?;
                Ok(Self::IndexLeaf(IndexLeafCell {
                    payload_size,
                    local_payload,
                    overflow,
                    consumed: cursor.position(),
                }))
            }
            PageType::IndexInterior => {
                let left_child = read_page_number(&mut cursor, "index interior left child")?;
                let payload_size = usize_from_u64(
                    cursor.varint("index interior payload size")?,
                    "index interior payload size",
                )?;
                let (local_payload, overflow) = read_payload(
                    &mut cursor,
                    payload_size,
                    usable_size,
                    PayloadKind::Index,
                    "index interior payload",
                )?;
                Ok(Self::IndexInterior(IndexInteriorCell {
                    left_child,
                    payload_size,
                    local_payload,
                    overflow,
                    consumed: cursor.position(),
                }))
            }
        }
    }
}

fn read_page_number(cursor: &mut Cursor<'_>, what: &str) -> Result<u32> {
    let page = cursor.u32(what)?;
    if page == 0 {
        return Err(Error::Protocol(format!(
            "invalid SQLite {what}: page number must not be 0"
        )));
    }
    Ok(page)
}

fn read_payload<'a>(
    cursor: &mut Cursor<'a>,
    payload_size: usize,
    usable_size: usize,
    kind: PayloadKind,
    what: &str,
) -> Result<(&'a [u8], Option<u32>)> {
    let local_len = local_payload_size(payload_size, usable_size, kind)?;
    let local_payload = cursor.take(local_len, what)?;
    if local_len == payload_size {
        return Ok((local_payload, None));
    }
    let overflow = read_page_number(cursor, "first overflow page")?;
    Ok((local_payload, Some(overflow)))
}
