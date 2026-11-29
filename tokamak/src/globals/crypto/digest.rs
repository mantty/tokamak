use hmac::digest::DynDigest;
use hmac::{Hmac, KeyInit};
use md4::Md4;
use rquickjs::class::Trace;
use rquickjs::function::Opt;
use rquickjs::{ArrayBuffer, Class, Ctx, Exception, JsLifetime, TypedArray};
use tokamak_macros::host_function;

use super::common::{bytes, message_digest};
use super::hash::{DynHmac, MacState, Md5Sha1};

enum State {
    Hash(Box<dyn DynDigest>),
    Hmac(Box<dyn MacState>),
}

#[derive(Trace, JsLifetime)]
#[rquickjs::class]
pub(crate) struct DigestState {
    #[qjs(skip_trace)]
    state: Option<State>,
}

#[host_function]
pub(super) fn create<'js>(
    ctx: Ctx<'js>,
    algorithm: String,
    Opt(key): Opt<Option<TypedArray<'js, u8>>>,
) -> rquickjs::Result<Class<'js, DigestState>> {
    let key = key
        .as_ref()
        .and_then(Option::as_ref)
        .map(|key| {
            key.as_bytes()
                .ok_or_else(|| Exception::throw_type(&ctx, "Detached key"))
        })
        .transpose()?;
    let state = match (algorithm.as_str(), key) {
        ("MD4", Some(key)) => State::Hmac(Box::new(
            <Hmac<Md4> as KeyInit>::new_from_slice(key)
                .map_err(|error| Exception::throw_type(&ctx, &error.to_string()))?,
        )),
        ("MD4", None) => State::Hash(Box::new(Md4::default())),
        ("MD5-SHA1", Some(key)) => State::Hmac(Box::new(DynHmac::new(
            Box::new(Md5Sha1::default()),
            64,
            key,
        ))),
        ("MD5-SHA1", None) => State::Hash(Box::new(Md5Sha1::default())),
        (_, key) => {
            let hash = message_digest(&ctx, &algorithm)?;
            match key {
                Some(key) => State::Hmac(
                    hash.mac(key)
                        .map_err(|error| crate::errors::throw_message(&ctx, &error.to_string()))?,
                ),
                None => State::Hash(hash.hasher()),
            }
        }
    };
    Class::instance(ctx, DigestState { state: Some(state) })
}

#[tokamak_macros::js_methods]
#[rquickjs::methods]
impl DigestState {
    pub fn update(&mut self, input: TypedArray<'_, u8>) -> rquickjs::Result<()> {
        let ctx = input.ctx();
        let bytes = input
            .as_bytes()
            .ok_or_else(|| Exception::throw_type(ctx, "Detached digest input"))?;
        let state = self
            .state
            .as_mut()
            .ok_or_else(|| crate::errors::throw_message(ctx, "Digest already called"))?;
        match state {
            State::Hash(state) => state.update(bytes),
            State::Hmac(state) => state.update(bytes),
        }
        Ok(())
    }

    pub fn finish<'js>(&mut self, ctx: Ctx<'js>) -> rquickjs::Result<ArrayBuffer<'js>> {
        let state = self
            .state
            .take()
            .ok_or_else(|| crate::errors::throw_message(&ctx, "Digest already called"))?;
        let output = match state {
            State::Hash(state) => state.finalize().to_vec(),
            State::Hmac(state) => state.finalize(),
        };
        ArrayBuffer::new(ctx, output)
    }

    pub fn copy<'js>(&self, ctx: Ctx<'js>) -> rquickjs::Result<Class<'js, Self>> {
        let Some(State::Hash(state)) = &self.state else {
            return Err(Exception::throw_type(&ctx, "Cannot copy this digest"));
        };
        Class::instance(
            ctx,
            Self {
                state: Some(State::Hash(state.box_clone())),
            },
        )
    }
}

#[host_function]
pub(super) fn digest<'js>(
    ctx: Ctx<'js>,
    algorithm: String,
    input: TypedArray<'js, u8>,
) -> rquickjs::Result<ArrayBuffer<'js>> {
    let input = bytes(&ctx, input)?;
    let hash = message_digest(&ctx, &algorithm)?;
    ArrayBuffer::new_copy(ctx, hash.digest(&input))
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::globals::crypto::common::testutil::hex;
    use base64::Engine;

    #[test]
    fn hmac_accepts_an_empty_key() -> rquickjs::Result<()> {
        let runtime = rquickjs::Runtime::new()?;
        let context = rquickjs::Context::full(&runtime)?;
        context.with(|ctx| {
            let key = TypedArray::new(ctx.clone(), Vec::<u8>::new())?;
            let input = TypedArray::new(ctx.clone(), b"abc".to_vec())?;
            let state = create(ctx.clone(), "SHA-256".into(), Opt(Some(Some(key))))?;
            state.borrow_mut().update(input)?;
            let output = state.borrow_mut().finish(ctx.clone())?;
            let bytes = output
                .as_bytes()
                .ok_or_else(|| crate::errors::throw_message(&ctx, "detached ArrayBuffer"))?;
            // Pinned Workerd createHmac('sha256', '').update('abc').digest('base64').
            assert_eq!(
                base64::engine::general_purpose::STANDARD.encode(bytes),
                "/XrbFSwF74Dcz1Ch+kwF1aPsbalVdfwxKufF0JGDY1E="
            );
            Ok(())
        })
    }

    #[test]
    fn digest_treats_an_undefined_key_as_omitted() -> rquickjs::Result<()> {
        let runtime = rquickjs::Runtime::new()?;
        let context = rquickjs::Context::full(&runtime)?;
        context.with(|ctx| {
            let create = rquickjs::Function::new(ctx.clone(), create)?;
            let state: rquickjs::Class<DigestState> =
                create.call(("SHA-256", rquickjs::Undefined))?;
            let output = state.borrow_mut().finish(ctx.clone())?;
            assert_eq!(
                output.as_bytes(),
                Some(&*hex(
                    "e3b0c44298fc1c149afbf4c8996fb92427ae41e4649b934ca495991b7852b855"
                ))
            );
            Ok(())
        })
    }
}
