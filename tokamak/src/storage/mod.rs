//! KV, D1 and R2 bindings: their host functions, and the stores behind them on
//! the device.

mod catalog;
mod d1;
pub(crate) mod entry;
mod host;
mod keys;
mod kv;
mod r2;
mod sqlite;
mod store;
