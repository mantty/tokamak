//! Loading the runtime's modules, whichever modules they are.

use rquickjs::{Ctx, Module, Object};

/// The bytecode of the module `name` in `table`.
pub(crate) fn find_bytecode(table: &[(&str, &'static [u8])], name: &str) -> Option<&'static [u8]> {
    table
        .iter()
        .find_map(|(path, bytecode)| (*path == name).then_some(*bytecode))
}

/// The namespace of the runtime module `target`, evaluated now.
pub(crate) fn module_namespace<'js>(ctx: Ctx<'js>, target: &str) -> rquickjs::Result<Object<'js>> {
    // Evaluating a module that re-exports the namespace reaches it synchronously.
    let source = format!("export * as namespace from {target:?};");
    let module = Module::declare(ctx, format!("{target}#namespace"), source)?;
    let (module, evaluation) = module.eval()?;
    evaluation.result::<()>().transpose()?;
    module.get("namespace")
}
