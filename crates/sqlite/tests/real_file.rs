//! Parse a real SQLite database file recorded as a test fixture.
//!
//! The 1 KiB fixture has a 512-byte page size and two pages:
//!
//! - page 1: `sqlite_schema` with one row for `users`;
//! - page 2: `users` with one row `(id = 1, name = "alice")`.
//!
//! It was created by SQLite 3.41.2 with:
//!
//! ```sql
//! PRAGMA page_size = 512;
//! CREATE TABLE users(id INTEGER PRIMARY KEY, name TEXT NOT NULL);
//! INSERT INTO users(name) VALUES ('alice');
//! ```

use ring_orm_sqlite::proto::{
    BtreePage, Cell, DatabaseHeader, PageType, Record, TextEncoding, Value,
};

const SAMPLE: &[u8] = include_bytes!("fixtures/schema.db");
const PAGE_SIZE: usize = 512;

#[test]
fn parses_a_real_sqlite_database() {
    let header = DatabaseHeader::parse(SAMPLE).expect("fixture header is valid");
    assert_eq!(header.page_size, PAGE_SIZE as u32);
    assert_eq!(header.usable_size(), PAGE_SIZE as u32);
    assert_eq!(header.schema_format, 4);
    assert_eq!(header.text_encoding, TextEncoding::Utf8);
    assert_eq!(header.database_pages, 2);
    assert_eq!(SAMPLE.len(), PAGE_SIZE * 2);

    let page_one = SAMPLE.get(..PAGE_SIZE).expect("page 1 exists");
    let schema_page = BtreePage::parse(page_one, 1).expect("schema page is valid");
    assert_eq!(schema_page.page_type(), PageType::TableLeaf);
    assert_eq!(schema_page.cell_count(), 1);
    let Cell::TableLeaf(cell) = Cell::parse(
        schema_page.cell(0).expect("schema cell exists"),
        schema_page.page_type(),
        header.usable_size() as usize,
    )
    .expect("schema cell is valid") else {
        panic!("page 1 must be a table leaf page");
    };
    let schema = Record::parse(cell.local_payload).expect("schema record is valid");
    let values: Vec<Value<'_>> = schema.iter().collect();
    assert_eq!(
        values,
        vec![
            Value::Text(b"table"),
            Value::Text(b"users"),
            Value::Text(b"users"),
            Value::Integer(2),
            Value::Text(b"CREATE TABLE users(id INTEGER PRIMARY KEY, name TEXT NOT NULL)"),
        ]
    );

    let page_two = SAMPLE.get(PAGE_SIZE..).expect("page 2 exists");
    let table_page = BtreePage::parse(page_two, 2).expect("table page is valid");
    assert_eq!(table_page.page_type(), PageType::TableLeaf);
    assert_eq!(table_page.cell_count(), 1);
    let Cell::TableLeaf(cell) = Cell::parse(
        table_page.cell(0).expect("row cell exists"),
        table_page.page_type(),
        header.usable_size() as usize,
    )
    .expect("row cell is valid") else {
        panic!("page 2 must be a table leaf page");
    };
    assert_eq!(cell.rowid, 1);
    let row = Record::parse(cell.local_payload).expect("row record is valid");
    let values: Vec<Value<'_>> = row.iter().collect();
    // INTEGER PRIMARY KEY is a rowid alias: SQLite stores NULL in the record
    // and keeps the value in the cell's rowid field.
    assert_eq!(values, vec![Value::Null, Value::Text(b"alice")]);
}
