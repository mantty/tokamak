//! Resolving and loading a Worker's modules: its own, and the runtime's builtin modules.

use std::io;
use std::marker::PhantomData;
use std::sync::Arc;

use rquickjs::loader::{ImportAttributes, Loader, Resolver};
use rquickjs::module::{Declarations, Exports, ModuleDef};
use rquickjs::{ArrayBuffer, Ctx, IntoJs, Module, Value};

use super::apis::Apis;
use crate::package::files;
use crate::package::format::ModuleType;
use crate::worker::storage_part::StorageRuntime;
use crate::worker::worker_bundle::WorkerBundle;

pub(crate) struct WorkerResolver;

impl Resolver for WorkerResolver {
    fn resolve<'js>(
        &mut self,
        _ctx: &Ctx<'js>,
        base: &str,
        name: &str,
        _attributes: Option<ImportAttributes<'js>>,
    ) -> rquickjs::Result<String> {
        if let Some(builtin) = crate::host_module::runtime_modules::public_module(name) {
            return Ok(builtin.to_owned());
        }
        // Runtime implementation modules are not part of the application API.
        if name.starts_with("tokamak:") {
            return if base.starts_with("tokamak:") || (base.is_empty() && name == BOOTSTRAP) {
                Ok(name.to_owned())
            } else {
                Err(rquickjs::Error::new_resolving(base, name))
            };
        }
        let resolved = if name.starts_with('.')
            && let Some(base) = base.strip_prefix("tokamak:")
        {
            format!(
                "tokamak:{}",
                crate::package::compiler::resolve_module_name(base, name)
            )
        } else {
            crate::package::compiler::resolve_module_name(base, name)
        };
        if !is_module_name(&resolved)
            || (resolved.starts_with("tokamak:") && !base.starts_with("tokamak:"))
        {
            return Err(rquickjs::Error::new_resolving(base, name));
        }
        Ok(resolved)
    }
}

/// Loads the modules of a Worker whose contexts get the APIs `A`.
pub(crate) struct WorkerLoader<A> {
    bundle: WorkerBundle,
    /// The stores the storage modules reach, when the app has storage
    /// bindings.
    storage: Option<Arc<dyn StorageRuntime>>,
    apis: PhantomData<fn() -> A>,
}

impl<A> WorkerLoader<A> {
    pub(crate) fn new(bundle: WorkerBundle, storage: Option<Arc<dyn StorageRuntime>>) -> Self {
        Self {
            bundle,
            storage,
            apis: PhantomData,
        }
    }
}

impl<A: Apis> Loader for WorkerLoader<A> {
    fn load<'js>(
        &mut self,
        ctx: &Ctx<'js>,
        name: &str,
        _attributes: Option<ImportAttributes<'js>>,
    ) -> rquickjs::Result<Module<'js>> {
        let storage = self.storage.as_ref();
        A::module(ctx, name)
            .or_else(|| storage.and_then(|storage| storage.module(ctx, name)))
            .unwrap_or_else(|| self.load_module(ctx, name))
    }
}

impl<A: Apis> WorkerLoader<A> {
    fn load_module<'js>(&self, ctx: &Ctx<'js>, name: &str) -> rquickjs::Result<Module<'js>> {
        if let Some(bytecode) = bytecode(name) {
            // Builtin bytecode is compiled with the runtime during its build.
            return unsafe { Module::load(ctx.clone(), bytecode) };
        }
        let Some(module_type) = self.bundle.module_types.get(name) else {
            return Err(rquickjs::Error::new_loading(name));
        };
        match module_type {
            ModuleType::EsModule => self.load_bytecode(ctx, name),
            ModuleType::Text => Module::declare_def::<FileModule<A, Text>, _>(ctx.clone(), name),
            ModuleType::Data => Module::declare_def::<FileModule<A, Data>, _>(ctx.clone(), name),
        }
    }

    fn load_bytecode<'js>(&self, ctx: &Ctx<'js>, name: &str) -> rquickjs::Result<Module<'js>> {
        let bytes = read_worker_module(&self.bundle, name)
            .map_err(|error| rquickjs::Error::new_loading_message(name, error.to_string()))?;
        // Packaged bytecode is produced by tokamak itself and is trusted here.
        unsafe { Module::load(ctx.clone(), &bytes) }
    }
}

/// How a module's file becomes its default export.
trait Content {
    fn value<'js>(ctx: &Ctx<'js>, bytes: Vec<u8>) -> rquickjs::Result<Value<'js>>;
}

/// A Text module's file, decoded as UTF-8.
struct Text;

impl Content for Text {
    fn value<'js>(ctx: &Ctx<'js>, bytes: Vec<u8>) -> rquickjs::Result<Value<'js>> {
        let (text, _) = encoding_rs::UTF_8.decode_with_bom_removal(&bytes);
        text.as_ref().into_js(ctx)
    }
}

/// A Data module's file, as an `ArrayBuffer`.
struct Data;

impl Content for Data {
    fn value<'js>(ctx: &Ctx<'js>, bytes: Vec<u8>) -> rquickjs::Result<Value<'js>> {
        ArrayBuffer::new(ctx.clone(), bytes)?.into_js(ctx)
    }
}

/// A module whose default export is its `/bundle` file as `C`, read through
/// the APIs `A`.
struct FileModule<A, C>(PhantomData<(A, C)>);

impl<A: Apis, C: Content> ModuleDef for FileModule<A, C> {
    fn declare(declarations: &Declarations<'_>) -> rquickjs::Result<()> {
        declarations.declare("default")?;
        Ok(())
    }

    fn evaluate<'js>(ctx: &Ctx<'js>, exports: &Exports<'js>) -> rquickjs::Result<()> {
        let bytes = A::bundle_file(ctx, &exports.module().name::<String>()?)?;
        exports.export("default", C::value(ctx, bytes)?)?;
        Ok(())
    }
}

fn is_module_name(name: &str) -> bool {
    !name.is_empty()
        && !name.starts_with('/')
        && !name.contains('\\')
        && name
            .split('/')
            .all(|part| !part.is_empty() && part != "." && part != "..")
}

pub(super) fn read_worker_module(bundle: &WorkerBundle, name: &str) -> io::Result<Vec<u8>> {
    if !is_module_name(name) {
        return Err(io::Error::new(
            io::ErrorKind::InvalidInput,
            "invalid Worker module name",
        ));
    }
    files::read_worker_module(&bundle.app, name).map_err(io::Error::other)
}

/// The module whose `bootstrap` export holds the dispatcher's routes into the
/// runtime.
pub(crate) const BOOTSTRAP: &str = "tokamak:builtins/runtime.ts";

include!(concat!(env!("OUT_DIR"), "/builtins.rs"));

/// The bytecode of the builtin module `name`.
pub(crate) fn bytecode(name: &str) -> Option<&'static [u8]> {
    crate::js_interop::modules::find_bytecode(BUILTINS, name)
}
