//! Minimal, zero-dependency RFC 6455 WebSocket server framing + SHA-1 + Base64.

use std::io::{self, Read, Write};
use std::net::TcpStream;

const WS_GUID: &str = "258EAFA5-E914-47DA-95CA-C5AB0DC85B11";
/// Maximum incoming WebSocket message size (512 KiB: covers 256 KiB PCM audio_chunk base64).
pub const MAX_WS_MESSAGE_BYTES: usize = 512 * 1024;
const MAX_HTTP_HEADER_BYTES: usize = 16 * 1024;

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum WsFrame {
    Text(String),
    Binary(Vec<u8>),
    Ping(Vec<u8>),
    Pong(Vec<u8>),
    Close,
}

/// Pure-Rust SHA-1 (RFC 3174) used strictly for RFC 6455 `Sec-WebSocket-Accept`.
pub fn sha1(data: &[u8]) -> [u8; 20] {
    let mut h: [u32; 5] = [0x67452301, 0xEFCDAB89, 0x98BADCFE, 0x10325476, 0xC3D2E1F0];
    let bit_len = (data.len() as u64) * 8;
    let mut msg = data.to_vec();
    msg.push(0x80);
    while (msg.len() % 64) != 56 {
        msg.push(0);
    }
    msg.extend_from_slice(&bit_len.to_be_bytes());

    let mut w = [0u32; 80];
    for chunk in msg.chunks_exact(64) {
        for i in 0..16 {
            w[i] = u32::from_be_bytes([
                chunk[i * 4],
                chunk[i * 4 + 1],
                chunk[i * 4 + 2],
                chunk[i * 4 + 3],
            ]);
        }
        for i in 16..80 {
            w[i] = (w[i - 3] ^ w[i - 8] ^ w[i - 14] ^ w[i - 16]).rotate_left(1);
        }
        let [mut a, mut b, mut c, mut d, mut e] = h;
        for (i, &wi) in w.iter().enumerate() {
            let (f, k) = match i {
                0..=19 => ((b & c) | ((!b) & d), 0x5A827999u32),
                20..=39 => (b ^ c ^ d, 0x6ED9EBA1u32),
                40..=59 => ((b & c) | (b & d) | (c & d), 0x8F1BBCDCu32),
                _ => (b ^ c ^ d, 0xCA62C1D6u32),
            };
            let temp = a
                .rotate_left(5)
                .wrapping_add(f)
                .wrapping_add(e)
                .wrapping_add(k)
                .wrapping_add(wi);
            e = d;
            d = c;
            c = b.rotate_left(30);
            b = a;
            a = temp;
        }
        h[0] = h[0].wrapping_add(a);
        h[1] = h[1].wrapping_add(b);
        h[2] = h[2].wrapping_add(c);
        h[3] = h[3].wrapping_add(d);
        h[4] = h[4].wrapping_add(e);
    }

    let mut out = [0u8; 20];
    for (i, word) in h.iter().enumerate() {
        out[i * 4..i * 4 + 4].copy_from_slice(&word.to_be_bytes());
    }
    out
}

pub fn base64_encode(bytes: &[u8]) -> String {
    const TABLE: &[u8; 64] = b"ABCDEFGHIJKLMNOPQRSTUVWXYZabcdefghijklmnopqrstuvwxyz0123456789+/";
    let mut out = String::with_capacity(bytes.len().div_ceil(3) * 4);
    for chunk in bytes.chunks(3) {
        let b0 = u32::from(chunk[0]);
        let b1 = if chunk.len() > 1 { u32::from(chunk[1]) } else { 0 };
        let b2 = if chunk.len() > 2 { u32::from(chunk[2]) } else { 0 };
        let triple = (b0 << 16) | (b1 << 8) | b2;
        out.push(TABLE[((triple >> 18) & 0x3F) as usize] as char);
        out.push(TABLE[((triple >> 12) & 0x3F) as usize] as char);
        out.push(if chunk.len() > 1 {
            TABLE[((triple >> 6) & 0x3F) as usize] as char
        } else {
            '='
        });
        out.push(if chunk.len() > 2 {
            TABLE[(triple & 0x3F) as usize] as char
        } else {
            '='
        });
    }
    out
}

pub fn base64_decode(input: &str) -> Result<Vec<u8>, String> {
    let val = |b: u8| -> Option<u8> {
        match b {
            b'A'..=b'Z' => Some(b - b'A'),
            b'a'..=b'z' => Some(b - b'a' + 26),
            b'0'..=b'9' => Some(b - b'0' + 52),
            b'+' => Some(62),
            b'/' => Some(63),
            _ => None,
        }
    };
    let clean: Vec<u8> = input
        .bytes()
        .filter(|b| !b.is_ascii_whitespace())
        .collect();
    if clean.is_empty() {
        return Ok(Vec::new());
    }
    if clean.len() % 4 != 0 {
        return Err("base64 长度无效".to_string());
    }
    let mut out = Vec::with_capacity((clean.len() / 4) * 3);
    for (ci, chunk) in clean.chunks_exact(4).enumerate() {
        let is_last = ci + 1 == clean.len() / 4;
        let a = val(chunk[0]).ok_or_else(|| "base64 字符无效".to_string())?;
        let b = val(chunk[1]).ok_or_else(|| "base64 字符无效".to_string())?;
        out.push((a << 2) | (b >> 4));
        if chunk[2] == b'=' {
            if !is_last || chunk[3] != b'=' {
                return Err("base64 填充无效".to_string());
            }
            break;
        }
        let c = val(chunk[2]).ok_or_else(|| "base64 字符无效".to_string())?;
        out.push((b << 4) | (c >> 2));
        if chunk[3] == b'=' {
            if !is_last {
                return Err("base64 填充无效".to_string());
            }
            break;
        }
        let d = val(chunk[3]).ok_or_else(|| "base64 字符无效".to_string())?;
        out.push((c << 6) | d);
    }
    Ok(out)
}

pub fn compute_accept_key(sec_websocket_key: &str) -> String {
    let combined = format!("{}{WS_GUID}", sec_websocket_key.trim());
    base64_encode(&sha1(combined.as_bytes()))
}

const HANDSHAKE_DEADLINE: std::time::Duration = std::time::Duration::from_secs(5);

/// Complete an RFC 6455 server-side HTTP Upgrade handshake on `stream` within a strict total
/// wall-clock deadline (Audit P1-7: blocks slow-loris trickle attacks from holding handler slots).
pub fn accept_websocket(stream: &mut TcpStream) -> io::Result<()> {
    accept_websocket_with_deadline(stream, HANDSHAKE_DEADLINE)
}

pub fn accept_websocket_with_deadline(
    stream: &mut TcpStream,
    total_timeout: std::time::Duration,
) -> io::Result<()> {
    let deadline = std::time::Instant::now() + total_timeout;
    let mut buf = Vec::with_capacity(1024);
    let mut byte = [0u8; 1];
    while buf.len() < MAX_HTTP_HEADER_BYTES {
        let now = std::time::Instant::now();
        if now >= deadline {
            return Err(io::Error::new(
                io::ErrorKind::TimedOut,
                "WebSocket handshake deadline exceeded",
            ));
        }
        let rem = deadline.saturating_duration_since(now);
        let _ = stream.set_read_timeout(Some(rem.max(std::time::Duration::from_millis(10))));
        let n = match stream.read(&mut byte) {
            Ok(n) => n,
            Err(e) if e.kind() == io::ErrorKind::Interrupted => continue,
            Err(e) => return Err(e),
        };
        if n == 0 {
            return Err(io::Error::new(
                io::ErrorKind::UnexpectedEof,
                "EOF during WebSocket handshake",
            ));
        }
        buf.push(byte[0]);
        if buf.ends_with(b"\r\n\r\n") {
            break;
        }
    }
    if !buf.ends_with(b"\r\n\r\n") {
        let _ = stream.write_all(b"HTTP/1.1 400 Bad Request\r\nConnection: close\r\n\r\n");
        return Err(io::Error::new(
            io::ErrorKind::InvalidData,
            "HTTP headers too large or malformed",
        ));
    }

    let req = String::from_utf8_lossy(&buf);
    let mut ws_key: Option<String> = None;
    let mut has_upgrade = false;
    for line in req.lines().skip(1) {
        if let Some((name, value)) = line.split_once(':') {
            let k = name.trim().to_ascii_lowercase();
            let v = value.trim();
            if k == "sec-websocket-key" && !v.is_empty() {
                ws_key = Some(v.to_string());
            } else if k == "upgrade" && v.eq_ignore_ascii_case("websocket") {
                has_upgrade = true;
            }
        }
    }

    let Some(key) = ws_key.filter(|_| has_upgrade) else {
        let _ = stream.write_all(
            b"HTTP/1.1 400 Bad Request\r\nContent-Type: text/plain\r\nConnection: close\r\n\r\nWebSocket upgrade required",
        );
        return Err(io::Error::new(
            io::ErrorKind::InvalidData,
            "Missing WebSocket upgrade headers",
        ));
    };

    let accept = compute_accept_key(&key);
    let resp = format!(
        "HTTP/1.1 101 Switching Protocols\r\n\
         Upgrade: websocket\r\n\
         Connection: Upgrade\r\n\
         Sec-WebSocket-Accept: {accept}\r\n\r\n"
    );
    stream.write_all(resp.as_bytes())?;
    stream.flush()?;
    Ok(())
}

/// Once a frame has started, a short socket read timeout must not abandon it half-read: the bytes
/// already consumed would be lost and every later frame misparsed. Keep waiting (bounded by
/// `MID_FRAME_DEADLINE`) instead of surfacing `WouldBlock`/`TimedOut` to the caller.
const MID_FRAME_DEADLINE: std::time::Duration = std::time::Duration::from_secs(10);

fn read_exact_or_timeout<R: Read>(reader: &mut R, buf: &mut [u8]) -> io::Result<()> {
    let mut filled = 0usize;
    let started = std::time::Instant::now();
    while filled < buf.len() {
        match reader.read(&mut buf[filled..]) {
            Ok(0) => {
                return Err(io::Error::new(
                    io::ErrorKind::UnexpectedEof,
                    "connection closed",
                ));
            }
            Ok(n) => filled += n,
            Err(e) if e.kind() == io::ErrorKind::Interrupted => continue,
            Err(e)
                if matches!(e.kind(), io::ErrorKind::WouldBlock | io::ErrorKind::TimedOut)
                    && started.elapsed() < MID_FRAME_DEADLINE =>
            {
                continue;
            }
            Err(e) if matches!(e.kind(), io::ErrorKind::WouldBlock | io::ErrorKind::TimedOut) => {
                return Err(io::Error::new(
                    io::ErrorKind::InvalidData,
                    "WebSocket frame stalled mid-way",
                ));
            }
            Err(e) => return Err(e),
        }
    }
    Ok(())
}

/// Persistent reassembly buffer for fragmented WebSocket messages so interleaved
/// control frames (Ping / Pong, RFC 6455 §5.4) or idle poll timeouts never discard
/// already-received fragments.
#[derive(Debug, Default)]
pub struct WsFragmentState {
    opcode: Option<u8>,
    payload: Vec<u8>,
}

/// Read one complete WebSocket message (reassembling fragmented frames if needed).
/// Returns `WouldBlock`/`TimedOut` cleanly when the socket read timeout fires before the first byte.
pub fn read_ws_frame<R: Read>(reader: &mut R) -> io::Result<WsFrame> {
    let mut state = WsFragmentState::default();
    read_ws_frame_with_state(reader, &mut state)
}

/// Stateful variant of [`read_ws_frame`] preserving fragmented message state across
/// interleaved control frames (Ping/Pong) and socket read poll timeouts.
pub fn read_ws_frame_with_state<R: Read>(
    reader: &mut R,
    state: &mut WsFragmentState,
) -> io::Result<WsFrame> {
    read_ws_frame_with_limit(reader, state, MAX_WS_MESSAGE_BYTES)
}

/// Same as [`read_ws_frame_with_state`] with an explicit per-message byte cap (used to enforce a
/// tighter limit prior to authentication).
pub fn read_ws_frame_with_limit<R: Read>(
    reader: &mut R,
    state: &mut WsFragmentState,
    max_message_bytes: usize,
) -> io::Result<WsFrame> {
    let max_bytes = max_message_bytes.min(MAX_WS_MESSAGE_BYTES);
    loop {
        let mut header = [0u8; 2];
        // Wait for the first byte (may time out cleanly if idle); once started, finish the frame.
        match reader.read(&mut header[..1]) {
            Ok(0) => return Ok(WsFrame::Close),
            Ok(_) => {}
            Err(e) if e.kind() == io::ErrorKind::Interrupted => continue,
            Err(e) => return Err(e),
        }
        read_exact_or_timeout(reader, &mut header[1..2])?;

        let fin = (header[0] & 0x80) != 0;
        let opcode = header[0] & 0x0F;
        let masked = (header[1] & 0x80) != 0;
        let len7 = header[1] & 0x7F;

        let payload_len: usize = match len7 {
            0..=125 => usize::from(len7),
            126 => {
                let mut ext = [0u8; 2];
                read_exact_or_timeout(reader, &mut ext)?;
                usize::from(u16::from_be_bytes(ext))
            }
            _ => {
                let mut ext = [0u8; 8];
                read_exact_or_timeout(reader, &mut ext)?;
                let len64 = u64::from_be_bytes(ext);
                if len64 > max_bytes as u64 {
                    return Err(io::Error::new(
                        io::ErrorKind::InvalidData,
                        "WebSocket frame too large",
                    ));
                }
                len64 as usize
            }
        };

        let is_control = matches!(opcode, 0x8 | 0x9 | 0xA);
        if is_control && (!fin || payload_len > 125) {
            return Err(io::Error::new(
                io::ErrorKind::InvalidData,
                "invalid WebSocket control frame",
            ));
        }
        if payload_len > max_bytes || (!is_control && state.payload.len() + payload_len > max_bytes) {
            return Err(io::Error::new(
                io::ErrorKind::InvalidData,
                "WebSocket message exceeds maximum size",
            ));
        }

        if payload_len > MAX_WS_MESSAGE_BYTES
            || (!is_control
                && state.payload.len().saturating_add(payload_len) > MAX_WS_MESSAGE_BYTES)
        {
            return Err(io::Error::new(
                io::ErrorKind::InvalidData,
                "WebSocket message exceeds maximum size",
            ));
        }

        let mask_key = if masked {
            let mut m = [0u8; 4];
            read_exact_or_timeout(reader, &mut m)?;
            Some(m)
        } else {
            None
        };

        let mut payload = vec![0u8; payload_len];
        if payload_len > 0 {
            read_exact_or_timeout(reader, &mut payload)?;
            if let Some(mask) = mask_key {
                for (i, b) in payload.iter_mut().enumerate() {
                    *b ^= mask[i & 3];
                }
            }
        }

        // Control frames may be interleaved inside fragmented messages (RFC 6455 §5.4);
        // keep `state` intact so the following continuation frame still completes the message.
        match opcode {
            0x8 => return Ok(WsFrame::Close),
            0x9 => return Ok(WsFrame::Ping(payload)),
            0xA => return Ok(WsFrame::Pong(payload)),
            0x1 | 0x2 => {
                if state.opcode.is_some() {
                    return Err(io::Error::new(
                        io::ErrorKind::InvalidData,
                        "unexpected data frame while reassembling",
                    ));
                }
                if fin {
                    return if opcode == 0x1 {
                        String::from_utf8(payload)
                            .map(WsFrame::Text)
                            .map_err(|_| io::Error::new(io::ErrorKind::InvalidData, "invalid UTF-8"))
                    } else {
                        Ok(WsFrame::Binary(payload))
                    };
                }
                state.opcode = Some(opcode);
                state.payload = payload;
            }
            0x0 => {
                let Some(orig_op) = state.opcode else {
                    return Err(io::Error::new(
                        io::ErrorKind::InvalidData,
                        "unexpected continuation frame",
                    ));
                };
                state.payload.extend_from_slice(&payload);
                if fin {
                    state.opcode = None;
                    let completed = std::mem::take(&mut state.payload);
                    return if orig_op == 0x1 {
                        String::from_utf8(completed)
                            .map(WsFrame::Text)
                            .map_err(|_| io::Error::new(io::ErrorKind::InvalidData, "invalid UTF-8"))
                    } else {
                        Ok(WsFrame::Binary(completed))
                    };
                }
            }
            _ => {
                return Err(io::Error::new(
                    io::ErrorKind::InvalidData,
                    format!("unsupported WebSocket opcode {opcode}"),
                ));
            }
        }
    }
}

pub fn write_ws_frame<W: Write>(writer: &mut W, opcode: u8, payload: &[u8]) -> io::Result<()> {
    let mut header = Vec::with_capacity(10);
    header.push(0x80 | (opcode & 0x0F));
    let len = payload.len();
    if len <= 125 {
        header.push(len as u8);
    } else if len <= u16::MAX as usize {
        header.push(126);
        header.extend_from_slice(&(len as u16).to_be_bytes());
    } else {
        header.push(127);
        header.extend_from_slice(&(len as u64).to_be_bytes());
    }
    writer.write_all(&header)?;
    if !payload.is_empty() {
        writer.write_all(payload)?;
    }
    writer.flush()
}

pub fn send_ws_text<W: Write>(writer: &mut W, text: &str) -> io::Result<()> {
    write_ws_frame(writer, 0x1, text.as_bytes())
}

pub fn send_ws_ping<W: Write>(writer: &mut W, payload: &[u8]) -> io::Result<()> {
    write_ws_frame(writer, 0x9, payload)
}

pub fn send_ws_pong<W: Write>(writer: &mut W, payload: &[u8]) -> io::Result<()> {
    write_ws_frame(writer, 0xA, payload)
}

pub fn send_ws_close<W: Write>(writer: &mut W) -> io::Result<()> {
    write_ws_frame(writer, 0x8, &[])
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn rfc6455_accept_key_matches_spec_vector() {
        assert_eq!(
            compute_accept_key("dGhlIHNhbXBsZSBub25jZQ=="),
            "s3pPLMBiTxaQ9kYGzzhZRbK+xOo="
        );
    }

    #[test]
    fn base64_round_trips_pcm_bytes() {
        let sample: Vec<u8> = (0..=255).collect();
        let encoded = base64_encode(&sample);
        let decoded = base64_decode(&encoded).unwrap();
        assert_eq!(decoded, sample);
    }

    #[test]
    fn reads_masked_and_fragmented_text_frames() {
        let mask = [0x37u8, 0xFA, 0x21, 0x3D];
        let part1 = b"{\"v\":2,";
        let part2 = b"\"type\":\"ping\"}";
        let mut wire = Vec::new();
        // Frame 1: FIN=0, opcode=1 (text), MASK=1
        wire.push(0x01);
        wire.push(0x80 | part1.len() as u8);
        wire.extend_from_slice(&mask);
        for (i, b) in part1.iter().enumerate() {
            wire.push(b ^ mask[i & 3]);
        }
        // Frame 2: FIN=1, opcode=0 (continuation), MASK=1
        wire.push(0x80);
        wire.push(0x80 | part2.len() as u8);
        wire.extend_from_slice(&mask);
        for (i, b) in part2.iter().enumerate() {
            wire.push(b ^ mask[i & 3]);
        }
        let mut cursor = io::Cursor::new(wire);
        let frame = read_ws_frame(&mut cursor).unwrap();
        assert_eq!(frame, WsFrame::Text("{\"v\":2,\"type\":\"ping\"}".to_string()));
    }
    /// 读超时落在帧中间时不能丢掉已读字节（否则后续所有帧错位）。
    #[test]
    fn timeout_in_the_middle_of_a_frame_does_not_desync() {
        struct Stutter {
            data: Vec<u8>,
            pos: usize,
            hiccup_at: usize,
            hiccuped: bool,
        }
        impl Read for Stutter {
            fn read(&mut self, buf: &mut [u8]) -> io::Result<usize> {
                if self.pos == self.hiccup_at && !self.hiccuped {
                    self.hiccuped = true;
                    return Err(io::Error::new(io::ErrorKind::WouldBlock, "timeout"));
                }
                if self.pos >= self.data.len() {
                    return Ok(0);
                }
                let end = (self.pos + buf.len()).min(self.data.len()).min(if self.pos < self.hiccup_at { self.hiccup_at } else { usize::MAX });
                let n = end - self.pos;
                buf[..n].copy_from_slice(&self.data[self.pos..end]);
                self.pos = end;
                Ok(n)
            }
        }
        let payload = "x".repeat(300);
        let mut wire = vec![0x81u8, 126];
        wire.extend_from_slice(&(payload.len() as u16).to_be_bytes());
        wire.extend_from_slice(payload.as_bytes());
        wire.extend_from_slice(&[0x81, 2, b'o', b'k']);
        let mut r = Stutter { data: wire, pos: 0, hiccup_at: 50, hiccuped: false };
        assert_eq!(read_ws_frame(&mut r).unwrap(), WsFrame::Text(payload));
        assert_eq!(read_ws_frame(&mut r).unwrap(), WsFrame::Text("ok".to_string()));
    }

    #[test]
    fn fragmented_text_survives_interleaved_ping_control_frame() {
        let mask = [0x12u8, 0x34, 0x56, 0x78];
        let push_masked = |wire: &mut Vec<u8>, first_byte: u8, data: &[u8]| {
            wire.push(first_byte);
            wire.push(0x80 | data.len() as u8);
            wire.extend_from_slice(&mask);
            for (i, b) in data.iter().enumerate() {
                wire.push(b ^ mask[i & 3]);
            }
        };
        let mut wire = Vec::new();
        push_masked(&mut wire, 0x01, b"{\"v\":2,");
        push_masked(&mut wire, 0x89, b"hb");
        push_masked(&mut wire, 0x80, b"\"type\":\"ping\"}");

        let mut cursor = io::Cursor::new(wire);
        let mut state = WsFragmentState::default();
        assert_eq!(
            read_ws_frame_with_state(&mut cursor, &mut state).unwrap(),
            WsFrame::Ping(b"hb".to_vec())
        );
        assert_eq!(
            read_ws_frame_with_state(&mut cursor, &mut state).unwrap(),
            WsFrame::Text("{\"v\":2,\"type\":\"ping\"}".to_string())
        );
    }

    #[test]
    fn handshake_enforces_total_wall_clock_deadline_against_trickle_client() {
        use std::net::TcpListener;
        use std::time::{Duration, Instant};

        let listener = TcpListener::bind("127.0.0.1:0").unwrap();
        let addr = listener.local_addr().unwrap();
        let client = std::thread::spawn(move || {
            let mut s = TcpStream::connect(addr).unwrap();
            for &b in b"GET / HTTP/1.1\r\nHost: x\r\n" {
                if s.write_all(&[b]).is_err() {
                    break;
                }
                std::thread::sleep(Duration::from_millis(60));
            }
        });
        let (mut srv, _) = listener.accept().unwrap();
        let started = Instant::now();
        let res = accept_websocket_with_deadline(&mut srv, Duration::from_millis(250));
        let elapsed = started.elapsed();
        assert!(res.is_err(), "trickle handshake must fail once total deadline expires");
        assert!(
            elapsed < Duration::from_secs(2),
            "trickle handshake took too long: {elapsed:?}"
        );
        drop(srv);
        let _ = client.join();
    }
}
