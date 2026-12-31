//! Payload splitting between a B-tree cell and overflow pages.
//!
//! A record can be larger than the space available in its cell. SQLite keeps a
//! computed number of "local" payload bytes in the cell and stores the rest on
//! a linked list of overflow pages. The thresholds depend on the usable page
//! size (`page_size - reserved_bytes`) and on whether the cell belongs to a
//! table leaf or to an index page.
//!
//! The formulas implemented here are from the SQLite database file format:
//!
//! ```text
//! M = ((U - 12) * 32 / 255) - 23
//! K = M + ((P - M) % (U - 4))
//! table leaf: X = U - 35
//! index:      X = ((U - 12) * 64 / 255) - 23
//! local = P if P <= X, else K if K <= X, else M
//! ```
//!
//! where `U` is the usable page size and `P` is the full payload size.

use ring_orm_db::{Error, Result};

/// Which payload threshold rule applies to a cell.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum PayloadKind {
    /// A table B-tree leaf cell (`0x0D`).
    TableLeaf,
    /// An index B-tree leaf or interior cell (`0x0A` or `0x02`).
    Index,
}

/// Computes how many payload bytes are stored inside the cell itself.
///
/// `usable_size` is the page size minus the reserved bytes from the database
/// header. The remaining bytes, if any, live on a chain of overflow pages
/// starting at the page number stored right after the local payload.
///
/// # Errors
///
/// Returns [`Error::Protocol`] when `usable_size` is outside the SQLite range
/// (480 through 65536 bytes).
pub fn local_payload_size(
    payload_size: usize,
    usable_size: usize,
    kind: PayloadKind,
) -> Result<usize> {
    if !(480..=65_536).contains(&usable_size) {
        return Err(Error::Protocol(format!(
            "invalid SQLite usable page size {usable_size}: expected 480 through 65536"
        )));
    }
    let usable = usable_size as u64;
    let payload = payload_size as u64;

    let m = ((usable - 12) * 32 / 255) - 23;
    let x = match kind {
        PayloadKind::TableLeaf => usable - 35,
        PayloadKind::Index => ((usable - 12) * 64 / 255) - 23,
    };

    let local = if payload <= x {
        payload
    } else {
        let k = m + ((payload - m) % (usable - 4));
        if k <= x { k } else { m }
    };

    usize::try_from(local).map_err(|_| {
        Error::Protocol(format!(
            "local SQLite payload size {local} does not fit in usize"
        ))
    })
}

/// Computes how many overflow pages hold the non-local part of a payload.
///
/// Each overflow page stores `usable_size - 4` payload bytes after its 4-byte
/// next-page pointer. Returns 0 when the whole payload fits in the cell.
///
/// # Errors
///
/// Returns [`Error::Protocol`] when `local_size` exceeds `payload_size` or the
/// usable page size is too small to hold a single overflow byte.
pub fn overflow_page_count(
    payload_size: usize,
    local_size: usize,
    usable_size: usize,
) -> Result<usize> {
    let remainder = payload_size.checked_sub(local_size).ok_or_else(|| {
        Error::Protocol(format!(
            "local payload size {local_size} exceeds full payload size {payload_size}"
        ))
    })?;
    if remainder == 0 {
        return Ok(0);
    }
    let per_page = usable_size.checked_sub(4).ok_or_else(|| {
        Error::Protocol(format!(
            "usable page size {usable_size} cannot hold an overflow page header"
        ))
    })?;
    if per_page == 0 {
        return Err(Error::Protocol(format!(
            "usable page size {usable_size} leaves no room for overflow payload"
        )));
    }
    remainder
        .checked_add(per_page - 1)
        .map(|rounded| rounded / per_page)
        .ok_or_else(|| Error::Protocol("SQLite overflow page count overflows usize".into()))
}

/// A view of one overflow page.
///
/// `data` starts after the 4-byte next-page pointer and ends at the usable
/// size of the page; reserved trailing bytes are excluded.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct OverflowPage<'a> {
    /// Page number of the next overflow page, or 0 for the last page.
    pub next: u32,
    /// Payload bytes stored on this page.
    pub data: &'a [u8],
}

/// Decodes one overflow page.
///
/// `page` should be a complete database page. Only its first `usable_size`
/// bytes are used; the 4-byte big-endian next-page pointer comes first, then
/// payload bytes.
///
/// # Errors
///
/// Returns [`Error::Protocol`] when `page` is shorter than `usable_size`, or
/// `usable_size` is smaller than the 4-byte page header.
pub fn decode_overflow_page(page: &[u8], usable_size: usize) -> Result<OverflowPage<'_>> {
    if usable_size < 4 {
        return Err(Error::Protocol(format!(
            "invalid SQLite usable page size {usable_size}: an overflow page needs at least 4 bytes"
        )));
    }
    let usable = page.get(..usable_size).ok_or_else(|| {
        Error::Protocol(format!(
            "truncated SQLite overflow page: need {usable_size} bytes, page has {}",
            page.len()
        ))
    })?;
    let Some(header) = usable.first_chunk::<4>() else {
        return Err(Error::Protocol(
            "truncated SQLite overflow page header".into(),
        ));
    };
    let next = u32::from_be_bytes(*header);
    let data = usable.get(4..).ok_or_else(|| {
        Error::Protocol("truncated SQLite overflow page: missing payload bytes".into())
    })?;
    Ok(OverflowPage { next, data })
}
