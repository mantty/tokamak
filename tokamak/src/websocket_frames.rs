//! WebSocket frames: parsing and writing them, the opening handshake's accept
//! key, close payloads, and queueing a frame's message for its reader.

use std::io;
use std::time::Duration;

use base64::{Engine, engine::general_purpose::STANDARD};
use flume::Sender;
use sha1::{Digest, Sha1};
use tokio::io::{AsyncWrite, AsyncWriteExt};

use crate::requests::websocket::{WebSocketInbound, WebSocketOutbound, WebSocketOutgoing};

const MAX_WEBSOCKET_BODY: usize = 16 * 1024 * 1024;

pub(crate) const WEBSOCKET_WRITE_TIMEOUT: Duration = Duration::from_secs(5);

pub(crate) struct WebSocketFrame {
    pub(crate) final_frame: bool,
    pub(crate) opcode: u8,
    pub(crate) payload: Vec<u8>,
}

/// A final frame carrying `payload`, masked with a random key when `mask`.
pub(crate) fn encode_websocket_frame(
    opcode: u8,
    payload: &[u8],
    mask: bool,
) -> io::Result<Vec<u8>> {
    if payload.len() > MAX_WEBSOCKET_BODY {
        return Err(invalid_data("WebSocket frame is too large"));
    }
    if opcode >= 0x8 && (payload.len() > 125 || opcode & 0x40 != 0) {
        return Err(invalid_data("WebSocket control frame is invalid"));
    }
    let mask_bit = if mask { 0x80 } else { 0 };
    let mut frame = vec![0x80 | opcode];
    match (u8::try_from(payload.len()), u16::try_from(payload.len())) {
        (Ok(length @ 0..=125), _) => frame.push(mask_bit | length),
        (_, Ok(length)) => {
            frame.push(mask_bit | 0x7e);
            frame.extend_from_slice(&length.to_be_bytes());
        }
        _ => {
            frame.push(mask_bit | 0x7f);
            frame.extend_from_slice(&(payload.len() as u64).to_be_bytes());
        }
    }
    if !mask {
        frame.extend_from_slice(payload);
        return Ok(frame);
    }
    let mut key = [0; 4];
    getrandom::fill(&mut key)
        .map_err(|error| io::Error::other(format!("WebSocket mask failed: {error}")))?;
    frame.extend_from_slice(&key);
    let start = frame.len();
    frame.extend_from_slice(payload);
    apply_mask(&mut frame[start..], &key);
    Ok(frame)
}

/// Writes a masked frame, as a client sends one, to `writer`.
pub(crate) async fn write_frame(
    writer: &mut (impl AsyncWrite + Unpin),
    opcode: u8,
    payload: &[u8],
) -> io::Result<()> {
    let frame = encode_websocket_frame(opcode, payload, true)?;
    tokio::time::timeout(WEBSOCKET_WRITE_TIMEOUT, async {
        writer.write_all(&frame).await?;
        writer.flush().await
    })
    .await
    .map_err(|_| io::Error::new(io::ErrorKind::TimedOut, "WebSocket write timed out"))?
}

/// Removes the first complete frame from `buffer`, failing when its masking
/// is not `expect_mask` or it breaks the protocol.
pub(crate) fn parse_websocket_frame(
    buffer: &mut Vec<u8>,
    expect_mask: bool,
) -> io::Result<Option<WebSocketFrame>> {
    if buffer.len() > MAX_WEBSOCKET_BODY + 14 {
        return Err(invalid_data("WebSocket frame is too large"));
    }
    let Some(header) = parse_websocket_header(buffer, expect_mask)? else {
        return Ok(None);
    };
    if buffer.len() < header.frame_length {
        return Ok(None);
    }
    let mut payload = buffer[header.payload_offset..header.frame_length].to_vec();
    if let Some(offset) = header.mask_offset {
        apply_mask(&mut payload, &buffer[offset..offset + 4]);
    }
    buffer.drain(..header.frame_length);
    Ok(Some(WebSocketFrame {
        final_frame: header.final_frame,
        opcode: header.opcode,
        payload,
    }))
}

/// XORs `payload` with the repeating `key`.
fn apply_mask(payload: &mut [u8], key: &[u8]) {
    for (index, byte) in payload.iter_mut().enumerate() {
        *byte ^= key[index % key.len()];
    }
}

struct WebSocketHeader {
    final_frame: bool,
    opcode: u8,
    payload_offset: usize,
    frame_length: usize,
    mask_offset: Option<usize>,
}

fn parse_websocket_header(buffer: &[u8], expect_mask: bool) -> io::Result<Option<WebSocketHeader>> {
    if buffer.len() < 2 {
        return Ok(None);
    }
    let first = buffer[0];
    let second = buffer[1];
    if first & 0x70 != 0 {
        return Err(invalid_data("WebSocket reserved bits are unsupported"));
    }
    let masked = second & 0x80 != 0;
    if masked != expect_mask {
        let message = if expect_mask {
            "client WebSocket frames must be masked"
        } else {
            "server WebSocket frames must not be masked"
        };
        return Err(invalid_data(message));
    }
    let mut offset = 2;
    let length = match second & 0x7f {
        length @ 0..=125 => usize::from(length),
        126 => {
            let Some(bytes) = buffer[offset..].first_chunk::<2>() else {
                return Ok(None);
            };
            let length = u16::from_be_bytes(*bytes);
            offset += 2;
            usize::from(length)
        }
        127 => {
            let Some(bytes) = buffer[offset..].first_chunk::<8>() else {
                return Ok(None);
            };
            let length = u64::from_be_bytes(*bytes);
            offset += 8;
            usize::try_from(length).map_err(|_| invalid_data("WebSocket frame is too large"))?
        }
        _ => unreachable!(),
    };
    if length > MAX_WEBSOCKET_BODY {
        return Err(invalid_data("WebSocket frame is too large"));
    }
    let opcode = first & 0x0f;
    let final_frame = first & 0x80 != 0;
    if opcode >= 0x8 && (!final_frame || length > 125) {
        return Err(invalid_data("WebSocket control frame is invalid"));
    }
    let mask_offset = masked.then_some(offset);
    if masked {
        offset += 4;
    }
    let frame_length = offset
        .checked_add(length)
        .ok_or_else(|| invalid_data("WebSocket frame is too large"))?;
    Ok(Some(WebSocketHeader {
        final_frame,
        opcode,
        payload_offset: offset,
        frame_length,
        mask_offset,
    }))
}

/// Where a session delivers each whole message, which it drops once the
/// other end has gone.
pub(crate) trait WebSocketSink {
    fn deliver(&self, binary: bool, payload: Vec<u8>);
}

impl WebSocketSink for Sender<WebSocketInbound> {
    fn deliver(&self, binary: bool, payload: Vec<u8>) {
        let _ = self.send(WebSocketInbound::Message { binary, payload });
    }
}

impl WebSocketSink for WebSocketOutgoing {
    fn deliver(&self, binary: bool, payload: Vec<u8>) {
        self.send(WebSocketOutbound::Message { binary, payload });
    }
}

pub(crate) fn queue_websocket_message(
    sink: &impl WebSocketSink,
    fragmented: &mut Option<(u8, Vec<u8>)>,
    final_frame: bool,
    opcode: u8,
    payload: Vec<u8>,
) -> io::Result<()> {
    let (message_opcode, payload) = match opcode {
        0x0 => {
            let Some((initial_opcode, mut message)) = fragmented.take() else {
                return Err(invalid_data("WebSocket continuation has no initial frame"));
            };
            if message.len().saturating_add(payload.len()) > MAX_WEBSOCKET_BODY {
                return Err(invalid_data("WebSocket message is too large"));
            }
            message.extend_from_slice(&payload);
            (initial_opcode, message)
        }
        0x1 | 0x2 => {
            if fragmented.is_some() {
                return Err(invalid_data(
                    "WebSocket message starts before the previous message ended",
                ));
            }
            (opcode, payload)
        }
        _ => return Err(invalid_data("invalid WebSocket opcode")),
    };
    if final_frame {
        sink.deliver(message_opcode == 0x2, payload);
    } else {
        *fragmented = Some((message_opcode, payload));
    }
    Ok(())
}

pub(crate) fn websocket_close(payload: &[u8]) -> io::Result<(u16, String)> {
    if payload.is_empty() {
        return Ok((1000, String::new()));
    }
    let Some((code, reason)) = payload.split_first_chunk() else {
        return Err(invalid_data("WebSocket close payload is invalid"));
    };
    let code = u16::from_be_bytes(*code);
    if !valid_websocket_close_code(code) {
        return Err(invalid_data("WebSocket close code is invalid"));
    }
    let reason = std::str::from_utf8(reason)
        .map_err(|_| invalid_data("WebSocket close reason is invalid"))?
        .to_owned();
    Ok((code, reason))
}

fn valid_websocket_close_code(code: u16) -> bool {
    matches!(code, 1000..=1003 | 1007..=1014 | 3000..=4999)
}

pub(crate) fn websocket_close_payload(code: u16, reason: &str) -> io::Result<Vec<u8>> {
    if !valid_websocket_close_code(code) {
        return Err(invalid_data("WebSocket close code is invalid"));
    }
    if reason.len() > 123 {
        return Err(invalid_data("WebSocket close reason is too long"));
    }
    let mut payload = Vec::with_capacity(2 + reason.len());
    payload.extend_from_slice(&code.to_be_bytes());
    payload.extend_from_slice(reason.as_bytes());
    Ok(payload)
}

pub(crate) fn websocket_accept(key: &str) -> String {
    let digest = Sha1::digest(format!("{key}258EAFA5-E914-47DA-95CA-C5AB0DC85B11").as_bytes());
    STANDARD.encode(digest)
}

/// A protocol violation described by `message`.
pub(crate) fn invalid_data(message: &str) -> io::Error {
    io::Error::new(io::ErrorKind::InvalidData, message)
}

#[cfg(test)]
mod tests {
    #[tokio::test]
    async fn bounds_writes_to_a_peer_that_stops_reading() -> Result<(), Box<dyn std::error::Error>>
    {
        let (mut writer, _peer) = tokio::io::duplex(1);
        let result = tokio::time::timeout(
            super::WEBSOCKET_WRITE_TIMEOUT + std::time::Duration::from_secs(1),
            super::write_frame(&mut writer, 0x2, b"payload"),
        )
        .await?;
        assert_eq!(
            result.err().ok_or("the blocked write succeeded")?.kind(),
            std::io::ErrorKind::TimedOut
        );
        Ok(())
    }
}
