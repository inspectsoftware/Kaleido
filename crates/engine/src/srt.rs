//! Pure-Rust SRT (Secure Reliable Transport) v1.4/1.5 UDP Caller streaming client.
//!
//! Connects to any `srt://host:port[?streamid=...&latency=120]` ingest server
//! (OBS/MediaMTX/SRT Live Server/MistServer/YouTube/Twitch SRT relays), runs the
//! SRT HSv5 Induction + Conclusion handshake, packs MPEG-TS packets (7×188 = 1316 B)
//! into SRT data packets, maintains a retransmission ring buffer for NAK recovery,
//! and handles ACK/ACKACK/keepalive and automatic reconnection.
use crate::{
    fmp4::VideoFormat,
    pipeline::Shared,
    replay::{Packet, SECOND, Track},
    rtmp::{DelayQueue, Health},
    ts::{TS_PACKET_SIZE, TsMuxer, pts_90khz},
};
use std::{
    collections::VecDeque,
    io,
    net::{SocketAddr, ToSocketAddrs, UdpSocket},
    sync::{
        Arc,
        atomic::Ordering::Relaxed,
        mpsc::{Receiver, RecvTimeoutError, Sender, channel},
    },
    thread::JoinHandle,
    time::{Duration, Instant},
};

const SRT_MAGIC: u32 = 0x4A17;
const SRT_VERSION: u32 = 0x0001_0404; // SRT 1.4.4
const SRT_FLAGS: u32 = 0x01 | 0x02 | 0x08 | 0x10 | 0x20; // TSBPDSND|TSBPDRCV|TLPKTDROP|PERIODICNAK|REXMITFLG
const SRT_MTU: u32 = 1500;
const SRT_FLOW_WIN: u32 = 8192;
const SRT_TS_CHUNK: usize = TS_PACKET_SIZE * 7; // 1316 bytes = standard SRT MPEG-TS payload
const RETX_CAPACITY: usize = 512;

/// Parsed `srt://host:port[?streamid=...&latency=120]` destination.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct SrtAddress {
    pub host: String,
    pub port: u16,
    pub stream_id: Option<String>,
    pub latency_ms: u16,
}

impl SrtAddress {
    pub fn parse(url: &str) -> Option<Self> {
        let rest = url.trim().strip_prefix("srt://")?;
        let (host_port, query) = match rest.split_once('?') {
            Some((hp, q)) => (hp.trim_end_matches('/'), Some(q)),
            None => (rest.trim_end_matches('/'), None),
        };
        let (host, port_s) = host_port.rsplit_once(':')?;
        let port: u16 = port_s.parse().ok()?;
        if host.is_empty() || port == 0 {
            return None;
        }
        let mut stream_id = None;
        let mut latency_ms = 120u16;
        if let Some(q) = query {
            for pair in q.split('&') {
                let Some((k, v)) = pair.split_once('=') else { continue };
                match k.to_ascii_lowercase().as_str() {
                    "streamid" if !v.is_empty() => stream_id = Some(percent_decode(v)),
                    "latency" => {
                        if let Ok(ms) = v.parse::<u16>() {
                            latency_ms = ms.clamp(20, 8000);
                        }
                    }
                    _ => {}
                }
            }
        }
        Some(Self { host: host.to_owned(), port, stream_id, latency_ms })
    }
}

fn percent_decode(s: &str) -> String {
    let bytes = s.as_bytes();
    let mut out = Vec::with_capacity(bytes.len());
    let mut i = 0;
    while i < bytes.len() {
        if bytes[i] == b'%' && i + 2 < bytes.len() {
            if let Ok(val) = u8::from_str_radix(&s[i + 1..i + 3], 16) {
                out.push(val);
                i += 3;
                continue;
            }
        }
        out.push(bytes[i]);
        i += 1;
    }
    String::from_utf8_lossy(&out).into_owned()
}

/// Encodes an SRT Stream ID extension (`type = 5`) using SRT's 32-bit little-endian word swap.
pub(crate) fn encode_stream_id_ext(stream_id: &str) -> Vec<u8> {
    let raw = stream_id.as_bytes();
    let padded_len = raw.len().div_ceil(4) * 4;
    let words = (padded_len / 4) as u16;
    let mut out = Vec::with_capacity(4 + padded_len);
    out.extend_from_slice(&5u16.to_be_bytes()); // SRT_CMD_SID
    out.extend_from_slice(&words.to_be_bytes());
    for chunk in 0..(words as usize) {
        let base = chunk * 4;
        let b = [
            *raw.get(base).unwrap_or(&0),
            *raw.get(base + 1).unwrap_or(&0),
            *raw.get(base + 2).unwrap_or(&0),
            *raw.get(base + 3).unwrap_or(&0),
        ];
        // SRT packs each 4-byte word in little-endian order on the wire.
        out.extend_from_slice(&[b[3], b[2], b[1], b[0]]);
    }
    out
}

/// Builds an SRT Induction (HSv4) or Conclusion (HSv5) handshake UDP packet.
pub(crate) fn build_handshake(
    version: u32,
    ext_field: u32,
    init_seq: u32,
    handshake_type: u32,
    socket_id: u32,
    syn_cookie: u32,
    latency_ms: u16,
    stream_id: Option<&str>,
    timestamp_us: u32,
) -> Vec<u8> {
    let mut pkt = Vec::with_capacity(128);
    // 16-byte SRT control header: bit 31 = 1 (control), type = 0 (Handshake), subtype = 0.
    pkt.extend_from_slice(&0x8000_0000u32.to_be_bytes());
    pkt.extend_from_slice(&0u32.to_be_bytes()); // type-specific
    pkt.extend_from_slice(&timestamp_us.to_be_bytes());
    pkt.extend_from_slice(&0u32.to_be_bytes()); // dest socket id = 0 during handshake
    // 48-byte CIF handshake body
    pkt.extend_from_slice(&version.to_be_bytes());
    pkt.extend_from_slice(&ext_field.to_be_bytes()); // Encryption Field (16) + Extension Field (16)
    pkt.extend_from_slice(&(init_seq & 0x7FFF_FFFF).to_be_bytes());
    pkt.extend_from_slice(&SRT_MTU.to_be_bytes());
    pkt.extend_from_slice(&SRT_FLOW_WIN.to_be_bytes());
    pkt.extend_from_slice(&handshake_type.to_be_bytes());
    pkt.extend_from_slice(&socket_id.to_be_bytes());
    pkt.extend_from_slice(&syn_cookie.to_be_bytes());
    pkt.extend_from_slice(&[0u8; 16]); // peer IP (zeroes acceptable for IPv4 caller)

    if version == 5 {
        // HSREQ extension (type = 1, length = 3 32-bit words)
        pkt.extend_from_slice(&1u16.to_be_bytes());
        pkt.extend_from_slice(&3u16.to_be_bytes());
        pkt.extend_from_slice(&SRT_VERSION.to_be_bytes());
        pkt.extend_from_slice(&SRT_FLAGS.to_be_bytes());
        let latency_field = ((latency_ms as u32) << 16) | (latency_ms as u32);
        pkt.extend_from_slice(&latency_field.to_be_bytes());
        if let Some(sid) = stream_id.filter(|s| !s.is_empty()) {
            pkt.extend_from_slice(&encode_stream_id_ext(sid));
        }
    }
    pkt
}

/// Builds an SRT data packet carrying up to 1316 bytes of MPEG-TS payload.
pub(crate) fn build_data_packet(seq: u32, msg_no: u32, retransmit: bool, timestamp_us: u32, dest_socket_id: u32, payload: &[u8]) -> Vec<u8> {
    let mut pkt = Vec::with_capacity(16 + payload.len());
    pkt.extend_from_slice(&(seq & 0x7FFF_FFFF).to_be_bytes());
    // PP = 11 (single packet message), O = 0, KK = 00 (unencrypted), R = retransmit, MsgNo (26 bits)
    let word1 = 0xC000_0000u32 | if retransmit { 0x0400_0000 } else { 0 } | (msg_no & 0x03FF_FFFF);
    pkt.extend_from_slice(&word1.to_be_bytes());
    pkt.extend_from_slice(&timestamp_us.to_be_bytes());
    pkt.extend_from_slice(&dest_socket_id.to_be_bytes());
    pkt.extend_from_slice(payload);
    pkt
}

/// Circular sender retransmission buffer answering incoming SRT NAK loss lists.
pub(crate) struct RetxBuf {
    ring: VecDeque<(u32, u32, Vec<u8>)>, // (seq, msg_no, payload)
    cap: usize,
}

impl RetxBuf {
    pub fn new(cap: usize) -> Self {
        Self { ring: VecDeque::with_capacity(cap), cap }
    }

    pub fn push(&mut self, seq: u32, msg_no: u32, payload: Vec<u8>) {
        if self.ring.len() >= self.cap {
            self.ring.pop_front();
        }
        self.ring.push_back((seq, msg_no, payload));
    }

    pub fn get(&self, seq: u32) -> Option<(u32, &[u8])> {
        self.ring.iter().rev().find(|(s, _, _)| *s == seq).map(|(_, m, p)| (*m, p.as_slice()))
    }
}

/// Parses an SRT NAK loss list payload into individual lost sequence numbers (capped at 64).
pub(crate) fn parse_nak_losses(cif: &[u8]) -> Vec<u32> {
    let mut losses = Vec::new();
    let mut i = 0;
    while i + 4 <= cif.len() && losses.len() < 64 {
        let w = u32::from_be_bytes([cif[i], cif[i + 1], cif[i + 2], cif[i + 3]]);
        i += 4;
        if w & 0x8000_0000 != 0 && i + 4 <= cif.len() {
            let start = w & 0x7FFF_FFFF;
            let end = u32::from_be_bytes([cif[i], cif[i + 1], cif[i + 2], cif[i + 3]]) & 0x7FFF_FFFF;
            i += 4;
            let mut cur = start;
            while losses.len() < 64 {
                losses.push(cur);
                if cur == end {
                    break;
                }
                cur = (cur + 1) & 0x7FFF_FFFF;
            }
        } else {
            losses.push(w & 0x7FFF_FFFF);
        }
    }
    losses
}

enum SrtFeed {
    Format(VideoFormat),
    Packet(Packet),
    Stop,
}

pub struct SrtStream {
    feed: Sender<SrtFeed>,
    pub health: Arc<Health>,
    pub since: Instant,
    thread: Option<JoinHandle<()>>,
}

impl SrtStream {
    pub fn start(url: &str, delay: Duration, shared: Arc<Shared>) -> Result<Self, String> {
        let addr = SrtAddress::parse(url).ok_or("An SRT address looks like srt://host:port?streamid=...")?;
        let (feed, inbox) = channel();
        let health = Arc::new(Health::default());
        let for_thread = health.clone();
        let thread = std::thread::Builder::new().name("kaleido-srt".into()).spawn(move || run_srt(addr, delay, inbox, shared, for_thread)).ok();
        Ok(Self { feed, health, since: Instant::now(), thread })
    }

    pub fn format(&self, video: &VideoFormat) {
        let _ = self.feed.send(SrtFeed::Format(video.clone()));
    }

    pub fn send(&self, packet: &Packet) {
        if matches!(packet.track, Track::Video | Track::Audio(0)) {
            self.health.newest.store(packet.pts, Relaxed);
            let _ = self.feed.send(SrtFeed::Packet(packet.clone()));
        }
    }
}

impl Drop for SrtStream {
    fn drop(&mut self) {
        let _ = self.feed.send(SrtFeed::Stop);
        if let Some(thread) = self.thread.take() {
            let _ = thread.join();
        }
    }
}

struct SrtConn {
    sock: UdpSocket,
    peer_socket_id: u32,
    seq: u32,
    msg_no: u32,
    start: Instant,
    retx: RetxBuf,
    last_sent: Instant,
}

impl SrtConn {
    fn connect(addr: &SrtAddress) -> io::Result<Self> {
        let target: SocketAddr = (addr.host.as_str(), addr.port)
            .to_socket_addrs()?
            .next()
            .ok_or_else(|| io::Error::other("SRT server address could not be resolved"))?;
        let bind_addr = if target.is_ipv6() { "[::]:0" } else { "0.0.0.0:0" };
        let sock = UdpSocket::bind(bind_addr)?;
        sock.connect(target)?;
        sock.set_read_timeout(Some(Duration::from_millis(800)))?;
        sock.set_write_timeout(Some(Duration::from_secs(2)))?;

        let start = Instant::now();
        let my_id = (std::process::id() ^ 0x4B44_0001).max(1) & 0x3FFF_FFFF;
        let init_seq = 1u32;

        // 1. Induction handshake (HSv4)
        let ind = build_handshake(4, 2, init_seq, 1, my_id, 0, addr.latency_ms, None, 0);
        let mut resp = [0u8; 1500];
        let mut syn_cookie = None;
        for _ in 0..4 {
            sock.send(&ind)?;
            if let Ok(n) = sock.recv(&mut resp) {
                if n >= 64 && (resp[0] & 0x80) != 0 && u16::from_be_bytes([resp[0] & 0x7F, resp[1]]) == 0 {
                    let ver = u32::from_be_bytes([resp[16], resp[17], resp[18], resp[19]]);
                    let ext = u32::from_be_bytes([resp[20], resp[21], resp[22], resp[23]]) & 0xFFFF;
                    if ver == 5 && ext == SRT_MAGIC {
                        syn_cookie = Some(u32::from_be_bytes([resp[44], resp[45], resp[46], resp[47]]));
                        break;
                    }
                }
            }
        }
        let cookie = syn_cookie.ok_or_else(|| io::Error::other("SRT server did not answer induction handshake"))?;

        // 2. Conclusion handshake (HSv5)
        let ext_flags = if addr.stream_id.is_some() { 0x0001 | 0x0004 } else { 0x0001 }; // HSREQ + CONFIG(SID)
        let concl = build_handshake(5, ext_flags, init_seq, 0xFFFF_FFFF, my_id, cookie, addr.latency_ms, addr.stream_id.as_deref(), start.elapsed().as_micros() as u32);
        let mut peer_socket_id = None;
        for _ in 0..4 {
            sock.send(&concl)?;
            if let Ok(n) = sock.recv(&mut resp) {
                if n >= 64 && (resp[0] & 0x80) != 0 && u16::from_be_bytes([resp[0] & 0x7F, resp[1]]) == 0 {
                    let hs_type = u32::from_be_bytes([resp[36], resp[37], resp[38], resp[39]]);
                    if hs_type == 0xFFFF_FFFF {
                        peer_socket_id = Some(u32::from_be_bytes([resp[40], resp[41], resp[42], resp[43]]));
                        break;
                    } else if hs_type >= 1000 {
                        return Err(io::Error::other(format!("SRT server rejected connection (code {hs_type})")));
                    }
                }
            }
        }
        let peer_socket_id = peer_socket_id.ok_or_else(|| io::Error::other("SRT server did not complete conclusion handshake"))?;
        sock.set_nonblocking(true)?;
        Ok(Self { sock, peer_socket_id, seq: init_seq, msg_no: 1, start, retx: RetxBuf::new(RETX_CAPACITY), last_sent: Instant::now() })
    }

    fn ts_us(&self) -> u32 {
        self.start.elapsed().as_micros() as u32
    }

    fn send_ts(&mut self, ts_bytes: &[u8]) -> io::Result<usize> {
        let mut total = 0;
        for chunk in ts_bytes.chunks(SRT_TS_CHUNK) {
            let pkt = build_data_packet(self.seq, self.msg_no, false, self.ts_us(), self.peer_socket_id, chunk);
            self.retx.push(self.seq, self.msg_no, chunk.to_vec());
            self.seq = (self.seq + 1) & 0x7FFF_FFFF;
            self.msg_no = (self.msg_no + 1) & 0x03FF_FFFF;
            if self.msg_no == 0 {
                self.msg_no = 1;
            }
            match self.sock.send(&pkt) {
                Ok(n) => {
                    total += n;
                    self.last_sent = Instant::now();
                }
                Err(e) if e.kind() == io::ErrorKind::WouldBlock => {}
                Err(e) => return Err(e),
            }
        }
        Ok(total)
    }

    fn poll_control(&mut self) -> io::Result<bool> {
        let mut buf = [0u8; 1500];
        loop {
            match self.sock.recv(&mut buf) {
                Ok(n) if n >= 16 && (buf[0] & 0x80) != 0 => {
                    let ctrl_type = u16::from_be_bytes([buf[0] & 0x7F, buf[1]]);
                    match ctrl_type {
                        // ACK -> reply ACKACK
                        2 => {
                            let ack_seq = u32::from_be_bytes([buf[4], buf[5], buf[6], buf[7]]);
                            let mut ackack = [0u8; 16];
                            ackack[0..4].copy_from_slice(&(0x8006_0000u32).to_be_bytes());
                            ackack[4..8].copy_from_slice(&ack_seq.to_be_bytes());
                            ackack[8..12].copy_from_slice(&self.ts_us().to_be_bytes());
                            ackack[12..16].copy_from_slice(&self.peer_socket_id.to_be_bytes());
                            let _ = self.sock.send(&ackack);
                        }
                        // NAK -> retransmit requested sequence numbers
                        3 if n > 16 => {
                            for lost in parse_nak_losses(&buf[16..n]) {
                                if let Some((msg_no, payload)) = self.retx.get(lost) {
                                    let pkt = build_data_packet(lost, msg_no, true, self.ts_us(), self.peer_socket_id, payload);
                                    let _ = self.sock.send(&pkt);
                                }
                            }
                        }
                        // SHUTDOWN
                        5 => return Ok(false),
                        _ => {}
                    }
                }
                Ok(_) => {}
                Err(e) if e.kind() == io::ErrorKind::WouldBlock => break,
                Err(e) => return Err(e),
            }
        }
        if self.last_sent.elapsed() >= Duration::from_secs(1) {
            let mut ka = [0u8; 16];
            ka[0..4].copy_from_slice(&(0x8001_0000u32).to_be_bytes()); // Keepalive
            ka[8..12].copy_from_slice(&self.ts_us().to_be_bytes());
            ka[12..16].copy_from_slice(&self.peer_socket_id.to_be_bytes());
            let _ = self.sock.send(&ka);
            self.last_sent = Instant::now();
        }
        Ok(true)
    }

    fn shutdown(&self) {
        let mut pkt = [0u8; 16];
        pkt[0..4].copy_from_slice(&(0x8005_0000u32).to_be_bytes()); // Shutdown
        pkt[8..12].copy_from_slice(&self.ts_us().to_be_bytes());
        pkt[12..16].copy_from_slice(&self.peer_socket_id.to_be_bytes());
        let _ = self.sock.send(&pkt);
    }
}

fn run_srt(addr: SrtAddress, delay: Duration, inbox: Receiver<SrtFeed>, shared: Arc<Shared>, health: Arc<Health>) {
    let mut conn: Option<SrtConn> = None;
    let mut format: Option<VideoFormat> = None;
    let mut mux = TsMuxer::new();
    let mut began: Option<i64> = None;
    let mut behind = false;
    let (mut failures, mut retry) = (0, Instant::now());
    let mut delayed = DelayQueue::new(delay);
    let delay_ticks = (delay.as_nanos() / 100) as i64;
    let mut stop = false;

    while !stop {
        let wait = delayed.next_wait(Instant::now()).unwrap_or(Duration::from_millis(50)).min(Duration::from_millis(50));
        match inbox.recv_timeout(wait) {
            Ok(SrtFeed::Stop) => {
                stop = true;
                continue;
            }
            Ok(SrtFeed::Format(v)) => format = Some(v),
            Ok(SrtFeed::Packet(p)) => delayed.push(Instant::now(), p),
            Err(RecvTimeoutError::Timeout) => {}
            Err(RecvTimeoutError::Disconnected) => break,
        }
        if let Some(c) = &mut conn {
            if !matches!(c.poll_control(), Ok(true)) {
                conn = None;
                began = None;
                health.live.store(false, Relaxed);
                retry = Instant::now() + Duration::from_secs(1);
            }
        }
        let now = Instant::now();
        while let Some(packet) = delayed.pop_due(now) {
            let Some(video) = &format else { continue };
            if conn.is_none() && Instant::now() >= retry {
                match SrtConn::connect(&addr) {
                    Ok(c) => {
                        conn = Some(c);
                        began = None;
                        mux = TsMuxer::new();
                    }
                    Err(why) => {
                        failures += 1;
                        retry = Instant::now() + Duration::from_secs(3);
                        if failures >= 5 {
                            shared.fail(format!("SRT stream ended: {} could not be reached ({why})", addr.host));
                            health.gave_up.store(true, Relaxed);
                            stop = true;
                            break;
                        }
                    }
                }
            }
            let Some(c) = &mut conn else { continue };
            let picture = packet.track == Track::Video;
            let target_pts = health.newest.load(Relaxed).saturating_sub(delay_ticks);
            if began.is_some() && picture && target_pts - packet.pts > 2 * SECOND {
                (began, behind) = (None, true);
            }
            if began.is_none() {
                if !(picture && packet.key) {
                    if picture && behind {
                        health.skipped.fetch_add(1, Relaxed);
                    }
                    continue;
                }
                behind = false;
                began = Some(packet.pts);
            }
            let rel_pts = (packet.pts - began.unwrap_or(packet.pts)).max(0);
            let ts = if picture {
                mux.mux_video(packet.key, pts_90khz(rel_pts), &video.header, &packet.data)
            } else {
                mux.mux_audio(pts_90khz(rel_pts), &packet.data)
            };
            match c.send_ts(&ts) {
                Ok(bytes) => {
                    if bytes > 0 {
                        failures = 0;
                        health.live.store(true, Relaxed);
                        health.bytes.fetch_add(bytes as u64, Relaxed);
                    }
                }
                Err(_) => {
                    conn = None;
                    began = None;
                    health.live.store(false, Relaxed);
                    retry = Instant::now() + Duration::from_secs(1);
                }
            }
        }
    }
    if let Some(c) = &conn {
        c.shutdown();
    }
    health.live.store(false, Relaxed);
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn srt_address_parses_streamid_and_latency() {
        let a = SrtAddress::parse("srt://ingest.example.com:9000?streamid=%23!::r=live/main,m=publish&latency=250").unwrap();
        assert_eq!(a.host, "ingest.example.com");
        assert_eq!(a.port, 9000);
        assert_eq!(a.stream_id.as_deref(), Some("#!::r=live/main,m=publish"));
        assert_eq!(a.latency_ms, 250);

        let plain = SrtAddress::parse("srt://127.0.0.1:8890").unwrap();
        assert_eq!(plain.latency_ms, 120);
        assert_eq!(plain.stream_id, None);
        assert!(SrtAddress::parse("rtmp://127.0.0.1/live").is_none());
        assert!(SrtAddress::parse("srt://127.0.0.1").is_none());
    }

    #[test]
    fn srt_handshake_streamid_and_retx_work() {
        let ext = encode_stream_id_ext("live");
        assert_eq!(&ext[..4], &[0, 5, 0, 1]);
        assert_eq!(&ext[4..8], b"evil", "SRT stream ID words are 32-bit little-endian byte-swapped");

        let hs = build_handshake(5, 5, 100, 0xFFFF_FFFF, 42, 999, 120, Some("live"), 1234);
        assert!(hs.len() >= 84);
        assert_eq!(hs[0] & 0x80, 0x80, "control bit set");

        let mut retx = RetxBuf::new(4);
        retx.push(10, 1, vec![1, 2, 3]);
        retx.push(11, 2, vec![4, 5, 6]);
        retx.push(12, 3, vec![7, 8, 9]);
        assert_eq!(retx.get(11), Some((2, &[4, 5, 6][..])));
        assert_eq!(retx.get(99), None);

        // Parse single NAK (11) + range NAK (10..=12).
        let mut cif = Vec::new();
        cif.extend_from_slice(&11u32.to_be_bytes());
        cif.extend_from_slice(&(0x8000_0000 | 10u32).to_be_bytes());
        cif.extend_from_slice(&12u32.to_be_bytes());
        assert_eq!(parse_nak_losses(&cif), vec![11, 10, 11, 12]);
    }
}
