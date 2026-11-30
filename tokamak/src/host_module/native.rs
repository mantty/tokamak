//! The `tokamak:host` module, which exports every host function to the
//! runtime's JavaScript.

use rquickjs::module::{Declarations, Exports, ModuleDef};
use rquickjs::{Ctx, Module};

use super::runtime_modules;
use crate::fs::node::handle as process;

use crate::globals::web;
use crate::network::{connections, html_rewriter, url};
use crate::{compression, crypto, intl};

struct HostModule;

/// The host module declared in `ctx`, when `name` is its name.
pub(crate) fn module<'js>(ctx: &Ctx<'js>, name: &str) -> Option<rquickjs::Result<Module<'js>>> {
    (name == "tokamak:host").then(|| Module::declare_def::<HostModule, _>(ctx.clone(), name))
}

/// The TypeScript signatures of this module's exports.
#[cfg(test)]
pub(crate) fn declarations(
    types: &mut crate::typescript_types::Types,
) -> Vec<(&'static str, crate::typescript_types::Signature)> {
    let mut declarations = web::host_declarations(types);
    declarations.extend(compression::host_functions::host_declarations(types));
    declarations.extend(html_rewriter::host_declarations(types));
    declarations.extend(connections::host_declarations(types));
    declarations.extend(runtime_modules::host_declarations(types));
    declarations.extend(process::host_declarations(types));
    declarations.extend(crypto::host_functions::host_declarations(types));
    declarations.extend(intl::host_functions::host_declarations(types));
    declarations.extend(url::host_declarations(types));
    declarations
}

impl ModuleDef for HostModule {
    fn declare(exports: &Declarations) -> rquickjs::Result<()> {
        let tables = [
            web::HOST_EXPORTS,
            compression::host_functions::HOST_EXPORTS,
            html_rewriter::HOST_EXPORTS,
            connections::HOST_EXPORTS,
            runtime_modules::HOST_EXPORTS,
            process::HOST_EXPORTS,
            crypto::host_functions::HOST_EXPORTS,
            intl::host_functions::HOST_EXPORTS,
            url::HOST_EXPORTS,
        ];
        for name in tables.into_iter().flatten() {
            exports.declare(*name)?;
        }
        Ok(())
    }

    fn evaluate<'js>(ctx: &Ctx<'js>, exports: &Exports<'js>) -> rquickjs::Result<()> {
        web::install(ctx);
        web::export_host_functions(ctx, exports)?;
        compression::host_functions::export_host_functions(ctx, exports)?;
        html_rewriter::export_host_functions(ctx, exports)?;
        connections::export_host_functions(ctx, exports)?;
        runtime_modules::export_host_functions(ctx, exports)?;
        process::export_host_functions(ctx, exports)?;
        crypto::host_functions::export_host_functions(ctx, exports)?;
        intl::host_functions::export_host_functions(ctx, exports)?;
        url::export_host_functions(ctx, exports)?;
        connections::install(ctx)
    }
}
