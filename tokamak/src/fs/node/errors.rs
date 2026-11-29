#![allow(clippy::wildcard_imports)]

//! The errors node:fs throws, as Node and workerd word them.

use super::*;
use crate::errors::new_error;

/// `error` as workerd's system call `syscall` reports it: an `Error` with
/// own `syscall`, `code` and, when it names one, `path`, as libuv errors have.
/// An error without a code is a plain `Error`.
pub(super) fn vfs_exception<'js>(
    ctx: &Ctx<'js>,
    syscall: &str,
    error: &VfsError,
) -> rquickjs::Result<Exception<'js>> {
    let exception = new_error(ctx, &error.message(syscall))?;
    let object = exception.as_object();
    match error.code() {
        Code::System(code) => {
            object.set("syscall", syscall)?;
            object.set("code", code)?;
            if !error.path.is_empty() {
                object.set("path", error.path.as_str())?;
            }
        }
        Code::Plain(code) => object.set("code", code)?,
        Code::None => {}
    }
    Ok(exception)
}

/// Throws workerd's `ERR_ENOENT`, or for `AlreadyExists` its `ERR_EEXIST`,
/// from `syscall`: an `Error` with own `code`, `name`, `syscall`, `errno` and
/// `path`. A missing `path` reads as `undefined`, as it does in workerd.
pub(super) fn throw_syscall_error(
    ctx: &Ctx<'_>,
    kind: ErrorKind,
    syscall: &str,
    path: Option<&str>,
) -> rquickjs::Error {
    match syscall_error(ctx, kind, syscall, path) {
        Ok(exception) => exception.throw(),
        Err(error) => error,
    }
}

pub(super) fn syscall_error<'js>(
    ctx: &Ctx<'js>,
    kind: ErrorKind,
    syscall: &str,
    path: Option<&str>,
) -> rquickjs::Result<Exception<'js>> {
    let (message, errno) = match kind {
        ErrorKind::AlreadyExists => ("file already exists", -17),
        ErrorKind::InvalidInput => ("invalid argument", -22),
        _ => ("no such file or directory", -2),
    };
    // workerd's `ERR_ENOENT` always names the path; its other errors name one
    // only when given.
    let message = match (kind, path) {
        (ErrorKind::NotFound, path) => {
            format!("{message}, {syscall} '{}'", path.unwrap_or("undefined"))
        }
        (_, Some(path)) if !path.is_empty() => format!("{message}, {syscall} '{path}'"),
        _ => message.to_owned(),
    };
    let exception = new_error(ctx, &message)?;
    let object = exception.as_object();
    object.set("code", kind.code().name())?;
    object.set("name", "Error")?;
    object.set("syscall", syscall)?;
    object.set("errno", errno)?;
    object.set("path", path)?;
    Ok(exception)
}

/// Throws an `Error` carrying the Node.js error `code`.
pub(super) fn throw_error(ctx: &Ctx<'_>, code: &str, message: &str) -> rquickjs::Error {
    let exception = match new_error(ctx, message) {
        Ok(exception) => exception,
        Err(error) => return error,
    };
    let _thrown = exception.throw();
    with_code(ctx, code)
}

/// Throws a `TypeError` carrying the Node.js error `code`.
pub(super) fn throw_type_error(ctx: &Ctx<'_>, code: &str, message: &str) -> rquickjs::Error {
    let _thrown = Exception::throw_type(ctx, message);
    with_code(ctx, code)
}

/// Throws a `RangeError` carrying the Node.js error `code`.
pub(super) fn throw_range_error(ctx: &Ctx<'_>, code: &str, message: &str) -> rquickjs::Error {
    let _thrown = Exception::throw_range(ctx, message);
    with_code(ctx, code)
}

/// A primitive as `util.inspect` shows it in Node.js error messages.
pub(super) fn inspected<'js>(ctx: &Ctx<'js>, value: &Value<'js>) -> rquickjs::Result<String> {
    if let Some(text) = value.as_string() {
        return Ok(format!("'{}'", text.to_string()?));
    }
    ctx.globals()
        .get::<_, Function>("String")?
        .call((value.clone(),))
}

/// Throws the pending exception again with `code` set on it.
pub(super) fn with_code(ctx: &Ctx<'_>, code: &str) -> rquickjs::Error {
    let exception = ctx.catch();
    if let Some(object) = exception.as_object()
        && let Err(error) = object.set("code", code)
    {
        return error;
    }
    ctx.throw(exception)
}
