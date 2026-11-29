#![allow(clippy::wildcard_imports)]

//! Creating, listing and removing directories and their entries.

use super::*;

pub(super) fn mkdir_sync<'js>(
    ctx: Ctx<'js>,
    input: Value<'js>,
    options: Opt<Value<'js>>,
) -> rquickjs::Result<Value<'js>> {
    let path = path(&ctx, input)?;
    let options_value = options.0;
    let options = if let Some(value) = options_value.as_ref()
        && value.is_number()
    {
        validate_mode(&ctx, value.clone())?;
        FsOptions::default()
    } else {
        if let Some(mode) = option_property(options_value.as_ref(), "mode")?
            && !mode.is_undefined()
        {
            validate_mode(&ctx, mode)?;
        }
        parse_options(&ctx, options_value)?
    };
    vfs_call(&ctx, "mkdir", |vfs| vfs.mkdir(&path, options.recursive))?.into_js(&ctx)
}

pub(super) fn readdir_sync<'js>(
    ctx: Ctx<'js>,
    input: Value<'js>,
    options: Opt<Value<'js>>,
) -> rquickjs::Result<Value<'js>> {
    check_encoding(&ctx, options.0.as_ref(), EncodingCheck::NullRejected)?;
    let path = path(&ctx, input)?;
    let options = parse_options(&ctx, options.0)?;
    let items = dir_items(&ctx, &path, options.recursive)?;
    let encoding = options.encoding.as_deref();
    let result = Array::new(ctx.clone())?;
    for (index, item) in items.into_iter().enumerate() {
        let value = if options.with_file_types {
            item_dirent(&ctx, &item, encoding)?.into_value()
        } else {
            text_value(&ctx, &item.name, encoding)?
        };
        result.set(index, value)?;
    }
    Ok(result.into_value())
}

/// The entries in `path`, or below it when `recursive`, each named by its full
/// path without the leading slash.
pub(super) fn dir_items(
    ctx: &Ctx<'_>,
    path: &str,
    recursive: bool,
) -> rquickjs::Result<Vec<DirItem>> {
    if !recursive {
        let (parent, entries) = vfs_call(ctx, "readdir", |vfs| {
            Ok((normalized_path(path)?, vfs.read_dir(path)?))
        })?;
        return Ok(entries
            .into_iter()
            .map(|entry| DirItem {
                name: entry.name.clone(),
                parent: parent.clone(),
                entry,
            })
            .collect());
    }
    let entries = vfs_call(ctx, "readdir", |vfs| vfs.walk(path))?;
    Ok(entries
        .into_iter()
        .map(|(entry_path, entry)| DirItem {
            name: entry_path.trim_start_matches('/').to_owned(),
            parent: parent_of(&entry_path).to_owned(),
            entry,
        })
        .collect())
}

pub(super) fn unlink_sync<'js>(ctx: Ctx<'js>, input: Value<'js>) -> rquickjs::Result<()> {
    let path = path(&ctx, input)?;
    vfs_call(&ctx, "unlink", |vfs| vfs.remove_file(&path))
}

pub(super) fn rm_sync<'js>(
    ctx: Ctx<'js>,
    input: Value<'js>,
    options: Opt<Value<'js>>,
) -> rquickjs::Result<()> {
    let path = path(&ctx, input)?;
    // workerd checks `force` but does not act on it.
    option_property(options.0.as_ref(), "force")?
        .map(|value| bool::from_js(&ctx, value))
        .transpose()?;
    let options = parse_options(&ctx, options.0)?;
    vfs_call(&ctx, "rm", |vfs| {
        vfs.remove(&path, options.recursive, false)
    })
}

pub(super) fn rmdir_sync<'js>(
    ctx: Ctx<'js>,
    input: Value<'js>,
    options: Opt<Value<'js>>,
) -> rquickjs::Result<()> {
    let path = path(&ctx, input)?;
    let options = parse_options(&ctx, options.0)?;
    vfs_call(&ctx, "rm", |vfs| vfs.remove(&path, options.recursive, true))
}

pub(super) fn mkdtemp_sync<'js>(
    ctx: Ctx<'js>,
    prefix: Value<'js>,
    options: Opt<Value<'js>>,
) -> rquickjs::Result<Value<'js>> {
    check_encoding(&ctx, options.0.as_ref(), EncodingCheck::NullRejected)?;
    let prefix = path(&ctx, prefix)?;
    match vfs_call(&ctx, "mkdir", |vfs| vfs.make_temp_dir(&prefix))? {
        Some(path) => path.into_js(&ctx),
        None => Err(throw_syscall_error(
            &ctx,
            ErrorKind::InvalidInput,
            "mkdtemp",
            None,
        )),
    }
}

pub(super) fn opendir_sync<'js>(
    ctx: Ctx<'js>,
    input: Value<'js>,
    options: Opt<Value<'js>>,
) -> rquickjs::Result<Value<'js>> {
    check_encoding(&ctx, options.0.as_ref(), EncodingCheck::ObjectOnly)?;
    let normalized = path(&ctx, input.clone())?;
    let options = parse_options(&ctx, options.0)?;
    let entries = dir_items(&ctx, &normalized, options.recursive)?;
    dir_object(&ctx, input, entries, options.encoding.as_deref()).map(Object::into_value)
}

pub(super) fn unlink_promise<'js>(
    ctx: Ctx<'js>,
    input: Value<'js>,
) -> rquickjs::Result<Promise<'js>> {
    promise_unit(ctx.clone(), unlink_sync(ctx, input))
}
