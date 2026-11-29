#![allow(clippy::wildcard_imports)]

//! Reading and changing what the filesystem records about a path.

use super::*;

pub(super) fn access_sync<'js>(
    ctx: Ctx<'js>,
    input: Value<'js>,
    mode: Opt<u32>,
) -> rquickjs::Result<()> {
    let path = path(&ctx, input)?;
    checked_path(&ctx, "access", Some(&path), |vfs| {
        vfs.access(&path, mode.0.unwrap_or(0))
    })
}

/// `chmod` and `lchmod`, which differ only in whether a symlink is followed.
pub(super) fn change_mode<'js>(
    ctx: Ctx<'js>,
    input: Value<'js>,
    mode: Value<'js>,
    follow: bool,
    name: &str,
) -> rquickjs::Result<()> {
    let path = path(&ctx, input)?;
    validate_mode(&ctx, mode)?;
    require_path(&ctx, &path, follow, name, Some(&path))
}

pub(super) fn chmod_sync<'js>(
    ctx: Ctx<'js>,
    input: Value<'js>,
    mode: Value<'js>,
) -> rquickjs::Result<()> {
    change_mode(ctx, input, mode, true, "chmod")
}

pub(super) fn chown_sync<'js>(
    ctx: Ctx<'js>,
    input: Value<'js>,
    _uid: u32,
    _gid: u32,
) -> rquickjs::Result<()> {
    let path = path(&ctx, input)?;
    require_path(&ctx, &path, true, "chown", Some(&path))
}

/// `chown` and `lchown` as the callback form runs them, naming a missing path
/// by the `pathname` of `input`, as workerd does.
pub(super) fn change_owner<'js>(
    ctx: Ctx<'js>,
    input: Value<'js>,
    follow: bool,
    name: &str,
) -> rquickjs::Result<()> {
    let reported = url_pathname(&input)?;
    require_path(&ctx, &path(&ctx, input)?, follow, name, reported.as_deref())
}

/// `chown` as the callback form runs it, naming a missing path by the
/// `pathname` of `input`, as workerd does.
pub(super) fn chown_callback<'js>(
    ctx: Ctx<'js>,
    input: Value<'js>,
    _uid: u32,
    _gid: u32,
) -> rquickjs::Result<()> {
    change_owner(ctx, input, true, "chown")
}

pub(super) fn lchmod_sync<'js>(
    ctx: Ctx<'js>,
    input: Value<'js>,
    mode: Value<'js>,
) -> rquickjs::Result<()> {
    change_mode(ctx, input, mode, false, "lchmod")
}

pub(super) fn lchown_sync<'js>(
    ctx: Ctx<'js>,
    input: Value<'js>,
    _uid: u32,
    _gid: u32,
) -> rquickjs::Result<()> {
    change_owner(ctx, input, false, "lchown")
}

pub(super) fn lutimes_sync<'js>(
    ctx: Ctx<'js>,
    input: Value<'js>,
    _atime: Value<'js>,
    _mtime: Value<'js>,
) -> rquickjs::Result<()> {
    require_times_path(&ctx, &path(&ctx, input)?, false)
}

pub(super) fn utimes_sync<'js>(
    ctx: Ctx<'js>,
    input: Value<'js>,
    _atime: Value<'js>,
    _mtime: Value<'js>,
) -> rquickjs::Result<()> {
    require_times_path(&ctx, &path(&ctx, input)?, true)
}

pub(super) fn stat_sync<'js>(
    ctx: Ctx<'js>,
    input: Value<'js>,
    options: Opt<Value<'js>>,
) -> rquickjs::Result<Value<'js>> {
    let options = parse_options(&ctx, options.0)?;
    match path_or_fd(&ctx, input)? {
        PathOrFd::Path(path) => stat_value(&ctx, &path, "stat", &options),
        PathOrFd::Fd(descriptor) => {
            let stat = vfs_call(&ctx, "fstat", |vfs| vfs.files.fstat(descriptor))?;
            stat_object(&ctx, &stat, options.bigint).map(Object::into_value)
        }
    }
}

pub(super) fn lstat_sync<'js>(
    ctx: Ctx<'js>,
    input: Value<'js>,
    options: Opt<Value<'js>>,
) -> rquickjs::Result<Value<'js>> {
    let path = path(&ctx, input)?;
    let options = parse_options(&ctx, options.0)?;
    stat_value(&ctx, &path, "lstat", &options)
}

/// The stats of `path` as `syscall`, `stat` or `lstat`, reports them, or
/// undefined for a missing path unless `options.throwIfNoEntry`.
pub(super) fn stat_value<'js>(
    ctx: &Ctx<'js>,
    path: &str,
    syscall: &str,
    options: &FsOptions,
) -> rquickjs::Result<Value<'js>> {
    let result = with_vfs(ctx, |vfs| {
        if syscall == "lstat" {
            vfs.lstat(path)
        } else {
            vfs.stat(path)
        }
    })?;
    match result {
        Ok(stat) => stat_object(ctx, &stat, options.bigint).map(Object::into_value),
        Err(error) if error.kind() == ErrorKind::NotFound && !options.throw_if_no_entry => {
            Ok(Value::new_undefined(ctx.clone()))
        }
        Err(error) if error.kind() == ErrorKind::NotFound => Err(throw_syscall_error(
            ctx,
            ErrorKind::NotFound,
            syscall,
            Some(path),
        )),
        Err(error) => Err(vfs_exception(ctx, "stat", &error)?.throw()),
    }
}

pub(super) fn exists_sync<'js>(ctx: Ctx<'js>, input: Value<'js>) -> rquickjs::Result<bool> {
    let path = path(&ctx, input)?;
    path_exists(&ctx, &path)
}

pub(super) fn statfs_sync<'js>(
    ctx: Ctx<'js>,
    input: Value<'js>,
    options: Opt<Value<'js>>,
) -> rquickjs::Result<Value<'js>> {
    let _path = path(&ctx, input)?;
    let options = parse_options(&ctx, options.0)?;
    statfs_object(&ctx, options.bigint).map(Object::into_value)
}

pub(super) fn access_promise<'js>(
    ctx: Ctx<'js>,
    input: Value<'js>,
    mode: Opt<u32>,
) -> rquickjs::Result<Promise<'js>> {
    promise_unit(ctx.clone(), access_sync(ctx, input, mode))
}
