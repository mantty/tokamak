#![allow(clippy::missing_errors_doc)]
#![allow(clippy::elidable_lifetime_names)]
#![allow(clippy::needless_pass_by_value)]
#![allow(clippy::wildcard_imports)]

//! Native `node:fs` bindings for the tokamak `QuickJS` runtime.

use std::sync::{Arc, Mutex};

use crate::fs::vfs::{
    Code, CopyOptions, DirectoryEntry, Error as VfsError, ErrorKind, MAX_PATH_LENGTH,
    MAX_PATH_SEGMENTS, NodeType, OpenOptions, Result as VfsResult, Stat, VirtualFileSystem,
    escape_at, escaped_in_names, normalized_path, push_escape,
};
use crate::sync::mutex::lock;
use rquickjs::function::{IntoJsFunc, Opt, Rest, This};
use rquickjs::module::{Declarations, Exports, ModuleDef};
use rquickjs::{
    Array, ArrayBuffer, BigInt, Coerced, Constructor, Ctx, Exception, FromJs, Function, IntoJs,
    Object, Promise, Result, TypedArray, Value, qjs,
};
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
mod operation;
mod options;
mod paths;
mod promises;
mod reads;
mod registration;
#[cfg(test)]
mod tests;
mod values;
mod writes;

use callback_arguments::*;
use callbacks::*;
use content::*;
use descriptors::*;
use directories::*;
use errors::*;
use file_handle::*;
use glob::*;
use handle::*;
use javascript_objects::*;
use links::*;
use metadata::*;
use operation::*;
use options::*;
use paths::*;
use promises::*;
use reads::*;
use registration::*;
use values::*;
use writes::*;

pub use handle::working_directory;
