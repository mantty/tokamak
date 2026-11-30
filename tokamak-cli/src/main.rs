#![forbid(unsafe_code)]
#![deny(missing_docs)]

//! `tokamak` command line entry point.

mod build;
mod command_line;
mod dev;
mod host;
mod platform_packs;
mod plugins;
mod project;
mod settings;

use std::env;
use std::process::ExitCode;

use anyhow::Result;
use build::pipeline;
use command_line::arguments::{self, PluginCommand, Request};
use platform_packs::certs;
use plugins::{plugin_api, scaffold};
use tokamak_cli::Target;

fn main() -> ExitCode {
    tokamak_cli::exit_code(run())
}

fn run() -> Result<()> {
    match arguments::parse(env::args_os().collect())? {
        Request::Plugin(command) => plugin(command),
        Request::Build(request) => {
            for summary in pipeline::run(&request)? {
                println!("{summary}");
            }
            Ok(())
        }
        Request::Dev(request) => dev::session::run(&request),
        Request::Devices => {
            dev::devices::list();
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
