//! Sending the Worker's response to the request's client.

use std::io;

use flume::Sender;
use rquickjs::{Ctx, Function, Object};
use tokio_util::sync::CancellationToken;

use super::failure::{finish_promise, global, js_error, js_exception, property, receiver_closed};
use super::invocation;
use super::response::{BodyReader, JsResponse, JsResponseBody};
use super::websocket::websocket_loop;
use crate::compression::http::ResponseEncoder;
use crate::request_model::handler::JobResponse;
use crate::request_model::http::{BodyChunk, HttpResponse, response_stream};
use crate::request_model::websocket::WebSocketJob;
use crate::worker::quickjs::Error;

/// Sends the Worker's `response` to `response_sender` and, when the response
/// upgrades a WebSocket request's connection, serves `websocket`.
pub(super) async fn deliver_response<'js>(
    ctx: &Ctx<'js>,
    response: JsResponse<'js>,
    response_sender: &Sender<JobResponse>,
    websocket: Option<WebSocketJob>,
    owner: &invocation::Invocation,
    stopped: &CancellationToken,
) -> Result<(), Error> {
    if response.status == 101
        && let (Some(native), Some(websocket)) = (&response.web_socket, websocket)
    {
        response_sender
            .send_async(JobResponse::WebSocket)
            .await
            .map_err(|_| receiver_closed("WebSocket response receiver closed"))?;
        return websocket_loop(ctx, native, &websocket, stopped).await;
    }
    send_worker_response(ctx, response, response_sender, owner).await
}

async fn send_worker_response<'js>(
    ctx: &Ctx<'js>,
    response: JsResponse<'js>,
    response_sender: &Sender<JobResponse>,
    owner: &invocation::Invocation,
) -> Result<(), Error> {
    let JsResponse {
        status,
        status_text,
        headers,
        mut encoder,
        body,
        ..
    } = response;
    if encoder.is_none()
        && let JsResponseBody::Buffered(body) = body
    {
        let mut response = HttpResponse::buffered(status, headers, body);
        response.status_text = status_text;
        let _ = response_sender
            .send_async(JobResponse::Http(response))
            .await;
        return Ok(());
    }
    let (sender, cancelled, output) = response_stream();
    let _ = response_sender
        .send_async(JobResponse::Http(HttpResponse {
            status,
            status_text,
            headers,
            body: output,
        }))
        .await;
    let result = match body {
        JsResponseBody::Buffered(bytes) => {
            send_response_chunk(&bytes, true, &mut encoder, &sender).await
        }
        JsResponseBody::Stream(reader) => {
            let result =
                pump_response_stream(ctx, &reader, &mut encoder, &sender, &cancelled).await;
            if cancelled.is_cancelled() || result.is_err() {
                owner.background_deadline();
                cancel_response_stream(ctx, &reader)?;
            }
            result
        }
    };
    if let Err(error) = result {
        let _ = sender.send_async(Err(error.to_string())).await;
    }
    Ok(())
}

pub(super) async fn pump_response_stream<'js>(
    ctx: &Ctx<'js>,
    reader: &BodyReader<'js>,
    encoder: &mut Option<ResponseEncoder>,
    sender: &Sender<BodyChunk>,
    cancelled: &CancellationToken,
) -> Result<(), Error> {
    loop {
        if cancelled.is_cancelled() {
            return Ok(());
        }
        let pending = reader
            .read
            .call(())
            .map_err(|error| js_error("response stream read", error))?;
        let chunk = tokio::select! {
            chunk = finish_promise(ctx, pending, "response stream read") => chunk?,
            () = cancelled.cancelled() => {
                return Ok(());
            }
        };
        let Some(chunk) = chunk else {
            return send_response_chunk(&[], true, encoder, sender).await;
        };
        let Some(bytes) = chunk.as_bytes() else {
            return Err(Error::Engine(
                "response stream chunk was detached".to_owned(),
            ));
        };
        send_response_chunk(bytes, false, encoder, sender).await?;
    }
}

pub(super) async fn send_response_chunk(
    mut bytes: &[u8],
    finish: bool,
    encoder: &mut Option<ResponseEncoder>,
    sender: &Sender<BodyChunk>,
) -> Result<(), Error> {
    loop {
        let (consumed, output, drained) = match encoder {
            Some(encoder) => encoder.step(bytes, finish)?,
            None => (bytes.len(), bytes.to_vec(), true),
        };
        if !output.is_empty() {
            sender
                .send_async(Ok(output))
                .await
                .map_err(|_| io::Error::other("HTTP response receiver closed"))?;
        }
        bytes = &bytes[consumed..];
        if drained {
            return Ok(());
        }
    }
}

pub(super) fn cancel_response_stream<'js>(
    ctx: &Ctx<'js>,
    reader: &BodyReader<'js>,
) -> Result<(), Error> {
    let pending = reader
        .cancel
        .call(())
        .map_err(|error| js_exception(ctx, "response stream cancel", error))?;
    let context: Object = global(ctx, "__tokamak_context")?;
    property::<Function>(&context, "waitUntil")?
        .call((pending,))
        .map_err(|error| js_exception(ctx, "response stream cleanup", error))
}
