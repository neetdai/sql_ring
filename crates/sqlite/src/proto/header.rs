//! The 100-byte SQLite database file header.
//!
//! The header lives at the start of page 1 and is the only part of the file
//! whose meaning is independent of the page size. Parsing validates the fixed
//! invariants that every well-formed SQLite 3 database satisfies: the magic
//! string, page-size encoding, embedded payload fractions, schema format, text
//! encoding, and the reserved region.

use ring_orm_db::{Error, Result};

use super::cursor::Cursor;

/// The 16-byte file magic that starts every SQLite 3 database.
pub const MAGIC: &[u8; 16] = b"SQLite format 3\0";

/// Size of the database header in bytes.
pub const HEADER_SIZE: usize = 100;

/// Smallest usable page size accepted by SQLite.
const MIN_USABLE_PAGE_SIZE: u32 = 480;

/// How SQLite stores text values in the database.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum TextEncoding {
    /// UTF-8 (the header stores 0 or 1).
    Utf8,
    /// UTF-16 little endian (header value 2).
    Utf16Le,
    /// UTF-16 big endian (header value 3).
    Utf16Be,
}

/// A validated view of the 100-byte database header.
///
/// All fields are copied values; the header does not borrow the input buffer.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct DatabaseHeader {
    /// Actual page size in bytes (512..=65536, including the 1 → 65536 encoding).
    pub page_size: u32,
    /// File format write version: 1 for legacy, 2 for WAL.
    pub write_version: u8,
    /// File format read version: 1 for legacy, 2 for WAL.
    pub read_version: u8,
    /// Bytes reserved at the end of every page.
    pub reserved_bytes: u8,
    /// File change counter.
    pub change_counter: u32,
    /// Number of pages in the database, as recorded in the header.
    ///
    /// The value is authoritative only when it is non-zero and
    /// [`Self::change_counter`] equals [`Self::version_valid_for`]; SQLite
    /// documents the full rule in the database file format.
    pub database_pages: u32,
    /// Page number of the first freelist trunk page, or 0 when there is none.
    pub first_freelist_trunk: u32,
    /// Total number of freelist pages.
    pub freelist_pages: u32,
    /// Schema cookie: changes whenever the database schema changes.
    pub schema_cookie: u32,
    /// Schema format number (1 through 4).
    pub schema_format: u32,
    /// Suggested default page cache size; negative values are KiB hints.
    pub default_page_cache_size: i32,
    /// Largest root B-tree page when auto/incremental vacuum is enabled, else 0.
    pub largest_root_page: u32,
    /// Text encoding used for all text values.
    pub text_encoding: TextEncoding,
    /// Application-defined user version.
    pub user_version: u32,
    /// Incremental-vacuum mode: 0 off, 1 on, 2 on and already in progress.
    pub incremental_vacuum: u32,
    /// Application-defined application ID.
    pub application_id: u32,
    /// Version-valid-for number paired with [`Self::change_counter`].
    pub version_valid_for: u32,
    /// SQLite library version number that last modified the file.
    pub sqlite_version: u32,
}

impl DatabaseHeader {
    /// Parses and validates the 100-byte database header.
    ///
    /// Only the first [`HEADER_SIZE`] bytes of `bytes` are read; passing a full
    /// first page is allowed.
    ///
    /// # Errors
    ///
    /// Returns [`Error::Protocol`] when the input is shorter than the header,
    /// the magic does not match, the page size or payload fractions are
    /// invalid, the usable page size is below 480 bytes, the read/write format
    /// versions are not 1 or 2, the schema format is not 1 through 4, the text
    /// encoding is unknown, or the reserved header region is non-zero.
    pub fn parse(bytes: &[u8]) -> Result<Self> {
        let mut cursor = Cursor::new(bytes);
        let magic = cursor.take(16, "database magic")?;
        if magic != MAGIC {
            return Err(Error::Protocol(
                "not a SQLite 3 database: the 16-byte magic header does not match".into(),
            ));
        }

        let raw_page_size = cursor.u16("page size")?;
        let page_size: u32 = match raw_page_size {
            1 => 65_536,
            size if (512..=32_768).contains(&size) && size.is_power_of_two() => u32::from(size),
            other => {
                return Err(Error::Protocol(format!(
                    "invalid SQLite page size encoding {other}: expected a power of two in 512..=32768, or 1 for 65536"
                )));
            }
        };

        let write_version = cursor.u8("write version")?;
        if !(1..=2).contains(&write_version) {
            return Err(Error::Protocol(format!(
                "invalid SQLite write format version {write_version}: expected 1 or 2"
            )));
        }
        let read_version = cursor.u8("read version")?;
        if !(1..=2).contains(&read_version) {
            return Err(Error::Protocol(format!(
                "invalid SQLite read format version {read_version}: expected 1 or 2"
            )));
        }

        let reserved_bytes = cursor.u8("reserved bytes per page")?;
        let max_embedded = cursor.u8("maximum embedded payload fraction")?;
        if max_embedded != 64 {
            return Err(Error::Protocol(format!(
                "invalid SQLite maximum embedded payload fraction {max_embedded}: expected 64"
            )));
        }
        let min_embedded = cursor.u8("minimum embedded payload fraction")?;
        if min_embedded != 32 {
            return Err(Error::Protocol(format!(
                "invalid SQLite minimum embedded payload fraction {min_embedded}: expected 32"
            )));
        }
        let leaf_payload = cursor.u8("leaf payload fraction")?;
        if leaf_payload != 32 {
            return Err(Error::Protocol(format!(
                "invalid SQLite leaf payload fraction {leaf_payload}: expected 32"
            )));
        }

        let change_counter = cursor.u32("file change counter")?;
        let database_pages = cursor.u32("database page count")?;
        let first_freelist_trunk = cursor.u32("first freelist trunk page")?;
        let freelist_pages = cursor.u32("freelist page count")?;
        let schema_cookie = cursor.u32("schema cookie")?;
        let schema_format = cursor.u32("schema format number")?;
        if !(1..=4).contains(&schema_format) {
            return Err(Error::Protocol(format!(
                "invalid SQLite schema format number {schema_format}: expected 1 through 4"
            )));
        }
        let default_page_cache_size = cursor.u32("default page cache size")? as i32;
        let largest_root_page = cursor.u32("largest root page")?;

        let text_encoding_raw = cursor.u32("text encoding")?;
        let text_encoding = match text_encoding_raw {
            0 | 1 => TextEncoding::Utf8,
            2 => TextEncoding::Utf16Le,
            3 => TextEncoding::Utf16Be,
            other => {
                return Err(Error::Protocol(format!(
                    "invalid SQLite text encoding {other}: expected 0 through 3"
                )));
            }
        };

        let user_version = cursor.u32("user version")?;
        let incremental_vacuum = cursor.u32("incremental vacuum mode")?;
        let application_id = cursor.u32("application id")?;

        let reserved_tail = cursor.take(20, "reserved header bytes")?;
        if reserved_tail.iter().any(|&byte| byte != 0) {
            return Err(Error::Protocol(
                "invalid SQLite header: the 20 reserved bytes at offset 72 must be zero".into(),
            ));
        }

        let version_valid_for = cursor.u32("version-valid-for number")?;
        let sqlite_version = cursor.u32("SQLite version number")?;

        let usable_size = page_size.checked_sub(u32::from(reserved_bytes)).ok_or_else(|| {
            Error::Protocol(format!(
                "invalid SQLite page layout: reserved bytes {reserved_bytes} exceed page size {page_size}"
            ))
        })?;
        if usable_size < MIN_USABLE_PAGE_SIZE {
            return Err(Error::Protocol(format!(
                "invalid SQLite usable page size {usable_size}: must be at least {MIN_USABLE_PAGE_SIZE}"
            )));
        }

        Ok(Self {
            page_size,
            write_version,
            read_version,
            reserved_bytes,
            change_counter,
            database_pages,
            first_freelist_trunk,
            freelist_pages,
            schema_cookie,
            schema_format,
            default_page_cache_size,
            largest_root_page,
            text_encoding,
            user_version,
            incremental_vacuum,
            application_id,
            version_valid_for,
            sqlite_version,
        })
    }

    /// Returns the number of usable bytes in each page.
    ///
    /// This is [`Self::page_size`] minus [`Self::reserved_bytes`]. Parsed
    /// headers guarantee a value of at least 480.
    pub fn usable_size(&self) -> u32 {
        self.page_size
            .saturating_sub(u32::from(self.reserved_bytes))
    }
}
