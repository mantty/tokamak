//! R2 buckets. Each object's body is a file named by the object's version,
//! and its metadata a row in the bucket's SQLite database.
//!
//! A write syncs its new body before committing the row that names it, and
//! removes the body it replaces after, so a crash leaves only files that no
//! row names. Opening a bucket removes them.

mod body;
mod bucket;
mod checksum;
mod failure;
mod list;
mod metadata;
mod multipart;
mod object;
mod range;
mod requests;

pub(crate) use body::{BodyReader, BodyWriter};
pub(crate) use bucket::{R2Bucket, Read};
pub(crate) use checksum::Checksum;
pub(crate) use failure::Failure;
pub(crate) use list::{ListRequest, Listing};
pub(crate) use metadata::ObjectMetadata;
pub(crate) use multipart::UploadedPart;
pub(crate) use object::R2Object;
pub(crate) use requests::{GetRequest, PutRequest};

#[cfg(test)]
mod tests;
