//! Localhost-only WebSocket (RFC 6455) and HTTP JSON control API for Stream Deck,
//! Loupedeck, AutoHotkey, and creator automation scripts. Strictly bound to 127.0.0.1.
use crate::background::Shared;
use kaleido_engine::{Command, Engine};
use std::{
    io::{self, Read, Write},
    net::{TcpListener, TcpStream},
    sync::{
        Arc,
        atomic::{AtomicBool, Ordering::Relaxed},
    },
    thread::JoinHandle,
    time::Duration,
};

#[derive(Clone, PartialEq, Eq, Debug)]
pub enum RemoteCmd {
    Status,
    RecordStart,
    RecordStop,
    RecordToggle,
    PauseToggle,
    SaveClip,
    Bookmark,
    Screenshot,
    ScreenshotWindow,
    SnipRegion,
    OcrRegion,
    MicToggle,
    ReplayToggle,
    StreamToggle,
    SwitchProfile(String),
    SwitchScene(String),
}

/// Parses a CLI verb (`"clip"`, `"record"`, `"profile:FPS"`) or JSON command
/// (`{"cmd":"save_clip"}`, `{"cmd":"switch_profile","profile":"FPS"}`).
pub fn parse_command(input: &str) -> Option<RemoteCmd> {
    let trimmed = input.trim();
    if trimmed.is_empty() {
        return None;
    }
    let (cmd, arg) = if trimmed.starts_with('{') {
        let cmd = json_str(trimmed, "cmd").or_else(|| json_str(trimmed, "action"))?;
        let arg = json_str(trimmed, "profile").or_else(|| json_str(trimmed, "name"));
        (cmd, arg)
    } else if let Some((head, tail)) = trimmed.split_once(':') {
        (head.trim().to_owned(), Some(tail.trim().to_owned()))
    } else {
        (trimmed.to_owned(), None)
    };
    match cmd.to_lowercase().replace('-', "_").as_str() {
        "status" => Some(RemoteCmd::Status),
        "record_start" | "start" => Some(RemoteCmd::RecordStart),
        "record_stop" | "stop" => Some(RemoteCmd::RecordStop),
        "record_toggle" | "record" => Some(RemoteCmd::RecordToggle),
        "pause_toggle" | "pause" => Some(RemoteCmd::PauseToggle),
        "save_clip" | "clip" => Some(RemoteCmd::SaveClip),
        "bookmark" | "mark" => Some(RemoteCmd::Bookmark),
        "screenshot" | "shot" => Some(RemoteCmd::Screenshot),
        "screenshot_window" | "window_shot" => Some(RemoteCmd::ScreenshotWindow),
        "snip" | "screenshot_region" | "region_shot" => Some(RemoteCmd::SnipRegion),
        "ocr" | "copy_text" => Some(RemoteCmd::OcrRegion),
        "mic_toggle" | "toggle_mic" => Some(RemoteCmd::MicToggle),
        "replay_toggle" | "toggle_replay" => Some(RemoteCmd::ReplayToggle),
        "stream_toggle" | "stream" => Some(RemoteCmd::StreamToggle),
        "switch_profile" | "profile" => arg.filter(|a| !a.is_empty()).map(RemoteCmd::SwitchProfile),
        "switch_scene" | "scene" => arg.filter(|a| !a.is_empty()).map(RemoteCmd::SwitchScene),
        _ => None,
    }
}

/// Dispatches a remote command against the live engine and shared state, returning
/// a compact JSON status snapshot.
pub fn dispatch(cmd: &RemoteCmd, engine: &Engine, shared: &Shared, wake: &dyn Fn()) -> String {
    match cmd {
        RemoteCmd::Status => {}
        RemoteCmd::RecordStart => engine.send(Command::Record(true)),
        RemoteCmd::RecordStop => engine.send(Command::Record(false)),
        RemoteCmd::RecordToggle => engine.send(Command::Record(engine.snapshot().recording.is_none())),
        RemoteCmd::PauseToggle => engine.send(Command::Pause(!engine.snapshot().paused)),
        RemoteCmd::SaveClip => engine.send(Command::SaveClip { last: Duration::from_secs(shared.clip.load(Relaxed)) }),
        RemoteCmd::Bookmark => engine.send(Command::Bookmark),
        RemoteCmd::Screenshot => engine.send(Command::Screenshot { window: false }),
        RemoteCmd::ScreenshotWindow => engine.send(Command::Screenshot { window: true }),
        RemoteCmd::SnipRegion => {
            shared.snip.store(true, Relaxed);
            wake();
        }
        RemoteCmd::OcrRegion => {
            shared.ocr.store(true, Relaxed);
            wake();
        }
        RemoteCmd::MicToggle => {
            shared.switches.lock().unwrap().flipped.push("audio.mic");
            wake();
        }
        RemoteCmd::ReplayToggle => {
            shared.switches.lock().unwrap().flipped.push("replay.on");
            wake();
        }
        RemoteCmd::StreamToggle => {
            shared.stream_toggle.store(true, Relaxed);
            wake();
        }
        RemoteCmd::SwitchProfile(name) => {
            *shared.switch_profile.lock().unwrap() = Some(name.clone());
            wake();
        }
        RemoteCmd::SwitchScene(name) => {
            *shared.switch_scene.lock().unwrap() = Some(name.clone());
            wake();
        }
    }
    status_json(engine)
}

pub fn status_json(engine: &Engine) -> String {
    let s = engine.snapshot();
    let rec_s = s.recording.map_or(0, |d| d.as_secs());
    let rep_s = s.replay.map_or(0, |(d, _)| d.as_secs());
    let src = json_escape(&s.source);
    format!(
        "{{\"ok\":true,\"recording\":{},\"recording_secs\":{rec_s},\"paused\":{},\"replay\":{},\"replay_secs\":{rep_s},\"streaming\":{},\"stream_live\":{},\"fps\":{:.1},\"dropped\":{},\"privacy\":{},\"source\":\"{src}\"}}",
        s.recording.is_some(),
        s.paused,
        s.replay.is_some(),
        s.streaming.is_some(),
        s.stream_live,
        s.encoded_fps,
        s.dropped,
        s.privacy_active,
    )
}

fn json_escape(s: &str) -> String {
    let mut out = String::with_capacity(s.len());
    for c in s.chars() {
        match c {
            '"' => out.push_str("\\\""),
            '\\' => out.push_str("\\\\"),
            '\n' => out.push_str("\\n"),
            '\r' => out.push_str("\\r"),
            c if c.is_control() => {}
            c => out.push(c),
        }
    }
    out
}

/// Extracts a string value for `"key":"value"` from a flat JSON object.
fn json_str(json: &str, key: &str) -> Option<String> {
    let needle = format!("\"{key}\"");
    let pos = json.find(&needle)?;
    let rest = json[pos + needle.len()..].trim_start();
    let rest = rest.strip_prefix(':')?.trim_start();
    let rest = rest.strip_prefix('"')?;
    let mut out = String::new();
    let mut escaped = false;
    for ch in rest.chars() {
        if escaped {
            out.push(ch);
            escaped = false;
        } else if ch == '\\' {
            escaped = true;
        } else if ch == '"' {
            return Some(out);
        } else {
            out.push(ch);
        }
    }
    None
}

/// Manages the lifecycle of the optional loopback HTTP/WebSocket control server.
pub struct Server {
    config: Option<(u16, String)>,
    stop: Arc<AtomicBool>,
    thread: Option<JoinHandle<()>>,
}

impl Default for Server {
    fn default() -> Self {
        Self { config: None, stop: Arc::new(AtomicBool::new(false)), thread: None }
    }
}

impl Server {
    pub fn sync(&mut self, enabled: bool, port: u16, token: String, engine: Arc<Engine>, shared: Shared, wake: Arc<dyn Fn() + Send + Sync>) {
        let wanted = enabled.then(|| (port.max(1024), token));
        if self.config == wanted {
            return;
        }
        self.shutdown();
        let Some((port, token)) = wanted.clone() else { return };
        let Ok(listener) = TcpListener::bind(("127.0.0.1", port)) else {
            shared.events.lock().unwrap().push(kaleido_engine::Event::Failed(format!("Local API could not bind 127.0.0.1:{port}")));
            return;
        };
        let _ = listener.set_nonblocking(true);
        let stop = Arc::new(AtomicBool::new(false));
        let stop_t = stop.clone();
        let thread = std::thread::Builder::new()
            .name("kaleido-api".into())
            .spawn(move || {
                while !stop_t.load(Relaxed) {
                    match listener.accept() {
                        Ok((stream, _)) => {
                            let (e, s, w, tok, st) = (engine.clone(), shared.clone(), wake.clone(), token.clone(), stop_t.clone());
                            std::thread::spawn(move || handle_client(stream, &e, &s, &*w, &tok, &st));
                        }
                        Err(e) if e.kind() == io::ErrorKind::WouldBlock => std::thread::sleep(Duration::from_millis(50)),
                        Err(_) => break,
                    }
                }
            })
            .ok();
        self.config = wanted;
        self.stop = stop;
        self.thread = thread;
    }

    pub fn shutdown(&mut self) {
        self.stop.store(true, Relaxed);
        if let Some(t) = self.thread.take() {
            let _ = t.join();
        }
        self.config = None;
    }
}

impl Drop for Server {
    fn drop(&mut self) {
        self.shutdown();
    }
}

fn handle_client(mut stream: TcpStream, engine: &Engine, shared: &Shared, wake: &dyn Fn(), token: &str, stop: &AtomicBool) {
    let _ = stream.set_read_timeout(Some(Duration::from_millis(500)));
    let _ = stream.set_write_timeout(Some(Duration::from_secs(2)));
    let mut buf = [0u8; 4096];
    let n = match stream.read(&mut buf) {
        Ok(n) if n > 0 => n,
        _ => return,
    };
    let req = String::from_utf8_lossy(&buf[..n]);
    let mut lines = req.lines();
    let Some(first) = lines.next() else { return };
    let mut parts = first.split_whitespace();
    let method = parts.next().unwrap_or("");
    let target = parts.next().unwrap_or("/");
    let mut ws_key = None;
    let mut auth_hdr = None;
    for line in lines {
        if line.is_empty() {
            break;
        }
        if let Some((k, v)) = line.split_once(':') {
            if k.eq_ignore_ascii_case("sec-websocket-key") {
                ws_key = Some(v.trim().to_owned());
            } else if k.eq_ignore_ascii_case("authorization") {
                auth_hdr = Some(v.trim().to_owned());
            }
        }
    }
    let query_tok = target.split_once('?').and_then(|(_, q)| q.split('&').find_map(|kv| kv.strip_prefix("token=")));
    let bearer = auth_hdr.as_deref().and_then(|h| h.strip_prefix("Bearer ").or_else(|| h.strip_prefix("bearer ")));
    let authed = token.is_empty() || query_tok == Some(token) || bearer == Some(token);

    if let Some(key) = ws_key {
        if !authed {
            let _ = stream.write_all(b"HTTP/1.1 401 Unauthorized\r\nConnection: close\r\n\r\n");
            return;
        }
        let accept = ws_accept_key(&key);
        let resp = format!("HTTP/1.1 101 Switching Protocols\r\nUpgrade: websocket\r\nConnection: Upgrade\r\nSec-WebSocket-Accept: {accept}\r\n\r\n");
        if stream.write_all(resp.as_bytes()).is_err() {
            return;
        }
        let _ = write_ws_frame(&mut stream, 0x1, status_json(engine).as_bytes());
        while !stop.load(Relaxed) {
            match read_ws_frame(&mut stream) {
                Ok((0x8, _)) => {
                    let _ = write_ws_frame(&mut stream, 0x8, &[]);
                    break;
                }
                Ok((0x9, payload)) => {
                    let _ = write_ws_frame(&mut stream, 0xA, &payload);
                }
                Ok((0x1, payload)) => {
                    let text = String::from_utf8_lossy(&payload);
                    let reply = match parse_command(&text) {
                        Some(cmd) => dispatch(&cmd, engine, shared, wake),
                        None => "{\"ok\":false,\"error\":\"unknown command\"}".to_owned(),
                    };
                    if write_ws_frame(&mut stream, 0x1, reply.as_bytes()).is_err() {
                        break;
                    }
                }
                Ok(_) => {}
                Err(e) if matches!(e.kind(), io::ErrorKind::WouldBlock | io::ErrorKind::TimedOut) => continue,
                Err(_) => break,
            }
        }
        return;
    }

    if !authed {
        let _ = stream.write_all(b"HTTP/1.1 401 Unauthorized\r\nContent-Length: 27\r\nConnection: close\r\n\r\n{\"ok\":false,\"error\":\"auth\"}");
        return;
    }
    let path = target.split('?').next().unwrap_or("/");
    let body = if method.eq_ignore_ascii_case("POST") || path.starts_with("/cmd/") {
        let verb = path.strip_prefix("/cmd/").filter(|s| !s.is_empty()).unwrap_or_else(|| req.split_once("\r\n\r\n").map_or("", |(_, b)| b));
        match parse_command(verb) {
            Some(cmd) => dispatch(&cmd, engine, shared, wake),
            None => "{\"ok\":false,\"error\":\"unknown command\"}".to_owned(),
        }
    } else {
        status_json(engine)
    };
    let resp = format!("HTTP/1.1 200 OK\r\nContent-Type: application/json\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{body}", body.len());
    let _ = stream.write_all(resp.as_bytes());
}

/// Computes RFC 6455 `Sec-WebSocket-Accept` from `Sec-WebSocket-Key`.
pub fn ws_accept_key(client_key: &str) -> String {
    let mut input = client_key.trim().as_bytes().to_vec();
    input.extend_from_slice(b"258EAFA5-E914-47DA-95CA-C5AB0DC85B11");
    base64_encode(&sha1(&input))
}

/// Encodes an unmasked RFC 6455 WebSocket frame (opcode 0x1 = text, 0x8 = close, 0xA = pong).
pub fn encode_ws_frame(opcode: u8, payload: &[u8]) -> Vec<u8> {
    let mut out = Vec::with_capacity(payload.len() + 10);
    out.push(0x80 | (opcode & 0x0F));
    if payload.len() < 126 {
        out.push(payload.len() as u8);
    } else if payload.len() <= u16::MAX as usize {
        out.push(126);
        out.extend_from_slice(&(payload.len() as u16).to_be_bytes());
    } else {
        out.push(127);
        out.extend_from_slice(&(payload.len() as u64).to_be_bytes());
    }
    out.extend_from_slice(payload);
    out
}

fn write_ws_frame(w: &mut impl Write, opcode: u8, payload: &[u8]) -> io::Result<()> {
    w.write_all(&encode_ws_frame(opcode, payload))
}

/// Reads one RFC 6455 WebSocket frame (up to 64 KiB) from `r`.
pub fn read_ws_frame(r: &mut impl Read) -> io::Result<(u8, Vec<u8>)> {
    let mut hdr = [0u8; 2];
    r.read_exact(&mut hdr)?;
    let opcode = hdr[0] & 0x0F;
    let masked = hdr[1] & 0x80 != 0;
    let len = match hdr[1] & 0x7F {
        126 => {
            let mut b = [0u8; 2];
            r.read_exact(&mut b)?;
            u16::from_be_bytes(b) as usize
        }
        127 => {
            let mut b = [0u8; 8];
            r.read_exact(&mut b)?;
            u64::from_be_bytes(b) as usize
        }
        n => n as usize,
    };
    if len > 65_536 {
        return Err(io::Error::new(io::ErrorKind::InvalidData, "frame too large"));
    }
    let mut mask = [0u8; 4];
    if masked {
        r.read_exact(&mut mask)?;
    }
    let mut payload = vec![0u8; len];
    r.read_exact(&mut payload)?;
    if masked {
        for (i, b) in payload.iter_mut().enumerate() {
            *b ^= mask[i & 3];
        }
    }
    Ok((opcode, payload))
}

fn sha1(data: &[u8]) -> [u8; 20] {
    let mut msg = data.to_vec();
    let bit_len = (data.len() as u64) * 8;
    msg.push(0x80);
    while msg.len() % 64 != 56 {
        msg.push(0);
    }
    msg.extend_from_slice(&bit_len.to_be_bytes());
    let (mut h0, mut h1, mut h2, mut h3, mut h4) = (0x67452301u32, 0xEFCDAB89u32, 0x98BADCFEu32, 0x10325476u32, 0xC3D2E1F0u32);
    for chunk in msg.chunks_exact(64) {
        let mut w = [0u32; 80];
        for i in 0..16 {
            w[i] = u32::from_be_bytes(chunk[i * 4..i * 4 + 4].try_into().unwrap());
        }
        for i in 16..80 {
            w[i] = (w[i - 3] ^ w[i - 8] ^ w[i - 14] ^ w[i - 16]).rotate_left(1);
        }
        let (mut a, mut b, mut c, mut d, mut e) = (h0, h1, h2, h3, h4);
        for (i, &wi) in w.iter().enumerate() {
            let (f, k) = match i {
                0..=19 => ((b & c) | ((!b) & d), 0x5A827999u32),
                20..=39 => (b ^ c ^ d, 0x6ED9EBA1u32),
                40..=59 => ((b & c) | (b & d) | (c & d), 0x8F1BBCDCu32),
                _ => (b ^ c ^ d, 0xCA62C1D6u32),
            };
            let temp = a.rotate_left(5).wrapping_add(f).wrapping_add(e).wrapping_add(k).wrapping_add(wi);
            (e, d, c, b, a) = (d, c, b.rotate_left(30), a, temp);
        }
        h0 = h0.wrapping_add(a);
        h1 = h1.wrapping_add(b);
        h2 = h2.wrapping_add(c);
        h3 = h3.wrapping_add(d);
        h4 = h4.wrapping_add(e);
    }
    let mut out = [0u8; 20];
    for (i, h) in [h0, h1, h2, h3, h4].into_iter().enumerate() {
        out[i * 4..i * 4 + 4].copy_from_slice(&h.to_be_bytes());
    }
    out
}

fn base64_encode(bytes: &[u8]) -> String {
    const TABLE: &[u8] = b"ABCDEFGHIJKLMNOPQRSTUVWXYZabcdefghijklmnopqrstuvwxyz0123456789+/";
    let mut out = String::with_capacity(bytes.len().div_ceil(3) * 4);
    for chunk in bytes.chunks(3) {
        let b0 = chunk[0] as u32;
        let b1 = chunk.get(1).copied().unwrap_or(0) as u32;
        let b2 = chunk.get(2).copied().unwrap_or(0) as u32;
        let n = (b0 << 16) | (b1 << 8) | b2;
        out.push(TABLE[((n >> 18) & 63) as usize] as char);
        out.push(TABLE[((n >> 12) & 63) as usize] as char);
        out.push(if chunk.len() > 1 { TABLE[((n >> 6) & 63) as usize] as char } else { '=' });
        out.push(if chunk.len() > 2 { TABLE[(n & 63) as usize] as char } else { '=' });
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn rfc6455_accept_key_matches_spec_vector() {
        assert_eq!(ws_accept_key("dGhlIHNhbXBsZSBub25jZQ=="), "s3pPLMBiTxaQ9kYGzzhZRbK+xOo=");
    }

    #[test]
    fn websocket_frame_roundtrips_masked_and_unmasked() {
        let msg = b"{\"cmd\":\"save_clip\"}";
        let unmasked = encode_ws_frame(0x1, msg);
        let (op, got) = read_ws_frame(&mut &unmasked[..]).unwrap();
        assert_eq!(op, 0x1);
        assert_eq!(got, msg);

        let mask = [0x37u8, 0xFA, 0x21, 0x3D];
        let mut masked = vec![0x81u8, 0x80 | msg.len() as u8];
        masked.extend_from_slice(&mask);
        for (i, &b) in msg.iter().enumerate() {
            masked.push(b ^ mask[i & 3]);
        }
        let (op2, got2) = read_ws_frame(&mut &masked[..]).unwrap();
        assert_eq!(op2, 0x1);
        assert_eq!(got2, msg);
    }

    #[test]
    fn command_parser_handles_json_and_cli_verbs() {
        assert_eq!(parse_command("{\"cmd\":\"save_clip\"}"), Some(RemoteCmd::SaveClip));
        assert_eq!(parse_command("{\"cmd\":\"switch_profile\",\"profile\":\"FPS 120\"}"), Some(RemoteCmd::SwitchProfile("FPS 120".into())));
        assert_eq!(parse_command("toggle-mic"), Some(RemoteCmd::MicToggle));
        assert_eq!(parse_command("bookmark"), Some(RemoteCmd::Bookmark));
        assert_eq!(parse_command("profile:4K Edit"), Some(RemoteCmd::SwitchProfile("4K Edit".into())));
        assert_eq!(parse_command("nonsense"), None);
    }
}
