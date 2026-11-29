#![allow(clippy::wildcard_imports)]

//! Renaming, copying and linking.

use super::*;

pub(super) fn rename_sync<'js>(
    ctx: Ctx<'js>,
    from: Value<'js>,
    to: Value<'js>,
) -> rquickjs::Result<()> {
    let from = path(&ctx, from)?;
    let to = path(&ctx, to)?;
    vfs_call(&ctx, "rename", |vfs| vfs.rename(&from, &to))
}

pub(super) fn copy_file_sync<'js>(
    ctx: Ctx<'js>,
    from: Value<'js>,
    to: Value<'js>,
    mode: Opt<Value<'js>>,
) -> rquickjs::Result<()> {
    let from = path(&ctx, from)?;
    let to = path(&ctx, to)?;
    check_copy_mode(&ctx, &to, mode.0)?;
    vfs_call(&ctx, "copy", |vfs| vfs.copy_file(&from, &to))
}

/// Checks a copy `mode` as workerd does before copying: it is one of 0 and
/// the `COPYFILE_*` flags, it is not `COPYFILE_FICLONE_FORCE`, and under
/// `COPYFILE_EXCL` nothing exists at `to`.
pub(super) fn check_copy_mode<'js>(
    ctx: &Ctx<'js>,
    to: &str,
    mode: Option<Value<'js>>,
) -> rquickjs::Result<()> {
    let Some(mode) = mode.filter(|mode| !mode.is_undefined()) else {
        return Ok(());
    };
    let number = mode.as_number();
    match [0, 1, 4, 2]
        .into_iter()
        .find(|allowed| number == Some(f64::from(*allowed)))
    {
        None => Err(throw_type_error(
            ctx,
            "ERR_INVALID_ARG_VALUE",
            &format!(
                "The argument 'mode' must be one of: 0, 1, 4, 2. Received {}",
                inspected(ctx, &mode)?
            ),
        )),
        Some(4) => Err(throw_error(
            ctx,
            "ERR_UNSUPPORTED_OPERATION",
            "The requested operation is unsupported",
        )),
        Some(1) if path_exists(ctx, to)? => Err(throw_syscall_error(
            ctx,
            ErrorKind::AlreadyExists,
            "copyFile",
            Some(to),
        )),
        Some(_) => Ok(()),
    }
}

pub(super) fn cp_sync<'js>(
    ctx: Ctx<'js>,
    from: Value<'js>,
    to: Value<'js>,
    options: Opt<Value<'js>>,
) -> rquickjs::Result<Value<'js>> {
    let (from, to, options) = copy_arguments(&ctx, from, to, options.0)?;
    vfs_call(&ctx, "cp", |vfs| vfs.copy(&from, &to, options))?;
    Ok(Value::new_undefined(ctx))
}

/// The paths and options of `cp`, checked as workerd checks them before
/// copying.
pub(super) fn copy_arguments<'js>(
    ctx: &Ctx<'js>,
    from: Value<'js>,
    to: Value<'js>,
    options: Option<Value<'js>>,
) -> rquickjs::Result<(String, String, CopyOptions)> {
    let options = copy_options(ctx, options)?;
    Ok((path(ctx, from)?, path(ctx, to)?, options))
}

pub(super) fn copy_options<'js>(
    ctx: &Ctx<'js>,
    options: Option<Value<'js>>,
) -> rquickjs::Result<CopyOptions> {
    let options = match options.filter(|options| !options.is_undefined()) {
        None => Object::new(ctx.clone())?,
        Some(options) if options.is_array() || options.is_function() => {
            return Err(invalid_options(ctx));
        }
        Some(options) => options.into_object().ok_or_else(|| invalid_options(ctx))?,
    };
    let boolean = |name: &str, default: bool| {
        let value: Value = options.get(name)?;
        if value.is_undefined() {
            return Ok(default);
        }
        value.as_bool().ok_or_else(|| {
            throw_type_error(
                ctx,
                "ERR_INVALID_ARG_TYPE",
                &format!("The \"options.{name}\" property must be of type boolean"),
            )
        })
    };
    let dereference = boolean("dereference", false)?;
    let error_on_exist = boolean("errorOnExist", false)?;
    let force = boolean("force", true)?;
    boolean("preserveTimestamps", false)?;
    let recursive = boolean("recursive", false)?;
    boolean("verbatimSymlinks", false)?;
    let mode: Value = options.get("mode")?;
    if !mode.is_undefined() && validate_uint32(ctx, &mode, "options.mode")? & 4 != 0 {
        return Err(throw_type_error(
            ctx,
            "ERR_INVALID_ARG_VALUE",
            "The property 'options.mode' is invalid. Received 'COPYFILE_FICLONE_FORCE is not supported'",
        ));
    }
    let filter: Value = options.get("filter")?;
    if filter.is_undefined() {
        return Ok(CopyOptions {
            recursive,
            force,
            error_on_exist,
            dereference,
        });
    }
    if !filter.is_function() {
        return Err(throw_type_error(
            ctx,
            "ERR_INVALID_ARG_TYPE",
            "The \"options.filter\" property must be of type function",
        ));
    }
    Err(throw_error(
        ctx,
        "ERR_UNSUPPORTED_OPERATION",
        "The requested operation is unsupported",
    ))
}

pub(super) fn invalid_options(ctx: &Ctx<'_>) -> rquickjs::Error {
    throw_type_error(
        ctx,
        "ERR_INVALID_ARG_TYPE",
        "The \"options\" argument must be of type object",
    )
}

pub(super) fn link_sync<'js>(
    ctx: Ctx<'js>,
    existing: Value<'js>,
    new: Value<'js>,
) -> rquickjs::Result<()> {
    let existing = path(&ctx, existing)?;
    let new = path(&ctx, new)?;
    vfs_call(&ctx, "link", |vfs| vfs.link(&existing, &new))
}

pub(super) fn symlink_sync<'js>(
    ctx: Ctx<'js>,
    target: Value<'js>,
    input: Value<'js>,
) -> rquickjs::Result<()> {
    let link = path(&ctx, input)?;
    let target = path(&ctx, target)?;
    vfs_call(&ctx, "link", |vfs| vfs.symlink(&target, &link))
}

pub(super) fn read_link_sync<'js>(
    ctx: Ctx<'js>,
    input: Value<'js>,
    options: Opt<Value<'js>>,
) -> rquickjs::Result<Value<'js>> {
    let path = link_path(&ctx, input, &options)?;
    let target = vfs_call(&ctx, "readlink", |vfs| vfs.read_link(&path))?;
    link_text(ctx, &target, options)
}

pub(super) fn realpath_sync<'js>(
    ctx: Ctx<'js>,
    input: Value<'js>,
    options: Opt<Value<'js>>,
) -> rquickjs::Result<Value<'js>> {
    let path = link_path(&ctx, input, &options)?;
    // A failure is reported as workerd's `readlink` reports it.
    let target = vfs_call(&ctx, "readlink", |vfs| vfs.realpath(&path))?;
    link_text(ctx, &target, options)
}

/// The path `input` names, once the encoding of `options` is checked.
fn link_path<'js>(
    ctx: &Ctx<'js>,
    input: Value<'js>,
    options: &Opt<Value<'js>>,
) -> rquickjs::Result<String> {
    check_encoding(ctx, options.0.as_ref(), EncodingCheck::NullRejected)?;
    path(ctx, input)
}

/// `target` decoded with the encoding of `options`, as
/// `Buffer.prototype.toString` decodes it.
fn link_text<'js>(
    ctx: Ctx<'js>,
    target: &str,
    options: Opt<Value<'js>>,
) -> rquickjs::Result<Value<'js>> {
    let options = parse_options(&ctx, options.0)?;
    let encoding = options.encoding.as_deref().unwrap_or("utf8");
    output(ctx, target.as_bytes(), Some(encoding))
}

pub(super) fn copy_file_promise<'js>(
    ctx: Ctx<'js>,
    from: Value<'js>,
    to: Value<'js>,
    mode: Opt<Value<'js>>,
) -> rquickjs::Result<Promise<'js>> {
    promise_unit(ctx.clone(), copy_file_sync(ctx, from, to, mode))
}

pub(super) fn copy_file_callback<'js>(
    ctx: &Ctx<'js>,
    mut args: Vec<Value<'js>>,
) -> rquickjs::Result<CallbackArguments<'js>> {
    let from = path(ctx, take_arg(ctx, &mut args)?)?;
    let to = path(ctx, take_arg(ctx, &mut args)?)?;
    check_copy_mode(ctx, &to, take_front_value(&mut args))?;
    Ok(reply(
        ctx,
        vfs_call(ctx, "copy", |vfs| vfs.copy_file(&from, &to)),
    ))
}

/// `(from, to, options?)`, with the arguments checked before the call, as
/// workerd checks them.
pub(super) fn cp_callback<'js>(
    ctx: &Ctx<'js>,
    mut args: Vec<Value<'js>>,
) -> rquickjs::Result<CallbackArguments<'js>> {
    let from = take_arg(ctx, &mut args)?;
    let to = take_arg(ctx, &mut args)?;
    let (from, to, options) = copy_arguments(ctx, from, to, args.pop())?;
    Ok(reply(
        ctx,
        vfs_call(ctx, "cp", |vfs| vfs.copy(&from, &to, options)),
    ))
}
