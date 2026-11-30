//! `tok build` and the development app of `tok dev`: build the project, package
//! it, stage its plugins, resolve its settings and run the platform pack.

pub(crate) mod development_build;
pub(crate) mod pipeline;
mod platform_input;
mod project;
mod storage;
pub(crate) mod vite;
mod worker;
mod worker_graph;
