//! Live streaming: sends the encoded video and the mixed sound to a streaming
//! service over RTMP, the protocol Twitch, YouTube and most others take in.
//!
//! The stream is one more taker of the packets the encoder already makes, so
//! streaming costs no second encode. It has a thread of its own: a slow network
//! holds up that thread, never capture. If the network falls more than two
//! seconds behind, pictures are skipped up to the next keyframe; if the
//! connection breaks, it is made again, up to five times in a row.
use crate::{
    fmp4::{VideoFormat, avc_config, units},
    pipeline::Shared,
    replay::{Packet, SECOND, Track},
};
use std::{
    collections::HashMap,
    io::{self, Read, Write},
    net::{Shutdown, TcpStream, ToSocketAddrs},
    sync::{
        Arc,
        atomic::{AtomicBool, AtomicI64, AtomicU64, Ordering::Relaxed},
        mpsc::{Receiver, Sender, channel},
    },
    thread::JoinHandle,
    time::{Duration, Instant},
};

/// Where a stream goes: `rtmp://host[:port]/app`, taken apart.
#[derive(Clone, Debug, PartialEq)]
struct Address {
    host: String,
    port: u16,
    app: String,
}

fn address(url: &str) -> Option<Address> {
    let rest = url.trim().strip_prefix("rtmp://")?;
    let (place, app) = rest.split_once('/')?;
    let (host, port) = match place.rsplit_once(':') {
        Some((host, port)) => (host, port.parse().ok()?),
        None => (place, 1935),
    };
    let app = app.trim_end_matches('/');
    (!host.is_empty() && !app.is_empty()).then(|| Address { host: host.to_owned(), port, app: app.to_owned() })
}

/// A value in AMF0, the little format RTMP's commands are written in.
#[derive(Clone, Debug, PartialEq)]
enum Amf {
    Number(f64),
    Flag(bool),
    Text(String),
    Null,
    Object(Vec<(String, Amf)>),
}

impl Amf {
    fn write(&self, out: &mut Vec<u8>) {
        match self {
            Amf::Number(number) => {
                out.push(0);
                out.extend_from_slice(&number.to_be_bytes());
            }
            Amf::Flag(flag) => out.extend_from_slice(&[1, *flag as u8]),
            Amf::Text(text) => {
                out.push(2);
                out.extend_from_slice(&(text.len() as u16).to_be_bytes());
                out.extend_from_slice(text.as_bytes());
            }
            Amf::Null => out.push(5),
            Amf::Object(fields) => {
                out.push(3);
                for (name, value) in fields {
                    out.extend_from_slice(&(name.len() as u16).to_be_bytes());
                    out.extend_from_slice(name.as_bytes());
                    value.write(out);
                }
                out.extend_from_slice(&[0, 0, 9]);
            }
        }
    }

    /// Reads one value and moves `data` past it. `None` for what is cut short or
    /// of a kind servers do not send in answers.
    fn read(data: &mut &[u8]) -> Option<Amf> {
        let (&kind, rest) = data.split_first()?;
        *data = rest;
        let text = |data: &mut &[u8]| {
            let length = u16::from_be_bytes([*data.first()?, *data.get(1)?]) as usize;
            let text = String::from_utf8_lossy(data.get(2..2 + length)?).into_owned();
            *data = &data[2 + length..];
            Some(text)
        };
        match kind {
            0 => {
                let number = f64::from_be_bytes(data.get(..8)?.try_into().ok()?);
                *data = &data[8..];
                Some(Amf::Number(number))
            }
            1 => {
                let flag = *data.first()? != 0;
                *data = &data[1..];
                Some(Amf::Flag(flag))
            }
            2 => text(data).map(Amf::Text),
            5 | 6 => Some(Amf::Null),
            // An object, or the same with a count in front ("ECMA array").
            3 | 8 => {
                if kind == 8 {
                    *data = data.get(4..)?;
                }
                let mut fields = Vec::new();
                loop {
                    let name = text(data)?;
                    if name.is_empty() {
                        *data = data.get(1..)?;
                        return Some(Amf::Object(fields));
                    }
                    fields.push((name, Amf::read(data)?));
                }
            }
            _ => None,
        }
    }

    fn field(&self, name: &str) -> Option<&Amf> {
        match self {
            Amf::Object(fields) => fields.iter().find(|(field, _)| field == name).map(|(_, value)| value),
            _ => None,
        }
    }
}

fn text(value: &str) -> Amf {
    Amf::Text(value.to_owned())
}

/// A command: its name, its number, and what goes with it.
fn command(name: &str, number: f64, rest: &[Amf]) -> Vec<u8> {
    let mut out = Vec::new();
    text(name).write(&mut out);
    Amf::Number(number).write(&mut out);
    rest.iter().for_each(|value| value.write(&mut out));
    out
}

/// One message, cut into chunks as the protocol wants: a header, then the
/// content in pieces of `chunk` bytes with a one-byte marker between them.
/// Times past 4.6 hours do not fit the header's three bytes and are written out
/// in full after it, and again after every marker.
fn chunked(lane: u8, kind: u8, stream: u32, time: u32, content: &[u8], chunk: usize) -> Vec<u8> {
    let long = time >= 0xFF_FFFF;
    let mut out = Vec::with_capacity(content.len() + 16 + content.len() / chunk * 5);
    out.push(lane);
    out.extend_from_slice(&if long { 0xFF_FFFF } else { time }.to_be_bytes()[1..]);
    out.extend_from_slice(&(content.len() as u32).to_be_bytes()[1..]);
    out.push(kind);
    out.extend_from_slice(&stream.to_le_bytes());
    for (n, piece) in content.chunks(chunk).enumerate() {
        if n > 0 {
            out.push(0xC0 | lane);
        }
        if long {
            out.extend_from_slice(&time.to_be_bytes());
        }
        out.extend_from_slice(piece);
    }
    out
}

/// Puts the server's chunks back together into messages.
struct Incoming {
    socket: TcpStream,
    chunk: usize,
    /// For each lane: the newest header seen on it (time field, length, kind) and
    /// the content gathered so far.
    lanes: HashMap<u32, (u32, usize, u8, Vec<u8>)>,
}

impl Incoming {
    fn bytes<const N: usize>(&mut self) -> io::Result<[u8; N]> {
        let mut bytes = [0; N];
        self.socket.read_exact(&mut bytes)?;
        Ok(bytes)
    }

    /// The next whole message: its kind and its content.
    fn message(&mut self) -> io::Result<(u8, Vec<u8>)> {
        loop {
            let [first] = self.bytes::<1>()?;
            let lane = match first & 0x3F {
                0 => 64 + self.bytes::<1>()?[0] as u32,
                1 => {
                    let [low, high] = self.bytes::<2>()?;
                    64 + low as u32 + 256 * high as u32
                }
                lane => lane as u32,
            };
            let (mut time, mut length, mut kind, mut content) = self.lanes.remove(&lane).unwrap_or_default();
            // How much of a header a chunk carries: all of it, no stream number, the time only, or nothing.
            let form = first >> 6;
            if form < 3 {
                let [a, b, c] = self.bytes::<3>()?;
                time = u32::from_be_bytes([0, a, b, c]);
            }
            if form < 2 {
                let [a, b, c, of] = self.bytes::<4>()?;
                (length, kind) = (u32::from_be_bytes([0, a, b, c]) as usize, of);
            }
            if form == 0 {
                self.bytes::<4>()?;
            }
            if time == 0xFF_FFFF {
                self.bytes::<4>()?;
            }
            let more = (length - content.len().min(length)).min(self.chunk);
            let from = content.len();
            content.resize(from + more, 0);
            self.socket.read_exact(&mut content[from..])?;
            if content.len() < length {
                self.lanes.insert(lane, (time, length, kind, content));
                continue;
            }
            self.lanes.insert(lane, (time, length, kind, Vec::new()));
            // "From now on my chunks are this long."
            if kind == 1 && content.len() >= 4 {
                self.chunk = (u32::from_be_bytes([content[0], content[1], content[2], content[3]]) & 0x7FFF_FFFF).max(1) as usize;
                continue;
            }
            return Ok((kind, content));
        }
    }

    /// Waits for the answer to command `number`, or for a status report, and
    /// returns what came with it. A refusal is an error in the server's words.
    fn answer(&mut self, number: f64) -> io::Result<Vec<Amf>> {
        loop {
            let (kind, content) = self.message()?;
            if kind != 20 {
                continue;
            }
            let mut data = content.as_slice();
            let (Some(Amf::Text(name)), Some(Amf::Number(to))) = (Amf::read(&mut data), Amf::read(&mut data)) else { continue };
            let values: Vec<Amf> = std::iter::from_fn(|| Amf::read(&mut data)).collect();
            let said = |field: &str| values.iter().find_map(|value| value.field(field)).and_then(|value| if let Amf::Text(text) = value { Some(text.clone()) } else { None });
            if name == "_error" || said("level").as_deref() == Some("error") {
                return Err(io::Error::other(said("description").or(said("code")).unwrap_or("the server refused".to_owned())));
            }
            if (name == "_result" && to == number) || (name == "onStatus" && number == 0.0) {
                return Ok(values);
            }
        }
    }
}

/// What the stream's thread is sent.
enum Feed {
    /// The video as it will come: its description, its size, its frame rate, its bit rate.
    Format(VideoFormat, u32, u32),
    Packet(Packet),
    /// The server asked "are you there?": these four bytes go back to it.
    Pong([u8; 4]),
    Stop,
}

/// What the engine reads of a running stream.
#[derive(Default)]
pub struct Health {
    /// Connected and being taken by the server.
    pub live: AtomicBool,
    pub bytes: AtomicU64,
    /// Pictures skipped because the network could not keep up.
    pub skipped: AtomicU64,
    /// The server could not be reached, time after time: the stream is over.
    pub gave_up: AtomicBool,
    /// The time of the newest packet handed over, to tell how far the thread is behind.
    newest: AtomicI64,
}

pub struct Stream {
    feed: Sender<Feed>,
    pub health: Arc<Health>,
    pub since: Instant,
    thread: Option<JoinHandle<()>>,
}

impl Stream {
    /// Starts streaming to `url` (`rtmp://host/app`) with the service's stream
    /// key. Connecting happens on the stream's own thread; if it fails for good,
    /// the user is told through `shared`. An address that cannot be read is
    /// refused here.
    pub fn start(url: &str, key: &str, shared: Arc<Shared>) -> Result<Self, String> {
        let to = address(url).ok_or("A stream's address looks like rtmp://server/app. Secure ones (rtmps://) are not supported yet")?;
        if key.trim().is_empty() {
            return Err("The stream key is missing".to_owned());
        }
        let (feed, inbox) = channel();
        let health = Arc::new(Health::default());
        let (for_thread, key, pongs) = (health.clone(), key.trim().to_owned(), feed.clone());
        let thread = std::thread::Builder::new().name("glassview-stream".into()).spawn(move || run(to, key, inbox, pongs, shared, for_thread)).ok();
        Ok(Self { feed, health, since: Instant::now(), thread })
    }

    pub fn format(&self, video: &VideoFormat, fps: u32, bitrate: u32) {
        let _ = self.feed.send(Feed::Format(video.clone(), fps, bitrate));
    }

    /// Hands a packet to the stream. Never waits.
    pub fn send(&self, packet: &Packet) {
        // Only the picture and the first sound track, which is everything mixed.
        if matches!(packet.track, Track::Video | Track::Audio(0)) {
            self.health.newest.store(packet.pts, Relaxed);
            let _ = self.feed.send(Feed::Packet(packet.clone()));
        }
    }
}

impl Drop for Stream {
    fn drop(&mut self) {
        let _ = self.feed.send(Feed::Stop);
        if let Some(thread) = self.thread.take() {
            let _ = thread.join();
        }
    }
}

/// An open connection that the server has agreed to take a stream on.
struct Line {
    socket: TcpStream,
    /// The number the server gave the stream.
    stream: u32,
}

/// Closing our end wakes the thread that listens to the server, which holds the
/// same connection and would otherwise keep it open.
impl Drop for Line {
    fn drop(&mut self) {
        let _ = self.socket.shutdown(Shutdown::Both);
    }
}

/// Our chunks are this long: fewer markers than the 128 bytes the protocol starts with.
const CHUNK: usize = 4096;

impl Line {
    fn open(to: &Address, key: &str, pongs: &Sender<Feed>) -> io::Result<Self> {
        let place = (to.host.as_str(), to.port).to_socket_addrs()?.next().ok_or_else(|| io::Error::other("the server's name is not known"))?;
        let mut socket = TcpStream::connect_timeout(&place, Duration::from_secs(8))?;
        socket.set_nodelay(true)?;
        socket.set_read_timeout(Some(Duration::from_secs(10)))?;
        socket.set_write_timeout(Some(Duration::from_secs(10)))?;
        // The greeting: version 3 and 1536 bytes of anything; the server's
        // 1536 bytes go back to it, and its echo of ours is read and dropped.
        let mut hello = [0u8; 1537];
        hello[0] = 3;
        let mut seed = Instant::now().elapsed().subsec_nanos() | 1;
        for byte in &mut hello[9..] {
            seed = seed.wrapping_mul(1_664_525).wrapping_add(1_013_904_223);
            *byte = (seed >> 24) as u8;
        }
        socket.write_all(&hello)?;
        let mut theirs = [0u8; 1537];
        socket.read_exact(&mut theirs)?;
        socket.write_all(&theirs[1..])?;
        socket.read_exact(&mut [0u8; 1536])?;

        let mut incoming = Incoming { socket: socket.try_clone()?, chunk: 128, lanes: HashMap::new() };
        let url = format!("rtmp://{}:{}/{}", to.host, to.port, to.app);
        let about = Amf::Object(vec![("app".into(), text(&to.app)), ("type".into(), text("nonprivate")), ("flashVer".into(), text("FMLE/3.0 (compatible; Glassview)")), ("tcUrl".into(), text(&url))]);
        socket.write_all(&chunked(3, 20, 0, 0, &command("connect", 1.0, &[about]), 128))?;
        incoming.answer(1.0)?;
        socket.write_all(&chunked(2, 1, 0, 0, &(CHUNK as u32).to_be_bytes(), 128))?;
        socket.write_all(&chunked(3, 20, 0, 0, &command("releaseStream", 2.0, &[Amf::Null, text(key)]), CHUNK))?;
        socket.write_all(&chunked(3, 20, 0, 0, &command("FCPublish", 3.0, &[Amf::Null, text(key)]), CHUNK))?;
        socket.write_all(&chunked(3, 20, 0, 0, &command("createStream", 4.0, &[Amf::Null]), CHUNK))?;
        let made = incoming.answer(4.0)?;
        let stream = made.iter().rev().find_map(|value| if let Amf::Number(number) = value { Some(*number as u32) } else { None }).unwrap_or(1);
        socket.write_all(&chunked(4, 20, stream, 0, &command("publish", 5.0, &[Amf::Null, text(key), text("live")]), CHUNK))?;
        incoming.answer(0.0)?;

        // From here on the server only talks to check on us. Its "are you
        // there?" is passed to the sending thread, which answers it.
        incoming.socket.set_read_timeout(None)?;
        let pongs = pongs.clone();
        std::thread::spawn(move || {
            while let Ok((kind, content)) = incoming.message() {
                if kind == 4 && content.len() >= 6 && content[..2] == [0, 6] && pongs.send(Feed::Pong([content[2], content[3], content[4], content[5]])).is_err() {
                    break;
                }
            }
        });
        Ok(Self { socket, stream })
    }

    fn send(&mut self, lane: u8, kind: u8, time: u32, content: &[u8]) -> io::Result<usize> {
        let bytes = chunked(lane, kind, self.stream, time, content, CHUNK);
        self.socket.write_all(&bytes)?;
        Ok(bytes.len())
    }
}

/// The stream's thread: connects, then turns each packet into the FLV form RTMP
/// carries and sends it. Ends when told to stop, or when the connection cannot
/// be made five times in a row.
fn run(to: Address, key: String, inbox: Receiver<Feed>, pongs: Sender<Feed>, shared: Arc<Shared>, health: Arc<Health>) {
    let mut line: Option<Line> = None;
    let mut format: Option<(VideoFormat, u32, u32)> = None;
    // The time of the keyframe the stream (or this connection) began with.
    let mut began: Option<i64> = None;
    // Pictures are being passed over because the network fell behind.
    let mut behind = false;
    let (mut failures, mut retry) = (0, Instant::now());
    for feed in inbox {
        let packet = match feed {
            Feed::Stop => break,
            Feed::Format(video, fps, bitrate) => {
                format = Some((video, fps, bitrate));
                continue;
            }
            Feed::Pong(stamp) => {
                if let Some(open) = &mut line {
                    let _ = open.socket.write_all(&chunked(2, 4, 0, 0, &[0, 7, stamp[0], stamp[1], stamp[2], stamp[3]], CHUNK));
                }
                continue;
            }
            Feed::Packet(packet) => packet,
        };
        let Some((video, fps, bitrate)) = &format else { continue };
        if line.is_none() && Instant::now() >= retry {
            match Line::open(&to, &key, &pongs) {
                Ok(open) => (line, began) = (Some(open), None),
                Err(why) => {
                    failures += 1;
                    retry = Instant::now() + Duration::from_secs(3);
                    if failures >= 5 {
                        shared.fail(format!("The stream has ended: {} could not be reached ({why})", to.host));
                        health.gave_up.store(true, Relaxed);
                        break;
                    }
                }
            }
        }
        let Some(open) = &mut line else { continue };
        let picture = packet.track == Track::Video;
        // More than two seconds behind: the network is not keeping up. Skip to the next keyframe.
        if began.is_some() && picture && health.newest.load(Relaxed) - packet.pts > 2 * SECOND {
            (began, behind) = (None, true);
        }
        let sent = (|| -> io::Result<usize> {
            let mut bytes = 0;
            if began.is_none() {
                if !(picture && packet.key) {
                    // Waiting for a first keyframe is not a loss; catching up is.
                    if picture && behind {
                        health.skipped.fetch_add(1, Relaxed);
                    }
                    return Ok(0);
                }
                behind = false;
                // A connection starts with what the stream is, then how to decode its picture and its sound.
                let about = Amf::Object(vec![
                    ("width".into(), Amf::Number(video.size.0 as f64)),
                    ("height".into(), Amf::Number(video.size.1 as f64)),
                    ("framerate".into(), Amf::Number(*fps as f64)),
                    ("videocodecid".into(), Amf::Number(7.0)),
                    ("videodatarate".into(), Amf::Number(*bitrate as f64 / 1000.0)),
                    ("audiocodecid".into(), Amf::Number(10.0)),
                    ("audiosamplerate".into(), Amf::Number(48_000.0)),
                    ("stereo".into(), Amf::Flag(true)),
                    ("encoder".into(), text("Glassview")),
                ]);
                let mut note = Vec::new();
                text("@setDataFrame").write(&mut note);
                text("onMetaData").write(&mut note);
                about.write(&mut note);
                bytes += open.send(4, 18, 0, &note)?;
                bytes += open.send(6, 9, 0, &[&[0x17, 0, 0, 0, 0][..], &avc_config(&video.header)].concat())?;
                // AAC, 48 kHz, stereo.
                bytes += open.send(5, 8, 0, &[0xAF, 0, 0x11, 0x90])?;
                began = Some(packet.pts);
            }
            let time = ((packet.pts - began.unwrap_or(packet.pts)).max(0) / (SECOND / 1000)) as u32;
            if picture {
                // Each unit with its length in front instead of a start code.
                let mut tag = vec![if packet.key { 0x17 } else { 0x27 }, 1, 0, 0, 0];
                for unit in units(&packet.data) {
                    tag.extend_from_slice(&(unit.len() as u32).to_be_bytes());
                    tag.extend_from_slice(unit);
                }
                bytes += open.send(6, 9, time, &tag)?;
            } else {
                bytes += open.send(5, 8, time, &[&[0xAF, 1][..], &packet.data].concat())?;
            }
            Ok(bytes)
        })();
        match sent {
            Ok(bytes) => {
                if bytes > 0 {
                    failures = 0;
                    health.live.store(true, Relaxed);
                    health.bytes.fetch_add(bytes as u64, Relaxed);
                }
            }
            // The connection broke: make it again, and go on from the next keyframe.
            Err(_) => {
                (line, began) = (None, None);
                health.live.store(false, Relaxed);
                retry = Instant::now() + Duration::from_secs(1);
            }
        }
    }
    // Tell the server the stream is over, so that it closes it cleanly for its viewers.
    if let Some(open) = &mut line {
        let stream = open.stream;
        let _ = open.send(3, 20, 0, &command("FCUnpublish", 6.0, &[Amf::Null, text(&key)]));
        let _ = open.send(3, 20, 0, &command("deleteStream", 7.0, &[Amf::Null, Amf::Number(stream as f64)]));
    }
    health.live.store(false, Relaxed);
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn addresses_are_taken_apart() {
        assert_eq!(address("rtmp://live.twitch.tv/app"), Some(Address { host: "live.twitch.tv".into(), port: 1935, app: "app".into() }));
        assert_eq!(address(" rtmp://127.0.0.1:19350/live/extra/ "), Some(Address { host: "127.0.0.1".into(), port: 19350, app: "live/extra".into() }));
        for bad in ["rtmps://live.twitch.tv/app", "live.twitch.tv/app", "rtmp://host", "rtmp://host/", "rtmp://:1935/app", "rtmp://host:port/app"] {
            assert_eq!(address(bad), None, "{bad}");
        }
    }

    #[test]
    fn commands_are_written_and_read_back() {
        let about = Amf::Object(vec![("app".into(), text("live")), ("rate".into(), Amf::Number(60.0)), ("on".into(), Amf::Flag(true)), ("inner".into(), Amf::Object(vec![("none".into(), Amf::Null)]))]);
        let written = command("connect", 1.0, &[about.clone(), Amf::Null]);
        // The name: a 2, its length in two bytes, its letters.
        assert_eq!(&written[..10], &[2, 0, 7, b'c', b'o', b'n', b'n', b'e', b'c', b't']);
        let mut data = written.as_slice();
        let read: Vec<Amf> = std::iter::from_fn(|| Amf::read(&mut data)).collect();
        assert_eq!(read, [text("connect"), Amf::Number(1.0), about, Amf::Null]);
        assert!(data.is_empty());
        assert_eq!(read[2].field("app"), Some(&text("live")));
        // Cut short, a value is not read at all.
        assert_eq!(Amf::read(&mut &written[..5]), None);
    }

    #[test]
    fn a_message_is_cut_into_chunks() {
        let content: Vec<u8> = (0..10).collect();
        // Lane 6, a video message (9) of stream 1 at 0x010203 ms, in chunks of 4.
        let bytes = chunked(6, 9, 1, 0x01_0203, &content, 4);
        assert_eq!(bytes, [&[6, 1, 2, 3, 0, 0, 10, 9, 1, 0, 0, 0][..], &[0, 1, 2, 3], &[0xC6, 4, 5, 6, 7], &[0xC6, 8, 9]].concat());
        // Past 4.6 hours the time is written in full, after the header and after every marker.
        let late = chunked(6, 9, 1, 0x0100_0000, &content[..6], 4);
        assert_eq!(late, [&[6, 0xFF, 0xFF, 0xFF, 0, 0, 6, 9, 1, 0, 0, 0][..], &[1, 0, 0, 0], &[0, 1, 2, 3], &[0xC6, 1, 0, 0, 0], &[4, 5]].concat());
    }
}
