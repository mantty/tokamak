//! What every codec shares: its options, its progress and its failures.

use std::collections::BTreeMap;

use serde::Deserialize;
use tokamak_macros::JsType;

#[derive(Debug)]
pub(crate) struct CodecError {
    pub code: String,
    pub message: String,
}

impl CodecError {
    pub fn new(code: &str, message: &str) -> Self {
        Self {
            code: code.to_owned(),
            message: message.to_owned(),
        }
    }

    pub(super) fn throw(self, ctx: &rquickjs::Ctx<'_>) -> rquickjs::Error {
        crate::js_interop::errors::new_error(ctx, &self.message)
            .and_then(|error| error.set("code", self.code).map(|()| error.throw()))
            .unwrap_or_else(|error| error)
    }
}

pub(crate) struct Step {
    pub consumed: usize,
    pub written: usize,
    pub ended: bool,
}

/// The settings of a node:zlib codec.
#[derive(Deserialize, JsType)]
#[serde(rename_all = "camelCase")]
pub(crate) struct CodecOptions {
    pub window_bits: i32,
    pub level: i32,
    pub mem_level: i32,
    pub strategy: i32,
    pub params: BTreeMap<u32, i32>,
    pub pledged_src_size: Option<u64>,
}
