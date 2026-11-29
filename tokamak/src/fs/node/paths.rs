#![allow(clippy::wildcard_imports)]

//! The paths and descriptors node:fs functions are given.

use super::*;

/// The virtual path `value` names: a string or `Buffer` resolved as a URL
/// against the working directory, or a `file:` URL, spelled as names are
/// stored. Like workerd, it keeps the URL's empty segments, including a
/// trailing slash, and allows at most 4096 bytes and 48 slashes.
pub(super) fn path<'js>(ctx: &Ctx<'js>, value: Value<'js>) -> rquickjs::Result<String> {
    let url = path_url(ctx, value)?;
    if url.scheme() != "file" {
        return Err(Exception::throw_type(ctx, "File path must be a file: URL"));
    }
    if url.host_str().is_some_and(|host| !host.is_empty()) {
        return Err(crate::errors::throw_message(
            ctx,
            "File path must not have a host",
        ));
    }
    let path = stored_path(url);
    if path.len() > MAX_PATH_LENGTH {
        return Err(crate::errors::throw_message(ctx, "File path is too long"));
    }
    if path.matches('/').count() > MAX_PATH_SEGMENTS {
        return Err(crate::errors::throw_message(
            ctx,
            "File path has too many segments",
        ));
    }
    Ok(path)
}

/// The `file:` URL a path argument names, resolved as workerd resolves it.
pub(super) fn path_url<'js>(ctx: &Ctx<'js>, value: Value<'js>) -> rquickjs::Result<Url> {
    let invalid = |_| Exception::throw_type(ctx, "Invalid URL");
    if let Some(url) = url_object(ctx, &value)? {
        return Url::parse(&url.get::<_, String>("href")?).map_err(invalid);
    }
    let text = path_text(ctx, &value)?;
    if text.contains('\0') {
        return Err(throw_type_error(
            ctx,
            "ERR_INVALID_ARG_VALUE",
            "The argument 'path' must not contain null bytes",
        ));
    }
    let text = text
        .replace('#', "%23")
        .replace('?', "%3F")
        .replace("//", "/");
    let base = if text.starts_with('/') {
        "file://".to_owned()
    } else {
        with_vfs(ctx, |vfs| format!("file://{}/", vfs.working_directory()))?
    };
    Url::parse(&base)
        .and_then(|base| base.join(&text))
        .map_err(invalid)
}

/// The text of a string or `Buffer` path.
pub(super) fn path_text<'js>(ctx: &Ctx<'js>, value: &Value<'js>) -> rquickjs::Result<String> {
    if let Some(text) = value.as_string() {
        return text.to_string();
    }
    if let Some(object) = value.as_object()
        && object.is_instance_of(buffer_class(ctx)?)
    {
        let bytes = attached_bytes(ctx, value)?;
        return Ok(String::from_utf8_lossy(&bytes).into_owned());
    }
    Err(throw_type_error(
        ctx,
        "ERR_INVALID_ARG_TYPE",
        "The \"path\" argument must be of type string or an instance of Buffer or URL",
    ))
}

/// `value` when it is a `URL`.
pub(super) fn url_object<'js>(
    ctx: &Ctx<'js>,
    value: &Value<'js>,
) -> rquickjs::Result<Option<Object<'js>>> {
    let url: Option<Value> = ctx.globals().get("URL")?;
    Ok(match (value.as_object(), url) {
        (Some(object), Some(url)) if object.is_instance_of(&url) => Some(object.clone()),
        _ => None,
    })
}

/// `url`'s path with each escape of a byte names hold unescaped decoded once,
/// then parsed again as a path.
pub(super) fn stored_path(mut url: Url) -> String {
    let path = url.path().as_bytes();
    let mut decoded = String::with_capacity(path.len());
    let mut index = 0;
    while let Some(&byte) = path.get(index) {
        let escaped = escape_at(path, index);
        match escaped {
            Some(escaped) if escaped_in_names(escaped) => {
                push_escape(&mut decoded, escaped);
            }
            Some(escaped) => decoded.push(char::from(escaped)),
            None => decoded.push(char::from(byte)),
        }
        index += if escaped.is_some() { 3 } else { 1 };
    }
    url.set_path(&decoded);
    url.path().replace('^', "%5E")
}

pub(super) enum PathOrFd {
    Path(String),
    Fd(u32),
}

pub(super) fn path_or_fd<'js>(ctx: &Ctx<'js>, value: Value<'js>) -> rquickjs::Result<PathOrFd> {
    if value.is_number() {
        return descriptor_value(ctx, value).map(PathOrFd::Fd);
    }
    path(ctx, value).map(PathOrFd::Path)
}

/// Fails unless `path` exists, with `ERR_ENOENT` in `syscall` naming
/// `reported` when nothing is there.
pub(super) fn require_path(
    ctx: &Ctx<'_>,
    path: &str,
    follow_symlinks: bool,
    syscall: &str,
    reported: Option<&str>,
) -> rquickjs::Result<()> {
    checked_path(ctx, syscall, reported, |vfs| {
        let stat = if follow_symlinks {
            vfs.stat(path)
        } else {
            vfs.lstat(path)
        };
        stat.map(|_| ())
    })
}

/// Runs `operation`, failing as workerd's JavaScript layer does when the path
/// it looks up is missing: with `ERR_ENOENT` in `syscall` naming `reported`.
/// Other failures are those of workerd's `stat`.
pub(super) fn checked_path<T>(
    ctx: &Ctx<'_>,
    syscall: &str,
    reported: Option<&str>,
    operation: impl FnOnce(&mut VirtualFileSystem) -> VfsResult<T>,
) -> rquickjs::Result<T> {
    with_vfs(ctx, operation)?.or_else(|error| {
        if error.kind() == ErrorKind::NotFound {
            return Err(throw_syscall_error(
                ctx,
                ErrorKind::NotFound,
                syscall,
                reported,
            ));
        }
        Err(vfs_exception(ctx, "stat", &error)?.throw())
    })
}

/// The `pathname` of `input`, by which workerd's `lchown` and callback
/// `chown` name a missing path: undefined unless `input` is a URL.
pub(super) fn url_pathname(input: &Value<'_>) -> rquickjs::Result<Option<String>> {
    match input.as_object() {
        Some(object) => object.get("pathname"),
        None => Ok(None),
    }
}

/// Whether `path` names something, following symbolic links.
pub(super) fn path_exists(ctx: &Ctx<'_>, path: &str) -> rquickjs::Result<bool> {
    with_vfs(ctx, |vfs| vfs.stat(path).is_ok())
}

/// Fails unless `path` exists, as workerd's `setLastModified` reports it:
/// a missing path in `utimes` naming it, and other failures in `futimes`.
pub(super) fn require_times_path(
    ctx: &Ctx<'_>,
    path: &str,
    follow_symlinks: bool,
) -> rquickjs::Result<()> {
    let result = with_vfs(ctx, |vfs| {
        if follow_symlinks {
            vfs.stat(path)
        } else {
            vfs.lstat(path)
        }
    })?;
    match result {
        Ok(_) => Ok(()),
        Err(error) if error.kind() == ErrorKind::NotFound => {
            Err(vfs_exception(ctx, "utimes", &error.at(path))?.throw())
        }
        Err(error) => Err(vfs_exception(ctx, "futimes", &error)?.throw()),
    }
}

/// Everything before the final slash of `path`, or `"/"` when nothing is.
pub(super) fn parent_of(path: &str) -> &str {
    match path.rfind('/') {
        Some(0) | None => "/",
        Some(slash) => &path[..slash],
    }
}
