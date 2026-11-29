#![allow(clippy::wildcard_imports)]

//! Operations on an open file descriptor.

use super::*;

/// Also serves `fdatasync`.
pub(super) fn fsync_sync(ctx: Ctx<'_>, descriptor: u32) -> rquickjs::Result<()> {
    require_descriptor(&ctx, descriptor, "fstat")
}

pub(super) fn readv_sync<'js>(
    ctx: Ctx<'js>,
    descriptor: Value<'js>,
    buffers: Value<'js>,
    position: Opt<Value<'js>>,
) -> rquickjs::Result<u32> {
    let descriptor = descriptor_value(&ctx, descriptor)?;
    let read = vector_read(&ctx, &buffers, position.0)?;
    read_views(&ctx, descriptor, &read)
}

pub(super) fn writev_sync<'js>(
    ctx: Ctx<'js>,
    descriptor: Value<'js>,
    buffers: Value<'js>,
    position: Opt<Value<'js>>,
) -> rquickjs::Result<u32> {
    let descriptor = descriptor_value(&ctx, descriptor)?;
    let write = vector_write(&ctx, buffers, defined(position.0))?;
    write_views(&ctx, descriptor, &write)
}

pub(super) fn open_sync<'js>(
    ctx: Ctx<'js>,
    input: Value<'js>,
    flags: Opt<Value<'js>>,
    mode: Opt<Value<'js>>,
) -> rquickjs::Result<u32> {
    let path = path(&ctx, input)?;
    if let Some(mode) = mode.0 {
        validate_mode(&ctx, mode)?;
    }
    let options = open_options(&ctx, flags.0)?;
    vfs_call(&ctx, "open", |vfs| vfs.open(&path, options))
}

pub(super) fn close_sync(ctx: Ctx<'_>, descriptor: u32) -> rquickjs::Result<()> {
    close_descriptor(&ctx, descriptor)
}

/// Closes `descriptor`. Closing one that is not open does nothing, as in
/// workerd.
pub(super) fn close_descriptor(ctx: &Ctx<'_>, descriptor: u32) -> rquickjs::Result<()> {
    with_vfs(ctx, |vfs| vfs.files.close(descriptor))
}

pub(super) fn read_sync<'js>(
    ctx: Ctx<'js>,
    descriptor: Value<'js>,
    buffer: Value<'js>,
    args: Rest<Value<'js>>,
) -> rquickjs::Result<u32> {
    let descriptor = descriptor_value(&ctx, descriptor)?;
    let read = sync_read(&ctx, buffer, args.0)?;
    read_views(&ctx, descriptor, &read)
}

pub(super) fn write_sync<'js>(
    ctx: Ctx<'js>,
    descriptor: Value<'js>,
    value: Value<'js>,
    args: Rest<Value<'js>>,
) -> rquickjs::Result<u32> {
    let descriptor = descriptor_value(&ctx, descriptor)?;
    let write = write_request(&ctx, value, args.0, sync_string_write)?;
    write_views(&ctx, descriptor, &write)
}

/// Perform `write`, returning the byte count. Writing no views writes nothing.
pub(super) fn write_views<'js>(
    ctx: &Ctx<'js>,
    descriptor: u32,
    write: &WriteRequest<'js>,
) -> rquickjs::Result<u32> {
    if write.buffers.is_empty() {
        return Ok(0);
    }
    let position = file_position(ctx, write.position.clone())?;
    let written = vfs_call(ctx, "write", |vfs| {
        vfs.files.writev(descriptor, &write.buffers, position)
    })?;
    u32::try_from(written).map_err(|_| Exception::throw_range(ctx, "write is too large"))
}

pub(super) fn ftruncate_sync(
    ctx: Ctx<'_>,
    descriptor: u32,
    length: Opt<u64>,
) -> rquickjs::Result<()> {
    vfs_call(&ctx, "ftruncate", |vfs| {
        vfs.files.ftruncate(descriptor, length.0.unwrap_or(0))
    })
}

pub(super) fn readv_callback<'js>(
    ctx: &Ctx<'js>,
    mut args: Vec<Value<'js>>,
) -> rquickjs::Result<CallbackArguments<'js>> {
    let descriptor = take_arg(ctx, &mut args)?;
    let buffers = take_arg(ctx, &mut args)?;
    let position = Opt(args.pop());
    optional_position(ctx, position.0.clone())?;
    let count = readv_sync(ctx.clone(), descriptor, buffers.clone(), position);
    Ok(reply_with_buffer(ctx, count, buffers))
}

pub(super) fn write_callback<'js>(
    ctx: &Ctx<'js>,
    mut args: Vec<Value<'js>>,
) -> rquickjs::Result<CallbackArguments<'js>> {
    let descriptor = take_descriptor(ctx, &mut args)?;
    let value = take_arg(ctx, &mut args)?;
    let write = write_request(ctx, value, args, callback_string_write)?;
    let count = write_views(ctx, descriptor, &write);
    Ok(reply_with_buffer(ctx, count, write.data))
}

pub(super) fn writev_callback<'js>(
    ctx: &Ctx<'js>,
    mut args: Vec<Value<'js>>,
) -> rquickjs::Result<CallbackArguments<'js>> {
    let descriptor = take_descriptor(ctx, &mut args)?;
    let buffers = take_arg(ctx, &mut args)?;
    let write = vector_write(ctx, buffers, args.pop())?;
    let count = write_views(ctx, descriptor, &write);
    Ok(reply_with_buffer(ctx, count, write.data))
}

/// `fs.read(fd, ...args)`, which takes its callback from among `args` and,
/// as workerd does, passes it the error of an invalid descriptor.
pub(super) fn read_callback<'js>(ctx: Ctx<'js>, args: Rest<Value<'js>>) -> rquickjs::Result<()> {
    let mut args = args.0;
    let descriptor =
        take_front_value(&mut args).unwrap_or_else(|| Value::new_undefined(ctx.clone()));
    let (read, callback) = callback_read(&ctx, &args)?;
    let count = if read.is_empty(&ctx)? {
        Ok(0)
    } else {
        descriptor_value(&ctx, descriptor)
            .and_then(|descriptor| read_views(&ctx, descriptor, &read.request(&ctx)?))
    };
    callback_values(&ctx, callback, reply_with_buffer(&ctx, count, read.buffer))
}

pub(super) fn fchmod_sync<'js>(
    ctx: Ctx<'js>,
    descriptor: u32,
    mode: Value<'js>,
) -> rquickjs::Result<()> {
    validate_mode(&ctx, mode)?;
    require_descriptor(&ctx, descriptor, "fstat")
}

pub(super) fn fchown_sync(
    ctx: Ctx<'_>,
    descriptor: u32,
    _uid: u32,
    _gid: u32,
) -> rquickjs::Result<()> {
    require_descriptor(&ctx, descriptor, "fstat")
}

pub(super) fn futimes_sync(
    ctx: Ctx<'_>,
    descriptor: u32,
    _atime: Value<'_>,
    _mtime: Value<'_>,
) -> rquickjs::Result<()> {
    require_descriptor(&ctx, descriptor, "futimes")
}

pub(super) fn fstat_sync<'js>(
    ctx: Ctx<'js>,
    descriptor: u32,
    options: Opt<Value<'js>>,
) -> rquickjs::Result<Object<'js>> {
    let options = parse_options(&ctx, options.0)?;
    let stat = vfs_call(&ctx, "fstat", |vfs| vfs.files.fstat(descriptor))?;
    stat_object(&ctx, &stat, options.bigint)
}

/// Fails unless `descriptor` is open, as `syscall` reports it.
pub(super) fn require_descriptor(
    ctx: &Ctx<'_>,
    descriptor: u32,
    syscall: &str,
) -> rquickjs::Result<()> {
    vfs_call(ctx, syscall, |vfs| vfs.files.fstat(descriptor).map(|_| ()))
}
