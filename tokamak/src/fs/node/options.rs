#![allow(clippy::wildcard_imports)]

//! The options node:fs functions take.

use super::*;

#[allow(clippy::struct_excessive_bools)]
pub(super) struct FsOptions {
    pub(super) encoding: Option<String>,
    pub(super) recursive: bool,
    pub(super) with_file_types: bool,
    pub(super) bigint: bool,
    pub(super) throw_if_no_entry: bool,
}

impl Default for FsOptions {
    fn default() -> Self {
        Self {
            encoding: None,
            recursive: false,
            with_file_types: false,
            bigint: false,
            throw_if_no_entry: true,
        }
    }
}

pub(super) fn parse_options<'js>(
    ctx: &Ctx<'js>,
    value: Option<Value<'js>>,
) -> rquickjs::Result<FsOptions> {
    let Some(value) = value else {
        return Ok(FsOptions::default());
    };
    if value.is_undefined() || value.is_null() || value.is_bool() {
        return Ok(FsOptions::default());
    }
    if let Some(encoding) = value.as_string() {
        return Ok(FsOptions {
            encoding: Some(encoding.to_string()?),
            ..FsOptions::default()
        });
    }
    let object = value
        .try_into_object()
        .map_err(|_| Exception::throw_type(ctx, "filesystem options must be a string or object"))?;
    let boolean = |name: &str, default: bool| -> rquickjs::Result<bool> {
        Ok(object.get::<_, Option<bool>>(name)?.unwrap_or(default))
    };
    Ok(FsOptions {
        encoding: object.get("encoding")?,
        recursive: boolean("recursive", false)?,
        with_file_types: boolean("withFileTypes", false)?,
        bigint: boolean("bigint", false)?,
        throw_if_no_entry: boolean("throwIfNoEntry", true)?,
    })
}

/// How a read checks its options before reading.
#[derive(Clone, Copy, PartialEq, Eq)]
pub(super) enum EncodingCheck {
    /// A string or `null` names the encoding, which may be `null`.
    NullAllowed,
    /// A string or `null` names the encoding, which may not be `null`.
    NullRejected,
    /// The options are an object, whose encoding may not be `null`.
    ObjectOnly,
}

/// Checks a read's `options` as workerd does before reading: they are an
/// object, or a string or `null` naming the encoding, and the encoding is
/// `"buffer"` or one `Buffer.isEncoding` accepts.
pub(super) fn check_encoding<'js>(
    ctx: &Ctx<'js>,
    options: Option<&Value<'js>>,
    check: EncodingCheck,
) -> rquickjs::Result<()> {
    let Some(options) = options.filter(|options| !options.is_undefined()) else {
        return Ok(());
    };
    let named = check != EncodingCheck::ObjectOnly && (options.is_string() || options.is_null());
    let encoding: Value = if named {
        options.clone()
    } else if options.is_object() && !options.is_array() && !options.is_function() {
        Object::from_value(options.clone())?.get("encoding")?
    } else {
        return Err(throw_type_error(
            ctx,
            "ERR_INVALID_ARG_TYPE",
            "The \"options\" argument must be of type object",
        ));
    };
    let allowed = encoding.is_undefined()
        || (encoding.is_null() && check == EncodingCheck::NullAllowed)
        || is_encoding(ctx, &encoding)?;
    if allowed {
        return Ok(());
    }
    Err(throw_type_error(
        ctx,
        "ERR_INVALID_ARG_VALUE",
        &format!(
            "The property 'options.encoding' is invalid. Received {}",
            inspected(ctx, &encoding)?
        ),
    ))
}

/// Whether `encoding` is `"buffer"` or an encoding `Buffer.isEncoding` accepts.
pub(super) fn is_encoding<'js>(ctx: &Ctx<'js>, encoding: &Value<'js>) -> rquickjs::Result<bool> {
    if let Some(text) = encoding.as_string()
        && text.to_string()? == "buffer"
    {
        return Ok(true);
    }
    let class = buffer_class(ctx)?;
    let is_encoding: Function = class.get("isEncoding")?;
    is_encoding.call((This(class), encoding.clone()))
}

pub(super) fn option_property<'js>(
    value: Option<&Value<'js>>,
    name: &str,
) -> rquickjs::Result<Option<Value<'js>>> {
    value
        .and_then(Value::as_object)
        .map_or(Ok(None), |object| object.get(name))
}

/// The options the numeric open `flags` name; `0` opens for reading only.
const fn numeric_open_options(flags: i32) -> OpenOptions {
    let access = flags & 3;
    OpenOptions {
        read: access != 1,
        write: access != 0,
        append: flags & 1024 != 0,
        create: flags & 64 != 0,
        exclusive: flags & 128 != 0,
        truncate: flags & 512 != 0,
    }
}

pub(super) fn open_options<'js>(
    ctx: &Ctx<'js>,
    value: Option<Value<'js>>,
) -> rquickjs::Result<OpenOptions> {
    let Some(value) = value else {
        return Ok(numeric_open_options(0));
    };
    if value.is_number() {
        return Ok(numeric_open_options(*Coerced::<i32>::from_js(ctx, value)?));
    }
    let flags = Coerced::<String>::from_js(ctx, value)?.0;
    let value = flags.as_str();
    let first = value.chars().next().unwrap_or('r');
    if !matches!(first, 'r' | 'w' | 'a')
        || value
            .chars()
            .skip(1)
            .any(|character| !matches!(character, '+' | 'x' | 's'))
    {
        return Err(Exception::throw_type(ctx, "invalid file open flags"));
    }
    let plus = value.contains('+');
    Ok(OpenOptions {
        read: first == 'r' || plus,
        write: first != 'r' || plus,
        append: first == 'a',
        create: matches!(first, 'w' | 'a') || value.contains('x'),
        exclusive: value.contains('x'),
        truncate: first == 'w',
    })
}
