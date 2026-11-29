//! `Error` and `DOMException` objects created from Rust.

use rquickjs::object::Property;
use rquickjs::{Constructor, Ctx, Exception, JsLifetime, Object};
use tokamak_macros::host_function;

/// A new `Error` whose `message`, as `new Error(message)` gives it, is not
/// enumerable.
#[expect(
    clippy::disallowed_methods,
    reason = "the one use, which makes `message` not enumerable"
)]
pub(crate) fn new_error<'js>(ctx: &Ctx<'js>, message: &str) -> rquickjs::Result<Exception<'js>> {
    // `from_message` sets `message` as an enumerable property.
    let exception = Exception::from_message(ctx.clone(), message)?;
    let object = exception.as_object();
    object.remove("message")?;
    object.prop("message", Property::from(message).writable().configurable())?;
    Ok(exception)
}

/// Throws `new_error(message)`.
pub(crate) fn throw_message(ctx: &Ctx<'_>, message: &str) -> rquickjs::Error {
    match new_error(ctx, message) {
        Ok(exception) => exception.throw(),
        Err(error) => error,
    }
}

/// The `DOMException` class native errors are created with, registered by the
/// module that defines it. A runtime has one context, so one class.
#[derive(JsLifetime)]
struct DomException<'js>(Constructor<'js>);

#[host_function]
#[allow(clippy::needless_pass_by_value)] // Native function arguments are owned by rquickjs.
pub(crate) fn register_dom_exception<'js>(
    ctx: Ctx<'js>,
    constructor: Constructor<'js>,
) -> rquickjs::Result<()> {
    ctx.store_userdata(DomException(constructor))
        .map(drop)
        .map_err(|_| Exception::throw_internal(&ctx, "DOMException could not be registered"))
}

/// A `DOMException` named `name`, thrown in `ctx`.
pub(crate) fn throw_dom_exception(ctx: &Ctx<'_>, name: &str, message: &str) -> rquickjs::Error {
    let Some(constructor) = ctx.userdata::<DomException<'_>>() else {
        return Exception::throw_internal(ctx, &format!("{name}: {message}"));
    };
    match constructor.0.construct::<_, Object>((message, name)) {
        Ok(exception) => ctx.throw(exception.into()),
        Err(error) => error,
    }
}

/// The value unless the engine produced an exception.
pub(crate) fn checked(value: rquickjs::Value<'_>) -> rquickjs::Result<rquickjs::Value<'_>> {
    if value.is_exception() {
        Err(rquickjs::Error::Exception)
    } else {
        Ok(value)
    }
}

#[cfg(test)]
mod tests {
    use rquickjs::{Context, Object, Runtime};

    #[test]
    fn creates_errors_as_javascript_does() -> Result<(), Box<dyn std::error::Error>> {
        let runtime = Runtime::new()?;
        let context = Context::full(&runtime)?;
        context.with(|ctx| -> Result<(), Box<dyn std::error::Error>> {
            let _thrown = super::throw_message(&ctx, "failed");
            ctx.globals().set("thrown", ctx.catch())?;
            let described: Object = ctx.eval(
                r#"({
                  native: Object.getOwnPropertyDescriptor(thrown, "message"),
                  script: Object.getOwnPropertyDescriptor(new Error("failed"), "message"),
                  error: thrown instanceof Error,
                })"#,
            )?;
            let json = ctx.json_stringify(described)?.ok_or("no JSON")?.to_string()?;
            assert_eq!(
                json,
                r#"{"native":{"value":"failed","writable":true,"enumerable":false,"configurable":true},"script":{"value":"failed","writable":true,"enumerable":false,"configurable":true},"error":true}"#
            );
            Ok(())
        })
    }
}
