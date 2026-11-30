//! An object: its metadata, its row in the bucket's database, and the limit
//! on its key.

use rusqlite::{Connection, OptionalExtension, Row, params};
use serde::Serialize;
use tokamak_macros::JsType;

use super::body::Body;
use super::checksum::hex;
use super::failure::Failure;
use super::metadata::{Json, ObjectMetadata};
use super::range::Range;

/// An object row's columns, in the order `R2Object::from_row` reads them.
macro_rules! object_columns {
    () => {
        "key, version, size, etag, uploaded, checksums, http_metadata, custom_metadata, storage_class"
    };
}

pub(super) use object_columns;

pub(super) const FIND_OBJECT: &str =
    concat!("SELECT ", object_columns!(), " FROM objects WHERE key = ?1");

pub(super) const RECORD_OBJECT: &str = concat!(
    "INSERT OR REPLACE INTO objects (",
    object_columns!(),
    ") VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8, ?9)"
);

/// The longest key, in UTF-8 bytes.
pub(super) const MAX_KEY_LENGTH: usize = 1024;

/// An object's metadata, and the range of its body a read returns.
#[derive(Debug, PartialEq, Eq, Serialize, JsType)]
#[serde(rename_all = "camelCase")]
pub(crate) struct R2Object {
    pub(crate) key: String,
    pub(crate) version: String,
    pub(crate) size: u64,
    pub(crate) etag: String,
    /// Milliseconds since the epoch.
    pub(crate) uploaded: i64,
    pub(crate) checksums: Json,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub(crate) http_metadata: Option<Json>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub(crate) custom_metadata: Option<Json>,
    pub(crate) storage_class: String,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub(crate) range: Option<Range>,
}

/// The body of a written object.
pub(super) struct Written {
    pub(super) version: String,
    pub(super) size: u64,
    pub(super) etag: String,
    /// The body's checksums, as JSON.
    pub(super) checksums: String,
}

impl Written {
    /// `body` as an object's body.
    pub(super) fn of(body: &Body) -> Result<Self, Failure> {
        Ok(Self {
            version: body.name.clone(),
            size: body.size,
            etag: hex(&body.md5),
            checksums: body.checksums()?,
        })
    }
}

impl R2Object {
    /// The object `key` with `body`, uploaded at `now` milliseconds since
    /// the epoch.
    pub(super) fn written(key: &str, body: Written, metadata: ObjectMetadata, now: i64) -> Self {
        Self {
            key: key.to_owned(),
            version: body.version,
            size: body.size,
            etag: body.etag,
            uploaded: now,
            checksums: Json(body.checksums),
            http_metadata: Some(metadata.http_metadata),
            custom_metadata: Some(metadata.custom_metadata),
            storage_class: metadata.storage_class,
            range: None,
        }
    }

    /// The object, with its whole body as its range.
    pub(super) fn whole(self) -> Self {
        let range = Range::whole(self.size);
        self.with_range(range)
    }

    pub(super) fn with_range(self, range: Range) -> Self {
        Self {
            range: Some(range),
            ..self
        }
    }

    /// The object in `row`, which has `FIND_OBJECT`'s columns, with the
    /// metadata that `http` and `custom` include.
    pub(super) fn from_row(row: &Row<'_>, http: bool, custom: bool) -> rusqlite::Result<Self> {
        Ok(Self {
            key: row.get(0)?,
            version: row.get(1)?,
            size: row.get(2)?,
            etag: row.get(3)?,
            uploaded: row.get(4)?,
            checksums: Json(row.get(5)?),
            http_metadata: http.then(|| row.get(6).map(Json)).transpose()?,
            custom_metadata: custom.then(|| row.get(7).map(Json)).transpose()?,
            storage_class: row.get(8)?,
            range: None,
        })
    }
}

pub(super) fn find(connection: &Connection, key: &str) -> rusqlite::Result<Option<R2Object>> {
    connection
        .prepare(FIND_OBJECT)?
        .query_row([key], |row| R2Object::from_row(row, true, true))
        .optional()
}

/// Store `object`, which carries its metadata, replacing any with its key.
pub(super) fn record(connection: &Connection, object: &R2Object) -> rusqlite::Result<()> {
    connection.prepare(RECORD_OBJECT)?.execute(params![
        object.key,
        object.version,
        object.size,
        object.etag,
        object.uploaded,
        object.checksums.0,
        object.http_metadata.as_ref().map(|json| &json.0),
        object.custom_metadata.as_ref().map(|json| &json.0),
        object.storage_class,
    ])?;
    Ok(())
}

pub(super) fn validate_key(key: &str) -> Result<(), Failure> {
    if key.len() > MAX_KEY_LENGTH {
        return Err(Failure::InvalidObjectName);
    }
    Ok(())
}
