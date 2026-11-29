#![allow(clippy::wildcard_imports)]

//! Reading and writing file content, by path and by descriptor.

use super::*;

/// The whole content of the file `descriptor` names, as workerd's `readAll`
/// reads it, leaving the descriptor at the end of the file.
pub(super) fn read_descriptor(ctx: &Ctx<'_>, descriptor: u32) -> rquickjs::Result<Vec<u8>> {
    let size = vfs_call(ctx, "fread", |vfs| vfs.files.whole_read_size(descriptor))?;
    let size = usize::try_from(size)
        .map_err(|_| Exception::throw_range(ctx, "file is too large to read"))?;
    let bytes = vfs_call(ctx, "freadAll", |vfs| {
        vfs.files.read(descriptor, size, Some(0))
    });
    vfs_call(ctx, "fread", |vfs| vfs.files.seek_end(descriptor))?;
    bytes
}

/// Writes `data` as the whole content of the file `descriptor` names, as
/// workerd's `writeAll` does: after the existing content when `append` or the
/// descriptor appends, leaving the descriptor at the end of the file.
pub(super) fn write_descriptor(
    ctx: &Ctx<'_>,
    descriptor: u32,
    data: &[u8],
    append: bool,
) -> rquickjs::Result<usize> {
    let appends = vfs_call(ctx, "fwrite", |vfs| {
        vfs.files.whole_write_appends(descriptor)
    })?;
    let written = if append || appends {
        vfs_call(ctx, "write", |vfs| {
            let size = vfs.files.fstat(descriptor)?.size;
            vfs.files.write(descriptor, data, Some(size))
        })
    } else {
        vfs_call(ctx, "fwriteAll", |vfs| {
            vfs.files.ftruncate(descriptor, 0)?;
            vfs.files.write(descriptor, data, Some(0))
        })
    };
    vfs_call(ctx, "fwrite", |vfs| vfs.files.seek_end(descriptor))?;
    written
}

pub(super) fn read_file_sync<'js>(
    ctx: Ctx<'js>,
    input: Value<'js>,
    options: Opt<Value<'js>>,
) -> rquickjs::Result<Value<'js>> {
    check_encoding(&ctx, options.0.as_ref(), EncodingCheck::NullAllowed)?;
    let options = parse_options(&ctx, options.0)?;
    let bytes = match path_or_fd(&ctx, input)? {
        PathOrFd::Path(path) => vfs_call(&ctx, "readAll", |vfs| vfs.read_file(&path))?,
        PathOrFd::Fd(descriptor) => read_descriptor(&ctx, descriptor)?,
    };
    output(ctx, &bytes, options.encoding.as_deref())
}

pub(super) fn write_file_sync<'js>(
    ctx: Ctx<'js>,
    input: Value<'js>,
    data: Value<'js>,
    options: Opt<Value<'js>>,
) -> rquickjs::Result<Value<'js>> {
    write_all(&ctx, input, data, options.0)?.into_js(&ctx)
}

/// Writes `data` as the whole content of the file or descriptor `input`
/// names, as workerd's `writeFileSync` does, returning the bytes written.
pub(super) fn write_all<'js>(
    ctx: &Ctx<'js>,
    input: Value<'js>,
    data: Value<'js>,
    options: Option<Value<'js>>,
) -> rquickjs::Result<usize> {
    let ctx = ctx.clone();
    let bytes = attached_bytes(&ctx, &file_view(&ctx, data, options.as_ref())?)?;
    let flag = option_property(options.as_ref(), "flag")?
        .filter(|flag| !flag.is_undefined())
        .map_or_else(|| "w".into_js(&ctx), Ok)?;
    let flags = open_options(&ctx, Some(flag.clone()))?;
    if !flags.write {
        return Err(throw_type_error(
            &ctx,
            "ERR_INVALID_ARG_VALUE",
            &format!(
                "The argument 'flag' must be indicate write or append. Received {}",
                inspected(&ctx, &flag)?
            ),
        ));
    }
    match path_or_fd(&ctx, input)? {
        PathOrFd::Path(path) => vfs_call(&ctx, "writeAll", |vfs| {
            vfs.write_file(&path, &bytes, flags.append, flags.exclusive)
        }),
        PathOrFd::Fd(descriptor) => write_descriptor(&ctx, descriptor, &bytes, flags.append),
    }
}

pub(super) fn append_file_sync<'js>(
    ctx: Ctx<'js>,
    input: Value<'js>,
    data: Value<'js>,
    options: Opt<Value<'js>>,
) -> rquickjs::Result<Value<'js>> {
    let options = append_options(&ctx, options.0)?;
    write_file_sync(ctx, input, data, Opt(Some(options)))
}

/// The `writeFileSync` options an append of `options` writes with, as
/// workerd's `appendFileSync` builds them: a string or `null` names the
/// encoding, other values' `encoding` and `flag` default to `utf8` and `a`.
pub(super) fn append_options<'js>(
    ctx: &Ctx<'js>,
    options: Option<Value<'js>>,
) -> rquickjs::Result<Value<'js>> {
    let options = options.filter(|options| !options.is_undefined());
    let named = options
        .as_ref()
        .filter(|options| options.is_string() || options.is_null());
    let encoding = match named {
        Some(encoding) => Some(encoding.clone()),
        None => option_property(options.as_ref(), "encoding")?,
    };
    let flag = option_property(options.as_ref(), "flag")?;
    let defined = |value: Option<Value<'js>>, default: &str| match value {
        Some(value) if !value.is_undefined() => Ok(value),
        _ => default.into_js(ctx),
    };
    let append = Object::new(ctx.clone())?;
    append.set("encoding", defined(encoding, "utf8")?)?;
    append.set("flag", defined(flag, "a")?)?;
    Ok(append.into_value())
}

pub(super) fn open_as_blob<'js>(
    ctx: Ctx<'js>,
    input: Value<'js>,
    options: Opt<Value<'js>>,
) -> rquickjs::Result<Value<'js>> {
    let path = path(&ctx, input)?;
    let blob_type = blob_type(&ctx, options.0)?;
    let bytes = vfs_call(&ctx, "open", |vfs| vfs.read_file(&path))?;
    blob_object(&ctx, bytes, &blob_type).map(Object::into_value)
}

/// `openAsBlob`'s `options.type`, checked as workerd checks it.
pub(super) fn blob_type<'js>(
    ctx: &Ctx<'js>,
    options: Option<Value<'js>>,
) -> rquickjs::Result<String> {
    let Some(options) = options.filter(|options| !options.is_undefined()) else {
        return Ok(String::new());
    };
    let invalid = |name: &str, kind: &str| {
        throw_type_error(
            ctx,
            "ERR_INVALID_ARG_TYPE",
            &format!("The \"{name}\" argument must be of type {kind}"),
        )
    };
    if options.is_array() || options.is_function() {
        return Err(invalid("options", "object"));
    }
    let options = options
        .into_object()
        .ok_or_else(|| invalid("options", "object"))?;
    match options.get::<_, Value>("type")? {
        blob_type if blob_type.is_undefined() => Ok(String::new()),
        blob_type => blob_type
            .into_string()
            .ok_or_else(|| invalid("options.type", "string"))?
            .to_string(),
    }
}

pub(super) fn truncate_sync<'js>(
    ctx: Ctx<'js>,
    input: Value<'js>,
    length: Opt<u64>,
) -> rquickjs::Result<()> {
    let path = path(&ctx, input)?;
    vfs_call(&ctx, "ftruncate", |vfs| {
        vfs.truncate(&path, length.0.unwrap_or(0))
    })
}

pub(super) fn truncate_promise<'js>(
    ctx: Ctx<'js>,
    input: Value<'js>,
    length: Opt<u64>,
) -> rquickjs::Result<Promise<'js>> {
    promise_unit(ctx.clone(), truncate_sync(ctx, input, length))
}
