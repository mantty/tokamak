//! A bucket: its objects' rows and bodies, and reading, writing and deleting
//! them.

use std::collections::HashSet;
use std::fs;
use std::path::{Path, PathBuf};
use std::sync::Mutex;

use rusqlite::{Connection, OptionalExtension};

use super::super::sqlite;
use super::super::store::{Location, Open, remove_entries, text};
use super::body::{Body, BodyReader, BodyWriter};
use super::checksum::Checksum;
use super::failure::Failure;
use super::object::{R2Object, Written, find, record, validate_key};
use super::requests::{GetRequest, PutRequest, meets};
use crate::sync::mutex::lock;

/// Objects by key, uploads in progress or finished, and the parts uploaded
/// to uploads in progress.
pub(super) const SCHEMA: &str = "
CREATE TABLE IF NOT EXISTS objects (
    key TEXT PRIMARY KEY NOT NULL,
    version TEXT NOT NULL,
    size INTEGER NOT NULL,
    etag TEXT NOT NULL,
    uploaded INTEGER NOT NULL,
    checksums TEXT NOT NULL,
    http_metadata TEXT NOT NULL,
    custom_metadata TEXT NOT NULL,
    storage_class TEXT NOT NULL
);
CREATE TABLE IF NOT EXISTS uploads (
    id TEXT PRIMARY KEY NOT NULL,
    key TEXT NOT NULL,
    http_metadata TEXT NOT NULL,
    custom_metadata TEXT NOT NULL,
    storage_class TEXT NOT NULL,
    state INTEGER NOT NULL
);
CREATE TABLE IF NOT EXISTS parts (
    upload TEXT NOT NULL REFERENCES uploads (id),
    number INTEGER NOT NULL,
    file TEXT NOT NULL,
    size INTEGER NOT NULL,
    etag TEXT NOT NULL,
    md5 TEXT NOT NULL,
    PRIMARY KEY (upload, number)
);
";

/// The largest object: 5 GiB less 5 MiB.
pub(super) const MAX_OBJECT_SIZE: u64 = 5_363_466_240;

/// An R2 bucket on its one connection.
#[derive(Debug)]
pub(crate) struct R2Bucket {
    pub(super) connection: Mutex<Connection>,
    /// Object bodies, each named by its version.
    pub(super) objects: PathBuf,
    /// Bodies of uploaded parts.
    pub(super) parts: PathBuf,
}

/// An object a read finds.
#[derive(Debug)]
pub(crate) enum Read {
    /// The object, whose metadata fails the read's conditions.
    Unmet(R2Object),
    /// The object, and its body in the range read.
    Body(R2Object, BodyReader),
}

impl Open for R2Bucket {
    const SUFFIX: &'static str = "";
    const FILES: &'static [&'static str] = &[""];

    fn open(location: &Location) -> Result<Self, String> {
        Self::open_in(&location.path, &location.scratch).map_err(text)
    }
}

impl R2Bucket {
    /// The bucket in `directory`, keeping part bodies in `parts`, after
    /// removing the bodies no row names.
    pub(super) fn open_in(directory: &Path, parts: &Path) -> Result<Self, Failure> {
        let objects = directory.join("objects");
        fs::create_dir_all(&objects)?;
        fs::create_dir_all(parts)?;
        let connection = sqlite::open(&directory.join("metadata.sqlite"))?;
        connection.execute_batch(SCHEMA)?;
        let versions = names(&connection, "SELECT version FROM objects")?;
        remove_entries(&objects, |name| versions.contains(name))?;
        let files = names(&connection, "SELECT file FROM parts")?;
        remove_entries(parts, |name| files.contains(name))?;
        Ok(Self {
            connection: Mutex::new(connection),
            objects,
            parts: parts.to_path_buf(),
        })
    }

    /// The metadata of the object `key`.
    pub(crate) fn head(&self, key: &str) -> Result<Option<R2Object>, Failure> {
        validate_key(key)?;
        let object = find(&lock(&self.connection), key)?;
        Ok(object.map(R2Object::whole))
    }

    /// The object `key`, with its body in the requested range unless its
    /// metadata fails the request's conditions.
    pub(crate) fn get(&self, key: &str, request: &GetRequest) -> Result<Option<Read>, Failure> {
        validate_key(key)?;
        let connection = lock(&self.connection);
        let Some(object) = find(&connection, key)? else {
            return Ok(None);
        };
        if !meets(request.only_if.as_ref(), Some(&object)) {
            return Ok(Some(Read::Unmet(object.whole())));
        }
        let range = request.range(object.size)?;
        let body = BodyReader::open(&self.objects.join(&object.version), range)?;
        Ok(Some(Read::Body(object.with_range(range), body)))
    }

    /// A writer of a `length`-byte object body, which a put then records.
    pub(crate) fn object_writer(
        &self,
        length: u64,
        checksum: Option<Checksum>,
    ) -> Result<BodyWriter, Failure> {
        if length > MAX_OBJECT_SIZE {
            return Err(Failure::EntityTooLarge);
        }
        BodyWriter::create(&self.objects, length, checksum)
    }

    /// Record `body` as the object `key`, uploaded at `now` milliseconds
    /// since the epoch, unless the object it would replace fails the
    /// request's conditions.
    pub(crate) fn put(
        &self,
        key: &str,
        body: Body,
        request: &PutRequest,
        now: i64,
    ) -> Result<Option<R2Object>, Failure> {
        validate_key(key)?;
        request.metadata.validate()?;
        let body_written = Written::of(&body)?;
        let object = R2Object::written(key, body_written, request.metadata.clone(), now);
        let mut connection = lock(&self.connection);
        let transaction = connection.transaction()?;
        let replaced = find(&transaction, key)?;
        if !meets(request.only_if.as_ref(), replaced.as_ref()) {
            return Ok(None);
        }
        record(&transaction, &object)?;
        transaction.commit()?;
        body.keep();
        drop(connection);
        remove_files(
            &self.objects,
            replaced.map(|replaced| replaced.version).as_slice(),
        );
        Ok(Some(object))
    }

    /// Delete the objects `keys`.
    pub(crate) fn delete(&self, keys: &[String]) -> Result<(), Failure> {
        for key in keys {
            validate_key(key)?;
        }
        let mut connection = lock(&self.connection);
        let transaction = connection.transaction()?;
        let mut versions = Vec::new();
        {
            let mut delete =
                transaction.prepare("DELETE FROM objects WHERE key = ?1 RETURNING version")?;
            for key in keys {
                versions.extend(
                    delete
                        .query_row([key], |row| row.get::<_, String>(0))
                        .optional()?,
                );
            }
        }
        transaction.commit()?;
        drop(connection);
        remove_files(&self.objects, &versions);
        Ok(())
    }
}

/// Remove the files `names` in `directory`, which no row names. A file left
/// behind is removed when the bucket next opens.
pub(super) fn remove_files(directory: &Path, names: &[String]) {
    for name in names {
        let _ = fs::remove_file(directory.join(name));
    }
}

/// The names in the first column of `query`'s rows.
pub(super) fn names(connection: &Connection, query: &str) -> rusqlite::Result<HashSet<String>> {
    connection
        .prepare(query)?
        .query_map([], |row| row.get(0))?
        .collect()
}
