//! Native `node:fs` bindings for the tokamak `QuickJS` runtime.

#[allow(clippy::wildcard_imports)]
use super::*;

/// The native `node:fs` module name.
pub const MODULE_NAME: &str = "node:fs";
/// The native `node:fs/promises` module name.
pub const PROMISES_MODULE_NAME: &str = "node:fs/promises";

/// The native `node:fs` module definition.
pub struct NodeFsModule;

impl ModuleDef for NodeFsModule {
    fn declare(declare: &Declarations) -> rquickjs::Result<()> {
        declare_exports(declare, false)
    }

    fn evaluate<'js>(ctx: &Ctx<'js>, exports: &Exports<'js>) -> rquickjs::Result<()> {
        export_module(ctx, exports, false)
    }
}

/// The native `node:fs/promises` module definition.
pub struct NodeFsPromisesModule;

impl ModuleDef for NodeFsPromisesModule {
    fn declare(declare: &Declarations) -> rquickjs::Result<()> {
        declare_exports(declare, true)
    }

    fn evaluate<'js>(ctx: &Ctx<'js>, exports: &Exports<'js>) -> rquickjs::Result<()> {
        export_module(ctx, exports, true)
    }
}

pub(super) fn declare_exports(declare: &Declarations, promises_only: bool) -> rquickjs::Result<()> {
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
    for &name in own.iter().chain(&function_names(promises_only)) {
        declare.declare(name)?;
    }
    Ok(())
}

/// The names of the functions a module exports from the tables.
fn function_names(promises_only: bool) -> Vec<&'static str> {
    if promises_only {
        return PROMISES.iter().map(|&(name, _)| name).collect();
    }
    let functions = FUNCTIONS.iter().map(|&(name, _)| name);
    functions
        .chain(CALLBACKS.iter().map(|&(name, _)| name))
        .collect()
}

pub(super) fn export_module<'js>(
    ctx: &Ctx<'js>,
    exports: &Exports<'js>,
    promises_only: bool,
) -> rquickjs::Result<()> {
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

pub(super) fn export_constants(
    module: &ModuleExports<'_, '_>,
    promises_only: bool,
) -> rquickjs::Result<()> {
    let constants = constants(module.ctx.clone())?;
    if !promises_only {
        for (name, value) in [("F_OK", 0), ("R_OK", 4), ("W_OK", 2), ("X_OK", 1)] {
            module.value(name, Value::new_int(module.ctx.clone(), value))?;
        }
    }
    module.value("constants", constants.into_value())
}

fn export_functions(module: &ModuleExports<'_, '_>) -> rquickjs::Result<()> {
    for &(name, export) in FUNCTIONS {
        export(module, name)?;
    }
    Ok(())
}

fn export_callbacks<'js>(module: &ModuleExports<'_, 'js>) -> rquickjs::Result<()> {
    for &(name, operation) in CALLBACKS {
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

pub(super) fn export_streams(module: &ModuleExports<'_, '_>) -> rquickjs::Result<()> {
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

pub(super) fn unsupported_watch(ctx: Ctx<'_>) -> rquickjs::Result<()> {
    Err(Exception::throw_internal(
        &ctx,
        "filesystem watching is not available in the Tokamak runtime",
    ))
}

fn export_promises(module: &ModuleExports<'_, '_>) -> rquickjs::Result<()> {
    for &(name, function) in PROMISES {
        module.value(name, function(module.ctx)?.into_value())?;
    }
    module.function("watch", unsupported_watch)
}

pub(super) fn constants(ctx: Ctx<'_>) -> rquickjs::Result<Object<'_>> {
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

// The functions `node:fs` exports as they are.

/// Casting to a shared signature compiles one host wrapper per signature.
pub(super) const FUNCTIONS: &[(&str, Export)] = &[
    ("readFileSync", |module, name| {
        module.function(name, read_file_sync as ValueOperation)
    }),
    ("writeFileSync", |module, name| {
        module.function(name, write_file_sync as PairOptionsOperation)
    }),
    ("appendFileSync", |module, name| {
        module.function(name, append_file_sync as PairOptionsOperation)
    }),
    ("accessSync", |module, name| {
        module.function(name, access_sync)
    }),
    ("chmodSync", |module, name| {
        module.function(name, chmod_sync as PairOperation)
    }),
    ("chownSync", |module, name| {
        module.function(name, chown_sync as OwnerOperation)
    }),
    ("mkdirSync", |module, name| {
        module.function(name, mkdir_sync as ValueOperation)
    }),
    ("readdirSync", |module, name| {
        module.function(name, readdir_sync as ValueOperation)
    }),
    ("statSync", |module, name| {
        module.function(name, stat_sync as ValueOperation)
    }),
    ("lstatSync", |module, name| {
        module.function(name, lstat_sync as ValueOperation)
    }),
    ("existsSync", |module, name| {
        module.function(name, exists_sync)
    }),
    ("unlinkSync", |module, name| {
        module.function(name, unlink_sync)
    }),
    ("rmSync", |module, name| {
        module.function(name, rm_sync as OptionsOperation)
    }),
    ("rmdirSync", |module, name| {
        module.function(name, rmdir_sync as OptionsOperation)
    }),
    ("renameSync", |module, name| {
        module.function(name, rename_sync as PairOperation)
    }),
    ("copyFileSync", |module, name| {
        module.function(name, copy_file_sync)
    }),
    ("cpSync", |module, name| {
        module.function(name, cp_sync as PairOptionsOperation)
    }),
    ("fchmodSync", |module, name| {
        module.function(name, fchmod_sync)
    }),
    ("fchownSync", |module, name| {
        module.function(name, fchown_sync)
    }),
    ("fdatasyncSync", |module, name| {
        module.function(name, fsync_sync)
    }),
    ("fsyncSync", |module, name| {
        module.function(name, fsync_sync)
    }),
    ("futimesSync", |module, name| {
        module.function(name, futimes_sync)
    }),
    ("globSync", |module, name| {
        module.function(name, glob_sync as ValueOperation)
    }),
    ("lchmodSync", |module, name| {
        module.function(name, lchmod_sync as PairOperation)
    }),
    ("lchownSync", |module, name| {
        module.function(name, lchown_sync as OwnerOperation)
    }),
    ("lutimesSync", |module, name| {
        module.function(name, lutimes_sync as TimesOperation)
    }),
    ("linkSync", |module, name| {
        module.function(name, link_sync as PairOperation)
    }),
    ("mkdtempSync", |module, name| {
        module.function(name, mkdtemp_sync as ValueOperation)
    }),
    ("opendirSync", |module, name| {
        module.function(name, opendir_sync as ValueOperation)
    }),
    ("symlinkSync", |module, name| {
        module.function(name, symlink_sync as PairOperation)
    }),
    ("readlinkSync", |module, name| {
        module.function(name, read_link_sync as ValueOperation)
    }),
    ("realpathSync", |module, name| {
        module.function(name, realpath_sync as ValueOperation)
    }),
    ("openSync", |module, name| module.function(name, open_sync)),
    ("closeSync", |module, name| {
        module.function(name, close_sync)
    }),
    ("fstatSync", |module, name| {
        module.function(name, fstat_sync)
    }),
    ("readSync", |module, name| module.function(name, read_sync)),
    ("readvSync", |module, name| {
        module.function(name, readv_sync)
    }),
    ("writeSync", |module, name| {
        module.function(name, write_sync)
    }),
    ("writevSync", |module, name| {
        module.function(name, writev_sync)
    }),
    ("truncateSync", |module, name| {
        module.function(name, truncate_sync)
    }),
    ("ftruncateSync", |module, name| {
        module.function(name, ftruncate_sync)
    }),
    ("statfsSync", |module, name| {
        module.function(name, statfs_sync as ValueOperation)
    }),
    ("utimesSync", |module, name| {
        module.function(name, utimes_sync as TimesOperation)
    }),
    ("openAsBlob", |module, name| {
        module.function(name, open_as_blob as ValueOperation)
    }),
];
