//! B-tree page, cell, payload, and end-to-end schema record tests.

mod support;

use ring_orm_sqlite::proto::PayloadKind;
use ring_orm_sqlite::proto::{
    BtreePage, Cell, PageType, Record, Value, decode_overflow_page, local_payload_size,
    overflow_page_count,
};
use support::{btree_page, database_header, page_one, push_varint, record, table_leaf_cell};

#[test]
fn local_payload_thresholds_follow_the_sqlite_formulas() {
    // U = 512: table X = 477, index X = 102, M = 39.
    assert_eq!(
        local_payload_size(477, 512, PayloadKind::TableLeaf).unwrap(),
        477
    );
    assert_eq!(
        local_payload_size(478, 512, PayloadKind::TableLeaf).unwrap(),
        39
    );
    assert_eq!(
        local_payload_size(600, 512, PayloadKind::TableLeaf).unwrap(),
        92
    );
    assert_eq!(
        local_payload_size(102, 512, PayloadKind::Index).unwrap(),
        102
    );
    assert_eq!(
        local_payload_size(103, 512, PayloadKind::Index).unwrap(),
        39
    );
    assert_eq!(
        local_payload_size(600, 512, PayloadKind::Index).unwrap(),
        92
    );
    assert_eq!(
        local_payload_size(0, 512, PayloadKind::TableLeaf).unwrap(),
        0
    );
}

#[test]
fn rejects_out_of_range_usable_sizes() {
    assert!(local_payload_size(10, 479, PayloadKind::TableLeaf).is_err());
    assert!(local_payload_size(10, 65_537, PayloadKind::Index).is_err());
    assert!(overflow_page_count(10, 11, 512).is_err());
    assert_eq!(overflow_page_count(600, 92, 512).unwrap(), 1);
    assert_eq!(overflow_page_count(1000, 100, 512).unwrap(), 2);
    assert_eq!(overflow_page_count(100, 100, 512).unwrap(), 0);
}

#[test]
fn parses_table_leaf_page_and_cells() {
    let record_one = record(&[1], &[42]);
    let cell_one = table_leaf_cell(&record_one, 1);
    let record_two = record(&[1], &[7]);
    let cell_two = table_leaf_cell(&record_two, 2);
    let page_bytes = btree_page(
        PageType::TableLeaf,
        &[cell_one.clone(), cell_two.clone()],
        0,
        512,
        None,
    );

    let page = BtreePage::parse(&page_bytes, 2).expect("page is valid");
    assert_eq!(page.page_type(), PageType::TableLeaf);
    assert_eq!(page.page_number(), 2);
    assert_eq!(page.cell_count(), 2);
    assert_eq!(page.rightmost_pointer(), None);
    assert_eq!(page.cell_offset(0), Some(512 - cell_one.len() as u16));
    assert_eq!(
        page.cell_offset(1),
        Some(512 - (cell_one.len() + cell_two.len()) as u16)
    );
    assert_eq!(page.cell_offset(2), None);
    assert_eq!(page.cell(2), None);

    let first = Cell::parse(page.cell(0).expect("cell exists"), page.page_type(), 512)
        .expect("cell is valid");
    let Cell::TableLeaf(first) = first else {
        panic!("expected a table leaf cell");
    };
    assert_eq!(first.rowid, 1);
    assert_eq!(first.payload_size, record_one.len());
    assert_eq!(first.local_payload, record_one.as_slice());
    assert_eq!(first.overflow, None);
    assert_eq!(first.consumed, cell_one.len());
}

#[test]
fn page_one_reads_the_btree_header_after_the_database_header() {
    let payload = record(&[1], &[9]);
    let cell = table_leaf_cell(&payload, 7);
    let cell_len = cell.len();
    let page_bytes = page_one(&[cell], 512);
    let page = BtreePage::parse(&page_bytes, 1).expect("page one is valid");
    assert_eq!(page.header_offset(), 100);
    assert_eq!(page.page_type(), PageType::TableLeaf);
    assert_eq!(page.cell_count(), 1);
    assert_eq!(page.cell_offset(0), Some(512 - cell_len as u16));
    assert_eq!(database_header(512, 0).as_slice(), &page_bytes[..100]);
}

#[test]
fn parses_interior_pages_and_children() {
    let mut cell_bytes = Vec::new();
    cell_bytes.extend_from_slice(&2u32.to_be_bytes());
    push_varint(&mut cell_bytes, 5);
    let page_bytes = btree_page(
        PageType::TableInterior,
        &[cell_bytes.clone()],
        0,
        512,
        Some(3),
    );
    let page = BtreePage::parse(&page_bytes, 4).expect("interior page is valid");
    assert_eq!(page.page_type(), PageType::TableInterior);
    assert_eq!(page.rightmost_pointer(), Some(3));
    let cell = Cell::parse(page.cell(0).expect("cell exists"), page.page_type(), 512)
        .expect("interior cell is valid");
    let Cell::TableInterior(cell) = cell else {
        panic!("expected a table interior cell");
    };
    assert_eq!(cell.left_child, 2);
    assert_eq!(cell.rowid, 5);
    assert_eq!(cell.consumed, cell_bytes.len());
}

#[test]
fn parses_index_cells_with_and_without_children() {
    let leaf_payload = record(&[15], b"x");
    let mut leaf_cell = Vec::new();
    push_varint(&mut leaf_cell, leaf_payload.len() as u64);
    leaf_cell.extend_from_slice(&leaf_payload);
    let Cell::IndexLeaf(leaf) =
        Cell::parse(&leaf_cell, PageType::IndexLeaf, 512).expect("index leaf cell is valid")
    else {
        panic!("expected an index leaf cell");
    };
    assert_eq!(leaf.local_payload, leaf_payload.as_slice());
    assert_eq!(leaf.overflow, None);

    let mut interior_cell = Vec::new();
    interior_cell.extend_from_slice(&9u32.to_be_bytes());
    push_varint(&mut interior_cell, leaf_payload.len() as u64);
    interior_cell.extend_from_slice(&leaf_payload);
    let Cell::IndexInterior(interior) = Cell::parse(&interior_cell, PageType::IndexInterior, 512)
        .expect("index interior cell is valid")
    else {
        panic!("expected an index interior cell");
    };
    assert_eq!(interior.left_child, 9);
    assert_eq!(interior.local_payload, leaf_payload.as_slice());
}

#[test]
fn table_leaf_cell_with_overflow_reads_the_first_overflow_page() {
    let mut cell_bytes = Vec::new();
    push_varint(&mut cell_bytes, 478);
    push_varint(&mut cell_bytes, 1);
    cell_bytes.extend_from_slice(&[0xaa; 39]);
    cell_bytes.extend_from_slice(&9u32.to_be_bytes());
    let Cell::TableLeaf(cell) =
        Cell::parse(&cell_bytes, PageType::TableLeaf, 512).expect("overflowing cell is valid")
    else {
        panic!("expected a table leaf cell");
    };
    assert_eq!(cell.payload_size, 478);
    assert_eq!(cell.local_payload.len(), 39);
    assert!(cell.local_payload.iter().all(|&byte| byte == 0xaa));
    assert_eq!(cell.overflow, Some(9));
    assert_eq!(cell.consumed, cell_bytes.len());
}

#[test]
fn table_leaf_cell_rejects_a_zero_overflow_pointer() {
    let mut cell = vec![0x83, 0x5e, 0x01]; // payload size 478, rowid 1
    cell.extend_from_slice(&[0xaa; 39]);
    cell.extend_from_slice(&[0, 0, 0, 0]);
    assert!(Cell::parse(&cell, PageType::TableLeaf, 512).is_err());
}

#[test]
fn index_leaf_cell_with_overflow_uses_the_index_threshold() {
    let mut cell = Vec::new();
    push_varint(&mut cell, 600);
    cell.extend_from_slice(&[0xbb; 92]);
    cell.extend_from_slice(&11u32.to_be_bytes());
    let Cell::IndexLeaf(cell) =
        Cell::parse(&cell, PageType::IndexLeaf, 512).expect("overflowing index cell is valid")
    else {
        panic!("expected an index leaf cell");
    };
    assert_eq!(cell.payload_size, 600);
    assert_eq!(cell.local_payload.len(), 92);
    assert_eq!(cell.overflow, Some(11));
}

#[test]
fn decodes_overflow_pages() {
    let mut page = vec![0u8; 512];
    page[..4].copy_from_slice(&7u32.to_be_bytes());
    page[4..].fill(0xab);
    let overflow = decode_overflow_page(&page, 512).expect("overflow page is valid");
    assert_eq!(overflow.next, 7);
    assert_eq!(overflow.data.len(), 508);
    assert!(overflow.data.iter().all(|&byte| byte == 0xab));

    assert!(decode_overflow_page(&page, 3).is_err());
    assert!(decode_overflow_page(&page[..4], 512).is_err());
}

#[test]
fn rejects_malformed_pages() {
    let page_bytes = btree_page(
        PageType::TableLeaf,
        &[table_leaf_cell(&[0x02, 0, 0], 1)],
        0,
        512,
        None,
    );

    let mut unknown_type = page_bytes.clone();
    unknown_type[0] = 0x03;
    assert!(BtreePage::parse(&unknown_type, 2).is_err());

    let mut bad_pointer = page_bytes.clone();
    bad_pointer[8..10].copy_from_slice(&1u16.to_be_bytes());
    assert!(BtreePage::parse(&bad_pointer, 2).is_err());

    assert!(BtreePage::parse(&page_bytes[..8], 2).is_err());
    assert!(BtreePage::parse(&page_bytes, 0).is_err());
}

#[test]
fn parses_a_sqlite_schema_record_end_to_end() {
    let sql = "CREATE TABLE users(id INTEGER PRIMARY KEY)";
    let sql_serial = 13 + 2 * sql.len() as u64;
    let payload = record(
        &[23, 23, 23, 1, sql_serial],
        &[
            b"table".as_slice(),
            b"users".as_slice(),
            b"users".as_slice(),
            &[2],
            sql.as_bytes(),
        ]
        .concat(),
    );
    let cell = table_leaf_cell(&payload, 1);
    let mut page_bytes = btree_page(PageType::TableLeaf, &[cell], 100, 512, None);
    page_bytes[..100].copy_from_slice(&database_header(512, 0));

    let header =
        ring_orm_sqlite::proto::DatabaseHeader::parse(&page_bytes).expect("header is valid");
    assert_eq!(header.usable_size(), 512);
    let page = BtreePage::parse(&page_bytes, 1).expect("schema page is valid");
    let Cell::TableLeaf(cell) =
        Cell::parse(page.cell(0).expect("schema cell"), page.page_type(), 512)
            .expect("schema cell is valid")
    else {
        panic!("expected a table leaf cell");
    };
    assert_eq!(cell.rowid, 1);
    let schema = Record::parse(cell.local_payload).expect("schema record is valid");
    let values: Vec<Value<'_>> = schema.iter().collect();
    assert_eq!(
        values,
        vec![
            Value::Text(b"table"),
            Value::Text(b"users"),
            Value::Text(b"users"),
            Value::Integer(2),
            Value::Text(sql.as_bytes()),
        ]
    );
}

#[test]
fn negative_rowids_use_the_full_nine_byte_varint() {
    let mut cell_bytes = Vec::new();
    push_varint(&mut cell_bytes, 3);
    push_varint(&mut cell_bytes, u64::MAX); // -1 as a signed rowid
    cell_bytes.extend_from_slice(&[0x02, 0x01, 0x2a]);
    let Cell::TableLeaf(cell) =
        Cell::parse(&cell_bytes, PageType::TableLeaf, 512).expect("negative rowid cell is valid")
    else {
        panic!("expected a table leaf cell");
    };
    assert_eq!(cell.rowid, -1);
    assert_eq!(cell.consumed, cell_bytes.len());
}
