//! The modules `node:fs` and `node:fs/promises` export, and the names they
//! export.

use super::*;

/// The native `node:fs` module name.
pub const MODULE_NAME: &str = "node:fs";
/// The native `node:fs/promises` module name.
pub const PROMISES_MODULE_NAME: &str = "node:fs/promises";

/// The native `node:fs` module definition.
pub struct NodeFsModule;

impl ModuleDef for NodeFsModule {
    fn declare(declare: &Declarations) -> Result<()> {
        declare_exports(declare, false)
    }

    fn evaluate<'js>(ctx: &Ctx<'js>, exports: &Exports<'js>) -> Result<()> {
        export_module(ctx, exports, false)
    }
}

/// The native `node:fs/promises` module definition.
pub struct NodeFsPromisesModule;

impl ModuleDef for NodeFsPromisesModule {
    fn declare(declare: &Declarations) -> Result<()> {
        declare_exports(declare, true)
    }

    fn evaluate<'js>(ctx: &Ctx<'js>, exports: &Exports<'js>) -> Result<()> {
        export_module(ctx, exports, true)
    }
}

pub(super) fn declare_exports(declare: &Declarations, promises_only: bool) -> Result<()> {
    let own: &[&str] = if promises_only {
        &["constants", "watch", "FileHandle", "default"]
    } else {
        &[
            "constants",
            "F_OK",
            "R_OK",
            "W_OK",
            "X_OK",
            "Dirent",
            "Dir",
            "Stats",
            "ReadStream",
            "WriteStream",
            "FileReadStream",
            "FileWriteStream",
            "createReadStream",
            "createWriteStream",
            "unwatchFile",
            "watch",
            "watchFile",
            "promises",
            "read",
            "default",
        ]
    };
    for &name in own {
        declare.declare(name)?;
    }
    for name in function_names(promises_only) {
        declare.declare(name)?;
    }
    Ok(())
}

/// The names of the functions a module exports from the tables.
fn function_names(promises_only: bool) -> Vec<String> {
    let names = |names: &mut dyn Iterator<Item = &str>| names.map(str::to_owned).collect();
    let shared = OPERATIONS.iter().map(|&(name, _)| name);
    if promises_only {
        return names(&mut shared.chain(PROMISES.iter().map(|&(name, _)| name)));
    }
    let own = FUNCTIONS.iter().map(|&(name, _)| name);
    let mut all: Vec<String> = names(&mut own.chain(CALLBACKS.iter().map(|&(name, _)| name)));
    all.extend(shared.flat_map(|name| [name.to_owned(), format!("{name}Sync")]));
    all
}

pub(super) fn export_module<'js>(
    ctx: &Ctx<'js>,
    exports: &Exports<'js>,
    promises_only: bool,
) -> Result<()> {
    let module = ModuleExports {
        ctx,
        exports,
        default: Object::new(ctx.clone())?,
    };
    export_constants(&module, promises_only)?;
    if promises_only {
        let file_handle: Value = fs_module(ctx, "file-handle.ts")?.get("FileHandle")?;
        module.value("FileHandle", file_handle)?;
        export_promises(&module)?;
    } else {
        for name in ["Dirent", "Dir", "Stats"] {
            module.value(name, fs_object(ctx, name)?.into_value())?;
        }

        export_functions(&module)?;
        let promises: Object = rquickjs::Module::import(ctx, PROMISES_MODULE_NAME)?
            .finish::<Object>()?
            .get("default")?;
        module.value("promises", promises.into_value())?;
        export_streams(&module)?;
        export_callbacks(&module)?;
    }
    exports.export("default", module.default).map(|_| ())
}

pub(super) fn export_constants(module: &ModuleExports<'_, '_>, promises_only: bool) -> Result<()> {
    let constants = constants(module.ctx.clone())?;
    if !promises_only {
        for (name, value) in [("F_OK", 0), ("R_OK", 4), ("W_OK", 2), ("X_OK", 1)] {
            module.value(name, Value::new_int(module.ctx.clone(), value))?;
        }
    }
    module.value("constants", constants.into_value())
}

fn export_functions(module: &ModuleExports<'_, '_>) -> Result<()> {
    for &(name, operation) in OPERATIONS {
        let function = operation.sync(module.ctx)?;
        module.value(&format!("{name}Sync"), function.into_value())?;
    }
    for &(name, export) in FUNCTIONS {
        export(module, name)?;
    }
    Ok(())
}

fn export_callbacks<'js>(module: &ModuleExports<'_, 'js>) -> Result<()> {
    let shared = OPERATIONS
        .iter()
        .map(|&(name, operation)| (name, CallbackOperation::Shared(operation)));
    for (name, operation) in shared.chain(CALLBACKS.iter().copied()) {
        let function = Function::new(
            module.ctx.clone(),
            move |ctx: Ctx<'js>, args: Rest<Value<'js>>| callback_call(ctx, operation, args),
        )?;
        if name == "realpath" {
            function.set("native", function.clone())?;
        }
        module.value(name, function.into_value())?;
    }
    module.function("read", read_callback)
}

pub(super) fn export_streams(module: &ModuleExports<'_, '_>) -> Result<()> {
    let streams = fs_module(module.ctx, "streams.ts")?;
    for (name, export) in [
        ("ReadStream", "ReadStream"),
        ("FileReadStream", "ReadStream"),
        ("WriteStream", "WriteStream"),
        ("FileWriteStream", "WriteStream"),
        ("createReadStream", "createReadStream"),
        ("createWriteStream", "createWriteStream"),
    ] {
        module.value(name, streams.get(export)?)?;
    }
    module.function("unwatchFile", unsupported_watch)?;
    module.function("watch", unsupported_watch)?;
    module.function("watchFile", unsupported_watch)
}

pub(super) fn unsupported_watch(ctx: Ctx<'_>) -> Result<()> {
    Err(Exception::throw_internal(
        &ctx,
        "filesystem watching is not available in the Tokamak runtime",
    ))
}

fn export_promises(module: &ModuleExports<'_, '_>) -> Result<()> {
    for &(name, operation) in OPERATIONS {
        module.value(name, operation.promise(module.ctx)?.into_value())?;
    }
    for &(name, function) in PROMISES {
        module.value(name, function(module.ctx)?.into_value())?;
    }
    module.function("watch", unsupported_watch)
}

pub(super) fn constants(ctx: Ctx<'_>) -> Result<Object<'_>> {
    let object = Object::new(ctx)?;
    for (name, value) in [
        ("UV_FS_SYMLINK_DIR", 1_i32),
        ("UV_FS_SYMLINK_JUNCTION", 2),
        ("O_RDONLY", 0),
        ("O_WRONLY", 1),
        ("O_RDWR", 2),
        ("UV_DIRENT_UNKNOWN", 0),
        ("UV_DIRENT_FILE", 1),
        ("UV_DIRENT_DIR", 2),
        ("UV_DIRENT_LINK", 3),
        ("UV_DIRENT_FIFO", 4),
        ("UV_DIRENT_SOCKET", 5),
        ("UV_DIRENT_CHAR", 6),
        ("UV_DIRENT_BLOCK", 7),
        ("EXTENSIONLESS_FORMAT_JAVASCRIPT", 0),
        ("EXTENSIONLESS_FORMAT_WASM", 1),
        ("S_IFMT", 61_440),
        ("S_IFREG", 32_768),
        ("S_IFDIR", 16_384),
        ("S_IFCHR", 8_192),
        ("S_IFBLK", 24_576),
        ("S_IFIFO", 4_096),
        ("S_IFLNK", 40_960),
        ("S_IFSOCK", 49_152),
        ("O_CREAT", 64),
        ("O_EXCL", 128),
        ("UV_FS_O_FILEMAP", 0),
        ("O_NOCTTY", 256),
        ("O_TRUNC", 512),
        ("O_APPEND", 1_024),
        ("O_DIRECTORY", 65_536),
        ("O_NOATIME", 262_144),
        ("O_NOFOLLOW", 131_072),
        ("O_SYNC", 1_052_672),
        ("O_DSYNC", 4_096),
        ("O_DIRECT", 16_384),
        ("O_NONBLOCK", 2_048),
        ("S_IRWXU", 448),
        ("S_IRUSR", 256),
        ("S_IWUSR", 128),
        ("S_IXUSR", 64),
        ("S_IRWXG", 56),
        ("S_IRGRP", 32),
        ("S_IWGRP", 16),
        ("S_IXGRP", 8),
        ("S_IRWXO", 7),
        ("S_IROTH", 4),
        ("S_IWOTH", 2),
        ("S_IXOTH", 1),
        ("F_OK", 0),
        ("R_OK", 4),
        ("W_OK", 2),
        ("X_OK", 1),
        ("UV_FS_COPYFILE_EXCL", 1),
        ("COPYFILE_EXCL", 1),
        ("UV_FS_COPYFILE_FICLONE", 2),
        ("COPYFILE_FICLONE", 2),
        ("UV_FS_COPYFILE_FICLONE_FORCE", 4),
        ("COPYFILE_FICLONE_FORCE", 4),
    ] {
        object.set(name, value)?;
    }
    Ok(object)
}

/// A table of functions `node:fs` exports as they are, by name.
macro_rules! functions {
    ($($name:literal => $function:expr,)*) => {
        &[$(($name, |module, name| module.function(name, $function)),)*]
    };
}

pub(super) const FUNCTIONS: &[(&str, Export)] = functions! {
    "appendFileSync" => append_file_sync as PairOptionsOperation,
    "accessSync" => access_sync,
    "chownSync" => chown_sync as OwnerOperation,
    "existsSync" => exists_sync,
    "copyFileSync" => copy_file_sync,
    "cpSync" => cp_sync as PairOptionsOperation,
    "fchmodSync" => fchmod_sync,
    "fchownSync" => fchown_sync,
    "fdatasyncSync" => fsync_sync,
    "fsyncSync" => fsync_sync,
    "futimesSync" => futimes_sync,
    "globSync" => glob_sync as ValueOperation,
    "openSync" => open_sync,
    "closeSync" => close_sync,
    "fstatSync" => fstat_sync,
    "readSync" => read_sync,
    "readvSync" => readv_sync,
    "writeSync" => write_sync,
    "writevSync" => writev_sync,
    "truncateSync" => truncate_sync,
    "ftruncateSync" => ftruncate_sync,
    "openAsBlob" => open_as_blob as ValueOperation,
};
