#![allow(clippy::needless_pass_by_value)]

//! The host functions of Web Crypto and `node:crypto`, and the primitives behind
//! them.

mod aes;
mod agreement;
mod bignum;
mod cipher;
mod common;
mod curves;
mod diffie_hellman;
mod digest;
mod hash;
pub(crate) mod host_functions;
mod host_keys;
mod keys;
mod private_key;
mod public_key;
mod rsa;
mod rsa_encryption;
mod secrets;
mod signatures;
mod subtle_aes;
