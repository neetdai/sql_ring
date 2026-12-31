//! Builders for recorded-style SQLite database bytes used by the format tests.
//!
//! The tests exercise only the public parser API and never open a file or
//! contact a database: every page and record is assembled in memory from
//! these helpers.

#![allow(dead_code)]

use ring_orm_sqlite::proto::{DatabaseHeader, HEADER_SIZE, MAGIC, PageType};

/// Encodes a value as a SQLite varint.
pub fn encode_varint(value: u64) -> Vec<u8> {
    if value <= 0x7f {
        return vec![value as u8];
    }
    if value <= 0x00FF_FFFF_FFFF_FFFF {
        let mut groups = Vec::new();
        let mut remaining = value;
        while remaining > 0 {
            groups.push((remaining & 0x7f) as u8);
            remaining >>= 7;
        }
        groups.reverse();
        let len = groups.len();
        for (index, byte) in groups.iter_mut().enumerate() {
            if index + 1 < len {
                *byte |= 0x80;
            }
        }
        return groups;
    }
    let mut out = [0u8; 9];
    out[8] = (value & 0xff) as u8;
    let mut remaining = value >> 8;
    for index in (0..8).rev() {
        out[index] = ((remaining & 0x7f) as u8) | 0x80;
        remaining >>= 7;
    }
    out.to_vec()
}

/// Appends a SQLite varint to `out`.
pub fn push_varint(out: &mut Vec<u8>, value: u64) {
    out.extend_from_slice(&encode_varint(value));
}

/// Builds a valid 100-byte database header.
///
/// `raw_page_size` is the on-disk 16-bit field (pass 1 for a 65536-byte page).
pub fn database_header(raw_page_size: u16, reserved: u8) -> Vec<u8> {
    let mut header = vec![0u8; HEADER_SIZE];
    header[..16].copy_from_slice(MAGIC);
    header[16..18].copy_from_slice(&raw_page_size.to_be_bytes());
    header[18] = 1;
    header[19] = 1;
    header[20] = reserved;
    header[21] = 64;
    header[22] = 32;
    header[23] = 32;
    header[24..28].copy_from_slice(&1u32.to_be_bytes());
    header[28..32].copy_from_slice(&1u32.to_be_bytes());
    header[40..44].copy_from_slice(&1u32.to_be_bytes());
    header[44..48].copy_from_slice(&4u32.to_be_bytes());
    header[56..60].copy_from_slice(&1u32.to_be_bytes());
    header[92..96].copy_from_slice(&1u32.to_be_bytes());
    header[96..100].copy_from_slice(&3_045_000u32.to_be_bytes());
    header
}

/// Builds a record from serial types and a body.
///
/// Tests keep headers below 128 bytes so the header-size varint is one byte.
pub fn record(serial_types: &[u64], body: &[u8]) -> Vec<u8> {
    let mut type_bytes = Vec::new();
    for &serial in serial_types {
        push_varint(&mut type_bytes, serial);
    }
    let header_size = 1usize
        .checked_add(type_bytes.len())
        .expect("test record header fits in usize");
    assert!(
        header_size <= 0x7f,
        "test helper expects a one-byte size varint"
    );
    let mut out = vec![header_size as u8];
    out.extend_from_slice(&type_bytes);
    out.extend_from_slice(body);
    out
}

/// Builds a table leaf cell with an all-local payload.
pub fn table_leaf_cell(payload: &[u8], rowid: u64) -> Vec<u8> {
    let mut out = Vec::new();
    push_varint(&mut out, payload.len() as u64);
    push_varint(&mut out, rowid);
    out.extend_from_slice(payload);
    out
}

/// Builds one B-tree page with the given cells.
///
/// Cells are placed contiguously from the end of the page backwards. For
/// interior page types, pass the rightmost child pointer.
pub fn btree_page(
    page_type: PageType,
    cells: &[Vec<u8>],
    header_offset: usize,
    page_size: usize,
    rightmost: Option<u32>,
) -> Vec<u8> {
    let header_size = if page_type.is_interior() { 12 } else { 8 };
    let pointer_start = header_offset
        .checked_add(header_size)
        .expect("test page header fits in usize");
    let pointer_end = pointer_start
        .checked_add(
            cells
                .len()
                .checked_mul(2)
                .expect("cell count fits in usize"),
        )
        .expect("cell pointer array fits in usize");

    let mut page = vec![0u8; page_size];
    page[header_offset] = page_type.code();
    let count = u16::try_from(cells.len()).expect("test cell count fits in u16");
    page[header_offset + 3..header_offset + 5].copy_from_slice(&count.to_be_bytes());
    if let Some(pointer) = rightmost {
        page[header_offset + 8..header_offset + 12].copy_from_slice(&pointer.to_be_bytes());
    }

    let mut content_start = page_size;
    for (index, cell) in cells.iter().enumerate() {
        content_start = content_start
            .checked_sub(cell.len())
            .expect("test cells fit in the page");
        page[content_start..content_start + cell.len()].copy_from_slice(cell);
        let offset = u16::try_from(content_start).expect("test page offset fits in u16");
        let position = pointer_start + index * 2;
        page[position..position + 2].copy_from_slice(&offset.to_be_bytes());
    }
    assert!(
        content_start >= pointer_end,
        "test cells overlap the pointer array"
    );

    let content_offset = if content_start == 65_536 {
        0u16
    } else {
        u16::try_from(content_start).expect("test cell content offset fits in u16")
    };
    page[header_offset + 5..header_offset + 7].copy_from_slice(&content_offset.to_be_bytes());
    page
}

/// Builds a page 1 containing the database header and a table leaf B-tree.
pub fn page_one(cells: &[Vec<u8>], page_size: usize) -> Vec<u8> {
    let mut page = btree_page(PageType::TableLeaf, cells, HEADER_SIZE, page_size, None);
    let raw_page_size = u16::try_from(page_size).unwrap_or(1);
    let header = database_header(raw_page_size, 0);
    page[..HEADER_SIZE].copy_from_slice(&header);
    page
}

/// Parses `bytes` as a database header, failing the test on error.
pub fn parse_header(bytes: &[u8]) -> DatabaseHeader {
    DatabaseHeader::parse(bytes).expect("test header is valid")
}
