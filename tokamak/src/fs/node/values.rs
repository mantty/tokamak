#![allow(clippy::wildcard_imports)]

//! Checking the values node:fs functions are called with.

use super::*;

/// The largest integer a JavaScript number holds exactly.
pub(super) const MAX_SAFE_INTEGER: f64 = 9_007_199_254_740_991.0;

/// A typed array or `DataView`.
pub(super) fn is_array_buffer_view(value: &Value<'_>) -> bool {
    // SAFETY: Both calls only read the class of a live value.
    unsafe { qjs::JS_GetTypedArrayType(value.as_raw()) >= 0 || qjs::JS_IsDataView(value.as_raw()) }
}

/// The non-negative integer property `name` of `object`.
pub(super) fn index_property<'js>(
    ctx: &Ctx<'js>,
    object: &Object<'js>,
    name: &str,
) -> rquickjs::Result<u64> {
    Coerced::<u64>::from_js(ctx, object.get(name)?).map(|value| value.0)
}

/// `value` as `validateInteger(value, name, 0)` accepts it.
pub(super) fn validate_integer<'js>(
    ctx: &Ctx<'js>,
    value: Value<'js>,
    name: &str,
) -> rquickjs::Result<u64> {
    let range = 0.0..=MAX_SAFE_INTEGER;
    validate_integer_range(ctx, &value, name, range, ">= 0 && <= 9007199254740991")
}

/// `value` validated as a position, with `undefined` read as `null`.
pub(super) fn optional_position<'js>(
    ctx: &Ctx<'js>,
    value: Option<Value<'js>>,
) -> rquickjs::Result<Option<Value<'js>>> {
    defined(value).map_or(Ok(None), |value| validate_position(ctx, value, "position"))
}

/// `value` as `validatePosition(value, name)` accepts it: `null`, a bigint or
/// an unsigned 32-bit integer.
pub(super) fn validate_position<'js>(
    ctx: &Ctx<'js>,
    value: Value<'js>,
    name: &str,
) -> rquickjs::Result<Option<Value<'js>>> {
    if value.is_null() {
        return Ok(None);
    }
    if value.is_big_int() {
        return Ok(Some(value));
    }
    if !value.is_number() {
        return Err(throw_type_error(
            ctx,
            "ERR_INVALID_ARG_TYPE",
            &format!(
                "The \"{name}\" {} must be of type bigint or one of integer or null",
                argument_kind(name)
            ),
        ));
    }
    validate_uint32(ctx, &value, name)?;
    Ok(Some(value))
}

/// `value` as `validateUint32(value, name)` accepts it, which converts a
/// non-number to a number first and so throws for a bigint or symbol.
pub(super) fn validate_uint32<'js>(
    ctx: &Ctx<'js>,
    value: &Value<'js>,
    name: &str,
) -> rquickjs::Result<u32> {
    if !value.is_number() {
        Coerced::<f64>::from_js(ctx, value.clone())?;
    }
    validate_integer_range(
        ctx,
        value,
        name,
        0.0..=f64::from(u32::MAX),
        ">= 0 && < 4294967296",
    )
}

/// The file descriptor `value` names, as `getValidatedFd` accepts it.
pub(super) fn descriptor_value<'js>(ctx: &Ctx<'js>, value: Value<'js>) -> rquickjs::Result<u32> {
    let range = 0.0..=f64::from(i32::MAX);
    validate_integer_range(ctx, &value, "fd", range, ">= 0 && <= 2147483647")
}

/// `value` when it is an integer number in `range`, which `text` describes.
pub(super) fn validate_integer_range<'js, T: TryFrom<i64>>(
    ctx: &Ctx<'js>,
    value: &Value<'js>,
    name: &str,
    range: std::ops::RangeInclusive<f64>,
    text: &str,
) -> rquickjs::Result<T> {
    let Some(number) = value.as_number() else {
        return Err(throw_type_error(
            ctx,
            "ERR_INVALID_ARG_TYPE",
            &format!(
                "The \"{name}\" {} must be of type number",
                argument_kind(name)
            ),
        ));
    };
    if !is_integer(number) {
        return Err(out_of_range(ctx, name, "an integer"));
    }
    if !range.contains(&number) {
        return Err(out_of_range(ctx, name, text));
    }
    let integer = Coerced::<i64>::from_js(ctx, value.clone())?.0;
    T::try_from(integer).map_err(|_| out_of_range(ctx, name, text))
}

/// How Node.js error messages name `name`: "property" for a dotted name such
/// as `options.offset`, "argument" otherwise.
pub(super) fn argument_kind(name: &str) -> &'static str {
    if name.contains('.') {
        "property"
    } else {
        "argument"
    }
}

pub(super) fn is_integer(number: f64) -> bool {
    number.is_finite() && number.fract() == 0.0
}

pub(super) fn out_of_range(ctx: &Ctx<'_>, name: &str, range: &str) -> rquickjs::Error {
    throw_range_error(
        ctx,
        "ERR_OUT_OF_RANGE",
        &format!("The value of \"{name}\" is out of range. It must be {range}"),
    )
}

pub(super) fn out_of_bounds(ctx: &Ctx<'_>, name: &str) -> rquickjs::Error {
    throw_range_error(
        ctx,
        "ERR_BUFFER_OUT_OF_BOUNDS",
        &format!("\"{name}\" is outside of buffer bounds"),
    )
}

/// `value` unless it is missing, `null`, or `undefined`.
pub(super) fn defined(value: Option<Value<'_>>) -> Option<Value<'_>> {
    value.filter(|value| !value.is_null() && !value.is_undefined())
}

pub(super) fn numeric_u32<'js>(ctx: &Ctx<'js>, value: Value<'js>) -> rquickjs::Result<u32> {
    let value = Coerced::<i64>::from_js(ctx, value)?.0;
    u32::try_from(value).map_err(|_| Exception::throw_range(ctx, "value is out of range"))
}

/// The argument at `index`, `undefined` when there is none.
pub(super) fn argument<'js>(ctx: &Ctx<'js>, args: &[Value<'js>], index: usize) -> Value<'js> {
    args.get(index)
        .cloned()
        .unwrap_or_else(|| Value::new_undefined(ctx.clone()))
}

/// `value[name]`, which throws for `null` and `undefined`. Of the primitives,
/// only a string has a property a read asks for: its `length`.
pub(super) fn property<'js>(
    ctx: &Ctx<'js>,
    value: &Value<'js>,
    name: &str,
) -> rquickjs::Result<Value<'js>> {
    if let Some(object) = value.as_object() {
        return object.get(name);
    }
    if value.is_null() || value.is_undefined() {
        let kind = if value.is_null() { "null" } else { "undefined" };
        return Err(Exception::throw_type(
            ctx,
            &format!("cannot read property '{name}' of {kind}"),
        ));
    }
    match value.as_string() {
        Some(string) if name == "length" => string.to_string()?.encode_utf16().count().into_js(ctx),
        _ => Ok(Value::new_undefined(ctx.clone())),
    }
}

/// Whether `value instanceof Number`.
pub(super) fn is_number_object<'js>(ctx: &Ctx<'js>, value: &Value<'js>) -> rquickjs::Result<bool> {
    let number: Value = ctx.globals().get("Number")?;
    Ok(value
        .as_object()
        .is_some_and(|object| object.is_instance_of(&number)))
}

pub(super) fn validate_mode<'js>(ctx: &Ctx<'js>, value: Value<'js>) -> rquickjs::Result<()> {
    if value.is_number() {
        let mode: Coerced<i64> = Coerced::from_js(ctx, value)?;
        if (0..=i64::from(u32::MAX)).contains(&*mode) {
            return Ok(());
        }
    } else if let Some(string) = value.as_string()
        && u32::from_str_radix(&string.to_string()?, 8).is_ok()
    {
        return Ok(());
    }
    Err(Exception::throw_type(ctx, "invalid file mode"))
}
