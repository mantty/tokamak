#![forbid(unsafe_code)]
#![deny(missing_docs)]

//! `tokamak` command line entry point.

mod certs;
mod command_line;
#[cfg(test)]
mod contracts;
mod dev;
mod development_build;
mod devices;
mod lock;
mod packs;
mod paths;
mod pipeline;
mod platform_input;
mod plugin_api;
mod plugin_settings;
mod plugins;
mod project;
mod requests;
mod scaffold;
mod settings;
mod splash;
mod storage;
mod tokamak_config;
mod vite;
mod worker;
mod worker_graph;
mod wrangler_config;

use std::env;
use std::process::ExitCode;

use anyhow::Result;
use command_line::{PluginCommand, Request};
use tokamak_cli::Target;

fn main() -> ExitCode {
    tokamak_cli::exit_code(run())
}

fn run() -> Result<()> {
    match command_line::parse(env::args_os().collect())? {
        Request::Plugin(command) => plugin(command),
        Request::Build(request) => {
            for summary in pipeline::run(&request)? {
                println!("{summary}");
            }
            Ok(())
        }
        Request::Dev(request) => dev::run(&request),
        Request::Devices => {
            devices::list();
            Ok(())
        }
        Request::Certs => certs::list(),
        Request::Targets => {
            for target in Target::ALL {
                println!("{target}");
            }
            Ok(())
        }
        Request::Version => {
            println!("tok {}", env!("CARGO_PKG_VERSION"));
            Ok(())
        }
    }
}

/// Runs a `tok plugin` command on the plugin package in the current directory,
/// or creates one.
fn plugin(command: PluginCommand) -> Result<()> {
    match command {
        PluginCommand::New {
            directory,
            platforms,
        } => scaffold::create(&directory, &platforms),
        PluginCommand::Generate { family } => plugin_api::generate(&env::current_dir()?, family),
        PluginCommand::Check => plugin_api::check(&env::current_dir()?),
    }
}
