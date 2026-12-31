//! B-tree pages.
//!
//! A B-tree page begins with an 8-byte header (12 bytes for interior pages),
//! followed by an array of 2-byte cell pointers. Page 1 is special: its first
//! 100 bytes are the database header, so the B-tree header starts at offset
//! 100. Cell offsets in the pointer array are always relative to the start of
//! the page.
//!
//! [`BtreePage::parse`] validates the header, the pointer array, and every
//! cell pointer once; [`BtreePage::cell`] then returns a borrowed slice of the
//! page for a cell, which is passed to `Cell::parse`.

use ring_orm_db::{Error, Result};

use super::cursor::Cursor;
use super::header::HEADER_SIZE;

/// Type tag stored at the start of a B-tree page.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum PageType {
    /// Index B-tree interior page (`0x02`).
    IndexInterior,
    /// Table B-tree interior page (`0x05`).
    TableInterior,
    /// Index B-tree leaf page (`0x0A`).
    IndexLeaf,
    /// Table B-tree leaf page (`0x0D`).
    TableLeaf,
}

impl PageType {
    /// Converts the on-disk page type byte into a [`PageType`].
    ///
    /// # Errors
    ///
    /// Returns [`Error::Protocol`] for any byte other than `0x02`, `0x05`,
    /// `0x0A`, or `0x0D`.
    pub fn from_byte(byte: u8) -> Result<Self> {
        match byte {
            0x02 => Ok(Self::IndexInterior),
            0x05 => Ok(Self::TableInterior),
            0x0A => Ok(Self::IndexLeaf),
            0x0D => Ok(Self::TableLeaf),
            other => Err(Error::Protocol(format!(
                "unknown SQLite B-tree page type {other:#04x}"
            ))),
        }
    }

    /// Returns the on-disk type byte.
    pub fn code(self) -> u8 {
        match self {
            Self::IndexInterior => 0x02,
            Self::TableInterior => 0x05,
            Self::IndexLeaf => 0x0A,
            Self::TableLeaf => 0x0D,
        }
    }

    /// Returns `true` for leaf pages.
    pub fn is_leaf(self) -> bool {
        matches!(self, Self::IndexLeaf | Self::TableLeaf)
    }

    /// Returns `true` for interior pages.
    pub fn is_interior(self) -> bool {
        matches!(self, Self::IndexInterior | Self::TableInterior)
    }

    /// Returns `true` for table B-tree pages (leaf or interior).
    pub fn is_table(self) -> bool {
        matches!(self, Self::TableLeaf | Self::TableInterior)
    }

    /// Returns `true` for index B-tree pages (leaf or interior).
    pub fn is_index(self) -> bool {
        matches!(self, Self::IndexLeaf | Self::IndexInterior)
    }
}

/// A validated view of one B-tree page.
///
/// The view borrows the page bytes; cells are returned as slices starting at
/// their pointer offset and extending to the end of the page. Parsing the cell
/// (`Cell::parse`) determines its exact extent.
#[derive(Debug, Clone, Copy)]
pub struct BtreePage<'a> {
    page: &'a [u8],
    page_number: u32,
    header_offset: usize,
    page_type: PageType,
    first_freeblock: u16,
    cell_count: u16,
    cell_content_offset: usize,
    fragmented_free_bytes: u8,
    rightmost_pointer: Option<u32>,
    cell_pointer_start: usize,
}

impl<'a> BtreePage<'a> {
    /// Parses and validates the B-tree page header and cell pointer array.
    ///
    /// `page` must be one complete database page. `page_number` is 1-based;
    /// page 1's B-tree header is read at offset [`HEADER_SIZE`] after the
    /// database header.
    ///
    /// # Errors
    ///
    /// Returns [`Error::Protocol`] when the page is too short for the header
    /// or pointer array, the page type is unknown, the cell content area or a
    /// cell pointer lies outside the page, an interior page has a zero
    /// rightmost pointer, or the cell pointer array overlaps the cell content
    /// area.
    pub fn parse(page: &'a [u8], page_number: u32) -> Result<Self> {
        if page_number == 0 {
            return Err(Error::Protocol(
                "invalid SQLite page number 0: page numbers are 1-based".into(),
            ));
        }
        let header_offset = if page_number == 1 { HEADER_SIZE } else { 0 };

        let mut cursor = Cursor::new(page);
        cursor.skip(header_offset, "B-tree page header offset")?;

        let page_type = PageType::from_byte(cursor.u8("B-tree page type")?)?;
        let first_freeblock = cursor.u16("first freeblock offset")?;
        let cell_count = cursor.u16("number of cells")?;
        let raw_content_offset = cursor.u16("cell content area offset")?;
        let fragmented_free_bytes = cursor.u8("fragmented free bytes")?;
        let rightmost_pointer = if page_type.is_interior() {
            let pointer = cursor.u32("rightmost child page")?;
            if pointer == 0 {
                return Err(Error::Protocol(
                    "invalid SQLite interior page: the rightmost child pointer is 0".into(),
                ));
            }
            Some(pointer)
        } else {
            None
        };

        let header_size = if page_type.is_interior() { 12 } else { 8 };
        let cell_pointer_start = header_offset
            .checked_add(header_size)
            .ok_or_else(|| Error::Protocol("SQLite B-tree header offset overflows usize".into()))?;
        let pointer_array_bytes = usize::from(cell_count).checked_mul(2).ok_or_else(|| {
            Error::Protocol("SQLite cell pointer array size overflows usize".into())
        })?;
        let pointer_array_end = cell_pointer_start
            .checked_add(pointer_array_bytes)
            .ok_or_else(|| {
                Error::Protocol("SQLite cell pointer array end overflows usize".into())
            })?;
        if pointer_array_end > page.len() {
            return Err(Error::Protocol(format!(
                "truncated SQLite B-tree page: cell pointer array ends at {pointer_array_end}, page has {} bytes",
                page.len()
            )));
        }

        // A zero offset encodes 65536, the end of a 64 KiB page. It is only
        // meaningful when the page is actually that large.
        let cell_content_offset = if raw_content_offset == 0 {
            65_536
        } else {
            usize::from(raw_content_offset)
        };
        if cell_content_offset > page.len() {
            return Err(Error::Protocol(format!(
                "invalid SQLite cell content offset {cell_content_offset}: page has {} bytes",
                page.len()
            )));
        }
        if cell_content_offset < pointer_array_end {
            return Err(Error::Protocol(format!(
                "invalid SQLite cell content offset {cell_content_offset}: cell pointer array ends at {pointer_array_end}"
            )));
        }

        for index in 0..usize::from(cell_count) {
            let offset = usize::from(cursor.u16("cell pointer")?);
            if offset < cell_content_offset || offset >= page.len() {
                return Err(Error::Protocol(format!(
                    "invalid SQLite cell pointer {offset} at index {index}: page size is {} and cell content starts at {cell_content_offset}",
                    page.len()
                )));
            }
        }

        Ok(Self {
            page,
            page_number,
            header_offset,
            page_type,
            first_freeblock,
            cell_count,
            cell_content_offset,
            fragmented_free_bytes,
            rightmost_pointer,
            cell_pointer_start,
        })
    }

    /// Returns the 1-based page number this view was parsed with.
    pub fn page_number(&self) -> u32 {
        self.page_number
    }

    /// Returns the offset of the B-tree header within the page (0 or 100).
    pub fn header_offset(&self) -> usize {
        self.header_offset
    }

    /// Returns the B-tree page type.
    pub fn page_type(&self) -> PageType {
        self.page_type
    }

    /// Returns the offset of the first freeblock, or 0 when there is none.
    pub fn first_freeblock(&self) -> u16 {
        self.first_freeblock
    }

    /// Returns the number of cells on the page.
    pub fn cell_count(&self) -> u16 {
        self.cell_count
    }

    /// Returns the decoded offset where the cell content area starts.
    pub fn cell_content_offset(&self) -> usize {
        self.cell_content_offset
    }

    /// Returns the number of fragmented free bytes.
    pub fn fragmented_free_bytes(&self) -> u8 {
        self.fragmented_free_bytes
    }

    /// Returns the rightmost child pointer of an interior page.
    pub fn rightmost_pointer(&self) -> Option<u32> {
        self.rightmost_pointer
    }

    /// Returns the cell pointer at `index`, or `None` when out of range.
    pub fn cell_offset(&self, index: usize) -> Option<u16> {
        if index >= usize::from(self.cell_count) {
            return None;
        }
        let start = self.cell_pointer_start.checked_add(index.checked_mul(2)?)?;
        let end = start.checked_add(2)?;
        let bytes = self.page.get(start..end)?;
        let chunk = bytes.first_chunk::<2>()?;
        Some(u16::from_be_bytes(*chunk))
    }

    /// Returns the raw bytes of the cell at `index`, from its pointer offset
    /// to the end of the page.
    ///
    /// The slice is not the cell's exact extent: pass it to `Cell::parse` (or
    /// read the cell's own length prefix) to determine how many bytes belong
    /// to the cell.
    pub fn cell(&self, index: usize) -> Option<&'a [u8]> {
        let offset = usize::from(self.cell_offset(index)?);
        self.page.get(offset..)
    }
}
