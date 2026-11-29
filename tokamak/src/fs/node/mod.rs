#![allow(clippy::missing_errors_doc)]
#![allow(clippy::elidable_lifetime_names)]
#![allow(clippy::needless_pass_by_value)]

//! Native `node:fs` bindings for the tokamak `QuickJS` runtime.

use std::sync::{Arc, Mutex};

use crate::fs::vfs::{
    Code, CopyOptions, DirectoryEntry, Error as VfsError, ErrorKind, MAX_PATH_LENGTH,
    MAX_PATH_SEGMENTS, NodeType, OpenOptions, Result as VfsResult, Stat, VirtualFileSystem,
    escape_at, escaped_in_names, normalized_path, push_escape,
};
use crate::sync::lock;
use rquickjs::function::{IntoJsFunc, Opt, Rest, This};
use rquickjs::module::{Declarations, Exports, ModuleDef};
use rquickjs::{
    Array, ArrayBuffer, BigInt, Constructor, Ctx, Exception, Function, Object, Promise, TypedArray,
    Value, qjs,
};
use rquickjs::{Coerced, FromJs, IntoJs};
use url::Url;

mod callback_arguments;
mod callbacks;
mod content;
pub(crate) mod context;
mod descriptors;
mod directories;
mod errors;
pub(crate) mod exports;
mod file_handle;
mod glob;
pub(crate) mod handle;
mod javascript_objects;
mod links;
mod metadata;
mod options;
mod paths;
mod promises;
mod reads;
mod registration;
#[cfg(test)]
mod tests;
mod values;
mod writes;

#[allow(clippy::wildcard_imports)]
use callback_arguments::*;
#[allow(clippy::wildcard_imports)]
use callbacks::*;
#[allow(clippy::wildcard_imports)]
use content::*;
#[allow(clippy::wildcard_imports)]
use descriptors::*;
#[allow(clippy::wildcard_imports)]
use directories::*;
#[allow(clippy::wildcard_imports)]
use errors::*;
#[allow(clippy::wildcard_imports)]
use file_handle::*;
#[allow(clippy::wildcard_imports)]
use glob::*;
#[allow(clippy::wildcard_imports)]
use handle::*;
#[allow(clippy::wildcard_imports)]
use javascript_objects::*;
#[allow(clippy::wildcard_imports)]
use links::*;
#[allow(clippy::wildcard_imports)]
use metadata::*;
#[allow(clippy::wildcard_imports)]
use options::*;
#[allow(clippy::wildcard_imports)]
use paths::*;
#[allow(clippy::wildcard_imports)]
use promises::*;
#[allow(clippy::wildcard_imports)]
use reads::*;
#[allow(clippy::wildcard_imports)]
use registration::*;
#[allow(clippy::wildcard_imports)]
use values::*;
#[allow(clippy::wildcard_imports)]
use writes::*;

pub use handle::working_directory;

/// Adds the host types that `fs/node`'s TypeScript modules use to `types`.
#[cfg(test)]
pub(crate) fn declare_types(types: &mut crate::typescript::Types) {
    use crate::typescript::JsType;
    <rquickjs::Class<'_, FileHandleState>>::typescript(types);
    DirEntryRecord::typescript(types);
    StatRecord::typescript(types);
}
