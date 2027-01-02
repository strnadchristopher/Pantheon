//! A small native RFB (VNC) client for the agent's screen.
//!
//! The gateway's `/api/display/ws` bridge splices the bot's Xvnc into a WebSocket as raw RFB and
//! filters input by the screen lease (`bots/desktop/rfb_filter.py`): every viewer watches, only the
//! lease holder's keyboard and pointer reach the screen. This module is the native half: a sans-IO
//! [`Decoder`] (bytes in, framebuffer + replies out) and [`open`], which runs it over a WebSocket on
//! its own thread and hands the UI the latest complete frame.
//!
//! It speaks RFB 3.8 with security type None (all Xvnc offers behind the 0600 socket), asks for a
//! 32-bit little-endian true-colour format whose bytes are B, G, R, X (the order GPUI's textures
//! use), and negotiates Tight (pictures as JPEG, text and flat areas lossless) with ZRLE, CopyRect
//! and Raw for servers without it, plus the DesktopSize and
//! ExtendedDesktopSize pseudo-encodings so a resize of the bot's screen follows through. Xvnc draws
//! the pointer into the framebuffer because the cursor pseudo-encoding is not offered.

use std::{
    sync::{Arc, Mutex},
    time::{Duration, Instant},
};

const ENC_RAW: i32 = 0;
const ENC_COPY_RECT: i32 = 1;
const ENC_TIGHT: i32 = 7;
const ENC_ZRLE: i32 = 16;
/// JPEG quality 7 of 9 and compression level 1 of 9: a moving page stays smooth on a busy host.
const TIGHT_QUALITY: i32 = -25;
const TIGHT_EFFORT: i32 = -255;
const ENC_DESKTOP_SIZE: i32 = -223;
const ENC_LAST_RECT: i32 = -224;
const ENC_EXTENDED_DESKTOP_SIZE: i32 = -308;
/// The encodings this client asks for, in preference order.
pub const ENCODINGS: [i32; 9] = [
    ENC_TIGHT,
    ENC_ZRLE,
    ENC_COPY_RECT,
    ENC_RAW,
    ENC_DESKTOP_SIZE,
    ENC_EXTENDED_DESKTOP_SIZE,
    ENC_LAST_RECT,
    TIGHT_QUALITY,
    TIGHT_EFFORT,
];
/// Largest framebuffer side accepted from a server (8K is plenty; protects the allocation).
const MAX_SIDE: u16 = 8192;
const MAX_PIXELS: usize = 8192 * 4096;
const MAX_RECT_BYTES: usize = MAX_PIXELS * 4 + (4 << 20);
const MAX_SERVER_TEXT: usize = 256 << 10;
const WS_CHUNK: usize = 1 << 20;

fn valid_size(w: u16, h: u16) -> bool {
    w > 0
        && h > 0
        && w <= MAX_SIDE
        && h <= MAX_SIDE
        && usize::from(w) * usize::from(h) <= MAX_PIXELS
}

/// BGRA framebuffer (alpha always 255).
#[derive(Clone, Debug, Default, PartialEq)]
pub struct Framebuffer {
    pub width: u16,
    pub height: u16,
    pub data: Vec<u8>,
}

impl Framebuffer {
    fn new(width: u16, height: u16) -> Self {
        let mut data = vec![0u8; width as usize * height as usize * 4];
        for px in data.chunks_exact_mut(4) {
            px[3] = 255;
        }
        Self {
            width,
            height,
            data,
        }
    }

    fn contains(&self, x: u16, y: u16, w: u16, h: u16) -> bool {
        x as u32 + w as u32 <= self.width as u32 && y as u32 + h as u32 <= self.height as u32
    }

    fn put(&mut self, x: usize, y: usize, bgr: [u8; 3]) {
        let i = (y * self.width as usize + x) * 4;
        self.data[i..i + 3].copy_from_slice(&bgr);
    }

    fn copy_rect(&mut self, sx: u16, sy: u16, dx: u16, dy: u16, w: u16, h: u16) {
        let stride = self.width as usize * 4;
        let row = w as usize * 4;
        for index in 0..h as usize {
            let r = if dy > sy {
                h as usize - 1 - index
            } else {
                index
            };
            let from = (sy as usize + r) * stride + sx as usize * 4;
            let to = (dy as usize + r) * stride + dx as usize * 4;
            self.data.copy_within(from..from + row, to);
        }
    }
}

/// A message for the server, as the viewer sends it.
#[derive(Clone, PartialEq, Eq)]
#[cfg_attr(test, derive(Debug))]
pub enum Input {
    /// Button mask bit 0 left, 1 middle, 2 right, 3/4 wheel up/down, 5/6 wheel left/right.
    Pointer {
        x: u16,
        y: u16,
        buttons: u8,
    },
    Key {
        keysym: u32,
        down: bool,
    },
    /// The viewer's clipboard, as Latin-1: all this message can carry.
    CutText(Vec<u8>),
}

impl Input {
    /// `text` as clipboard bytes, or None when the message cannot carry it.
    pub fn cut_text(text: &str) -> Option<Self> {
        let bytes: Option<Vec<u8>> = text.chars().map(|c| u8::try_from(c as u32).ok()).collect();
        bytes
            .filter(|bytes| bytes.len() <= MAX_SERVER_TEXT)
            .map(Self::CutText)
    }

    pub fn encode(self) -> Vec<u8> {
        match self {
            Input::Pointer { x, y, buttons } => {
                let mut m = vec![5, buttons];
                m.extend_from_slice(&x.to_be_bytes());
                m.extend_from_slice(&y.to_be_bytes());
                m
            }
            Input::Key { keysym, down } => {
                let mut m = vec![4, down as u8, 0, 0];
                m.extend_from_slice(&keysym.to_be_bytes());
                m
            }
            Input::CutText(text) => {
                let mut m = vec![6, 0, 0, 0];
                m.extend_from_slice(&(text.len() as u32).to_be_bytes());
                m.extend_from_slice(&text);
                m
            }
        }
    }
}

#[derive(Clone, PartialEq, Eq)]
#[cfg_attr(test, derive(Debug))]
pub enum Event {
    /// The handshake finished: the screen is `width`×`height`.
    Ready {
        width: u16,
        height: u16,
        name: String,
    },
    /// A framebuffer update finished.
    Frame,
    Resized {
        width: u16,
        height: u16,
    },
    Bell,
    /// Something was copied on the screen.
    CutText(String),
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum State {
    Version,
    SecurityTypes,
    SecurityResult,
    ServerInit,
    Message,
    /// Inside a FramebufferUpdate: `left` rectangles to go (u16::MAX = until LastRect).
    Rects {
        left: u16,
    },
}

/// The client side of an RFB session without any I/O. [`Decoder::feed`] takes bytes in whatever
/// pieces the transport delivers; bytes to send back accumulate in [`Decoder::take_output`].
pub struct Decoder {
    state: State,
    buf: Vec<u8>,
    out: Vec<u8>,
    pub fb: Framebuffer,
    zlib: flate2::Decompress,
    zrle: Vec<u8>,
    tight: [flate2::Decompress; 4],
    /// A resize asked for a full (non-incremental) refresh on the next request.
    full_refresh: bool,
}

#[derive(Debug, PartialEq, Eq)]
pub struct ProtocolError(pub String);

impl std::fmt::Display for ProtocolError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str(&self.0)
    }
}

fn err<T>(why: impl Into<String>) -> Result<T, ProtocolError> {
    Err(ProtocolError(why.into()))
}

fn u16_at(b: &[u8], i: usize) -> u16 {
    u16::from_be_bytes([b[i], b[i + 1]])
}

fn u32_at(b: &[u8], i: usize) -> u32 {
    u32::from_be_bytes([b[i], b[i + 1], b[i + 2], b[i + 3]])
}

impl Default for Decoder {
    fn default() -> Self {
        Self::new()
    }
}

impl Decoder {
    pub fn new() -> Self {
        Self {
            state: State::Version,
            buf: Vec::new(),
            out: Vec::new(),
            fb: Framebuffer::default(),
            zlib: flate2::Decompress::new(true),
            zrle: Vec::new(),
            tight: std::array::from_fn(|_| flate2::Decompress::new(true)),
            full_refresh: false,
        }
    }

    pub fn take_output(&mut self) -> Vec<u8> {
        std::mem::take(&mut self.out)
    }

    pub fn ready(&self) -> bool {
        matches!(self.state, State::Message | State::Rects { .. })
    }

    /// Ask for the next update: incremental unless the screen changed size.
    pub fn request_update(&mut self) {
        let incremental = !std::mem::take(&mut self.full_refresh);
        self.out
            .extend_from_slice(&[3, incremental as u8, 0, 0, 0, 0]);
        self.out.extend_from_slice(&self.fb.width.to_be_bytes());
        self.out.extend_from_slice(&self.fb.height.to_be_bytes());
    }

    pub fn feed(&mut self, bytes: &[u8]) -> Result<Vec<Event>, ProtocolError> {
        if bytes.len() > MAX_RECT_BYTES + WS_CHUNK - self.buf.len() {
            return err("RFB receive buffer too large");
        }
        let mut buf = std::mem::take(&mut self.buf);
        buf.extend_from_slice(bytes);
        let mut events = Vec::new();
        let mut at = 0;
        let result = loop {
            match self.step(&buf[at..], &mut events) {
                Ok(Some(used)) => at += used,
                Ok(None) => break Ok(events),
                Err(e) => break Err(e),
            }
        };
        buf.drain(..at);
        self.buf = buf;
        result
    }

    /// Parse one unit at the front of `b`; `None` waits for more bytes.
    fn step(&mut self, b: &[u8], events: &mut Vec<Event>) -> Result<Option<usize>, ProtocolError> {
        match self.state {
            State::Version => {
                if b.len() < 12 {
                    return Ok(None);
                }
                if &b[..4] != b"RFB " {
                    return err("not an RFB server");
                }
                let minor = std::str::from_utf8(&b[8..11])
                    .ok()
                    .and_then(|m| m.parse::<u16>().ok())
                    .unwrap_or(0);
                if &b[4..8] != b"003." || minor < 8 {
                    return err("the screen speaks an RFB version older than 3.8");
                }
                self.out.extend_from_slice(b"RFB 003.008\n");
                self.state = State::SecurityTypes;
                Ok(Some(12))
            }
            State::SecurityTypes => {
                let Some(&n) = b.first() else { return Ok(None) };
                if n == 0 {
                    return err("the screen refused the connection");
                }
                if b.len() < 1 + n as usize {
                    return Ok(None);
                }
                if !b[1..1 + n as usize].contains(&1) {
                    return err("the screen asks for a password this viewer does not have");
                }
                self.out.push(1);
                self.state = State::SecurityResult;
                Ok(Some(1 + n as usize))
            }
            State::SecurityResult => {
                if b.len() < 4 {
                    return Ok(None);
                }
                if u32_at(b, 0) != 0 {
                    return err("the screen refused the connection");
                }
                self.out.push(1); // ClientInit: shared, so the agent and others keep their views
                self.state = State::ServerInit;
                Ok(Some(4))
            }
            State::ServerInit => {
                if b.len() < 24 {
                    return Ok(None);
                }
                let (width, height) = (u16_at(b, 0), u16_at(b, 2));
                if !valid_size(width, height) {
                    return err(format!("unusable screen size {width}x{height}"));
                }
                let len = u32_at(b, 20) as usize;
                if len > MAX_SERVER_TEXT {
                    return err("screen name too large");
                }
                if b.len() < 24 + len {
                    return Ok(None);
                }
                let name = String::from_utf8_lossy(&b[24..24 + len]).into_owned();
                self.fb = Framebuffer::new(width, height);
                // SetPixelFormat: 32 bpp, depth 24, little-endian, true colour, R<<16 G<<8 B.
                self.out.extend_from_slice(&[
                    0, 0, 0, 0, 32, 24, 0, 1, 0, 255, 0, 255, 0, 255, 16, 8, 0, 0, 0, 0,
                ]);
                self.out.extend_from_slice(&[2, 0]);
                self.out
                    .extend_from_slice(&(ENCODINGS.len() as u16).to_be_bytes());
                for e in ENCODINGS {
                    self.out.extend_from_slice(&e.to_be_bytes());
                }
                self.full_refresh = true;
                self.request_update();
                self.state = State::Message;
                events.push(Event::Ready {
                    width,
                    height,
                    name,
                });
                Ok(Some(24 + len))
            }
            State::Message => self.message(b, events),
            State::Rects { left } => {
                if b.len() < 12 {
                    return Ok(None);
                }
                let (x, y, w, h) = (u16_at(b, 0), u16_at(b, 2), u16_at(b, 4), u16_at(b, 6));
                let encoding = u32_at(b, 8) as i32;
                let Some(body) = self.rect(&b[12..], x, y, w, h, encoding, events)? else {
                    return Ok(None);
                };
                let last = encoding == ENC_LAST_RECT || left == 1;
                if last {
                    self.state = State::Message;
                    events.push(Event::Frame);
                } else if left != u16::MAX {
                    self.state = State::Rects { left: left - 1 };
                }
                Ok(Some(12 + body))
            }
        }
    }

    /// Parse one server message header at the front of `b`; `None` waits for more bytes.
    fn message(
        &mut self,
        b: &[u8],
        events: &mut Vec<Event>,
    ) -> Result<Option<usize>, ProtocolError> {
        let Some(&kind) = b.first() else {
            return Ok(None);
        };
        match kind {
            0 => {
                if b.len() < 4 {
                    return Ok(None);
                }
                let n = u16_at(b, 2);
                if n == 0 {
                    events.push(Event::Frame);
                } else {
                    self.state = State::Rects { left: n };
                }
                Ok(Some(4))
            }
            1 => {
                if b.len() < 6 || b.len() < 6 + 6 * u16_at(b, 4) as usize {
                    return Ok(None);
                }
                Ok(Some(6 + 6 * u16_at(b, 4) as usize))
            }
            2 => {
                events.push(Event::Bell);
                Ok(Some(1))
            }
            3 => {
                if b.len() < 8 {
                    return Ok(None);
                }
                let len = (u32_at(b, 4) as i32).unsigned_abs() as usize;
                if len > MAX_SERVER_TEXT {
                    return err("clipboard message too large");
                }
                if b.len() < 8 + len {
                    return Ok(None);
                }
                // A negative length is the extended clipboard, which this viewer never asks for.
                if u32_at(b, 4) as i32 > 0 {
                    events.push(Event::CutText(
                        b[8..8 + len].iter().copied().map(char::from).collect(),
                    ));
                }
                Ok(Some(8 + len))
            }
            150 => Ok(Some(1)),
            248 => {
                if b.len() < 9 || b.len() < 9 + b[8] as usize {
                    return Ok(None);
                }
                Ok(Some(9 + b[8] as usize))
            }
            other => err(format!("unknown RFB server message {other}")),
        }
    }

    /// Apply one rectangle whose payload starts at `b`; returns the payload length, or None to wait.
    #[allow(clippy::too_many_arguments)]
    fn rect(
        &mut self,
        b: &[u8],
        x: u16,
        y: u16,
        w: u16,
        h: u16,
        encoding: i32,
        events: &mut Vec<Event>,
    ) -> Result<Option<usize>, ProtocolError> {
        let need = |n: usize| if b.len() < n { None } else { Some(n) };
        match encoding {
            ENC_RAW => {
                if !self.fb.contains(x, y, w, h) {
                    return err("raw rectangle outside the screen");
                }
                let len = w as usize * h as usize * 4;
                if b.len() < len {
                    return Ok(None);
                }
                let stride = self.fb.width as usize * 4;
                for r in 0..h as usize {
                    let src = &b[r * w as usize * 4..(r + 1) * w as usize * 4];
                    let at = (y as usize + r) * stride + x as usize * 4;
                    let dst = &mut self.fb.data[at..at + w as usize * 4];
                    dst.copy_from_slice(src);
                    for px in dst.chunks_exact_mut(4) {
                        px[3] = 255;
                    }
                }
                Ok(Some(len))
            }
            ENC_COPY_RECT => {
                let Some(n) = need(4) else { return Ok(None) };
                let (sx, sy) = (u16_at(b, 0), u16_at(b, 2));
                if !self.fb.contains(x, y, w, h) || !self.fb.contains(sx, sy, w, h) {
                    return err("copy rectangle outside the screen");
                }
                self.fb.copy_rect(sx, sy, x, y, w, h);
                Ok(Some(n))
            }
            ENC_ZRLE => {
                if !self.fb.contains(x, y, w, h) {
                    return err("ZRLE rectangle outside the screen");
                }
                if b.len() < 4 {
                    return Ok(None);
                }
                let len = u32_at(b, 0) as usize;
                if len > MAX_RECT_BYTES - 16 {
                    return err("compressed ZRLE rectangle too large");
                }
                if b.len() < 4 + len {
                    return Ok(None);
                }
                let mut data = std::mem::take(&mut self.zrle);
                data.clear();
                let tiles = usize::from(w).div_ceil(64) * usize::from(h).div_ceil(64);
                let limit = usize::from(w) * usize::from(h) * 4 + tiles * (127 * 3 + 1);
                inflate(&mut self.zlib, &b[4..4 + len], &mut data, limit)?;
                let applied = zrle(&mut self.fb, &data, x, y, w, h);
                self.zrle = data;
                applied?;
                Ok(Some(4 + len))
            }
            ENC_TIGHT => {
                if !self.fb.contains(x, y, w, h) {
                    return err("Tight rectangle outside the screen");
                }
                tight(&mut self.fb, &mut self.tight, b, x, y, w, h)
            }
            ENC_DESKTOP_SIZE => {
                self.resize(w, h, events)?;
                Ok(Some(0))
            }
            ENC_EXTENDED_DESKTOP_SIZE => {
                let Some(&screens) = b.first() else {
                    return Ok(None);
                };
                let Some(n) = need(4 + 16 * screens as usize) else {
                    return Ok(None);
                };
                // y carries the status of a SetDesktopSize reply: only a success (or a server-side
                // change, status 0) moves the framebuffer.
                if y == 0 {
                    self.resize(w, h, events)?;
                }
                Ok(Some(n))
            }
            ENC_LAST_RECT => Ok(Some(0)),
            other => err(format!(
                "the screen used encoding {other}, which was not asked for"
            )),
        }
    }

    fn resize(&mut self, w: u16, h: u16, events: &mut Vec<Event>) -> Result<(), ProtocolError> {
        if !valid_size(w, h) {
            return err(format!("unusable screen size {w}x{h}"));
        }
        if (w, h) != (self.fb.width, self.fb.height) {
            self.fb = Framebuffer::new(w, h);
            self.full_refresh = true;
            events.push(Event::Resized {
                width: w,
                height: h,
            });
        }
        Ok(())
    }
}

fn inflate(
    z: &mut flate2::Decompress,
    mut input: &[u8],
    out: &mut Vec<u8>,
    limit: usize,
) -> Result<(), ProtocolError> {
    // Rectangles share one zlib stream. Bound the inflated bytes by the rectangle's
    // worst tile encoding (allow a full palette and a separate run for every pixel).
    let mut chunk = [0; 16 * 1024];
    loop {
        let before_in = z.total_in();
        let before_out = z.total_out();
        let status = z
            .decompress(input, &mut chunk, flate2::FlushDecompress::Sync)
            .map_err(|_| ProtocolError("corrupt ZRLE data".into()))?;
        let used = (z.total_in() - before_in) as usize;
        let made = (z.total_out() - before_out) as usize;
        if out.len() + made > limit || status == flate2::Status::StreamEnd {
            return err("invalid ZRLE stream or rectangle size");
        }
        out.extend_from_slice(&chunk[..made]);
        input = &input[used..];
        if input.is_empty() && made < chunk.len() {
            return Ok(());
        }
        if used == 0 && made == 0 {
            return err("ZRLE data stalled");
        }
    }
}

/// A Tight length: 7 bits a byte, at most three bytes. `(length, bytes used)`.
fn tight_len(b: &[u8]) -> Option<(usize, usize)> {
    let mut len = 0;
    for i in 0..3 {
        let byte = usize::from(*b.get(i)?);
        if i == 2 {
            return Some((len | byte << 14, 3));
        }
        len |= (byte & 0x7f) << (7 * i);
        if byte & 0x80 == 0 {
            return Some((len, i + 1));
        }
    }
    None
}

/// Decode one Tight rectangle (pixels are R,G,B for this pixel format) at the front of `b`. Returns
/// the bytes it took, or None to wait for the rest; nothing is applied before all of it is here.
fn tight(
    fb: &mut Framebuffer,
    streams: &mut [flate2::Decompress; 4],
    b: &[u8],
    x: u16,
    y: u16,
    w: u16,
    h: u16,
) -> Result<Option<usize>, ProtocolError> {
    let (x, y, w, h) = (x as usize, y as usize, w as usize, h as usize);
    let Some(&control) = b.first() else {
        return Ok(None);
    };
    let reset = |streams: &mut [flate2::Decompress; 4]| {
        for (n, stream) in streams.iter_mut().enumerate() {
            if control & 1 << n != 0 {
                stream.reset(true);
            }
        }
    };
    let kind = control >> 4;
    if kind == 8 {
        if b.len() < 4 {
            return Ok(None);
        }
        reset(streams);
        for p in 0..w * h {
            fb.put(x + p % w, y + p / w, [b[3], b[2], b[1]]);
        }
        return Ok(Some(4));
    }
    if kind == 9 {
        let Some((len, used)) = tight_len(&b[1..]) else {
            return Ok(None);
        };
        let end = 1 + used + len;
        if b.len() < end {
            return Ok(None);
        }
        reset(streams);
        tight_jpeg(fb, &b[1 + used..end], x, y, w, h)?;
        return Ok(Some(end));
    }
    if kind > 7 {
        return err(format!("unknown Tight compression {kind}"));
    }
    let mut at = 1;
    let filter = if kind & 4 != 0 {
        let Some(&filter) = b.get(at) else {
            return Ok(None);
        };
        at += 1;
        filter
    } else {
        0
    };
    let mut palette = Vec::new();
    let size = match filter {
        0 | 2 => w * h * 3,
        1 => {
            let Some(&last) = b.get(at) else {
                return Ok(None);
            };
            let colours = last as usize + 1;
            at += 1;
            if b.len() < at + colours * 3 {
                return Ok(None);
            }
            palette.extend(
                b[at..at + colours * 3]
                    .chunks_exact(3)
                    .map(|c| [c[2], c[1], c[0]]),
            );
            at += colours * 3;
            if colours <= 2 {
                w.div_ceil(8) * h
            } else {
                w * h
            }
        }
        other => return err(format!("unknown Tight filter {other}")),
    };
    let mut inflated = Vec::new();
    let (data, end) = if size < 12 {
        if b.len() < at + size {
            return Ok(None);
        }
        reset(streams);
        (&b[at..at + size], at + size)
    } else {
        let Some((len, used)) = tight_len(&b[at..]) else {
            return Ok(None);
        };
        let start = at + used;
        if b.len() < start + len {
            return Ok(None);
        }
        reset(streams);
        inflate(
            &mut streams[(kind & 3) as usize],
            &b[start..start + len],
            &mut inflated,
            size,
        )?;
        if inflated.len() != size {
            return err("Tight data of the wrong size");
        }
        (&inflated[..], start + len)
    };
    tight_paint(fb, filter, &palette, data, (x, y, w, h))?;
    Ok(Some(end))
}

/// Undo a Tight filter and put the rectangle on the screen.
fn tight_paint(
    fb: &mut Framebuffer,
    filter: u8,
    palette: &[[u8; 3]],
    data: &[u8],
    (x, y, w, h): (usize, usize, usize, usize),
) -> Result<(), ProtocolError> {
    match filter {
        1 => {
            for p in 0..w * h {
                let (column, line) = (p % w, p / w);
                let index = if palette.len() <= 2 {
                    data[line * w.div_ceil(8) + column / 8] >> (7 - column % 8) & 1
                } else {
                    data[p]
                };
                let colour = *palette
                    .get(index as usize)
                    .ok_or_else(|| ProtocolError("Tight palette index out of range".into()))?;
                fb.put(x + column, y + line, colour);
            }
        }
        2 => {
            // Each pixel is the difference from left + up - up-left, clamped.
            let mut above = vec![[0u8; 3]; w];
            for line in 0..h {
                let (mut left, mut corner) = ([0u8; 3], [0u8; 3]);
                for (column, above) in above.iter_mut().enumerate() {
                    let d = &data[(line * w + column) * 3..][..3];
                    let pixel: [u8; 3] = std::array::from_fn(|c| {
                        let guess = i16::from(left[c]) + i16::from(above[c]) - i16::from(corner[c]);
                        (guess.clamp(0, 255) as u8).wrapping_add(d[c])
                    });
                    (corner, left) = (*above, pixel);
                    *above = pixel;
                    fb.put(x + column, y + line, [pixel[2], pixel[1], pixel[0]]);
                }
            }
        }
        _ => {
            for (p, c) in data.chunks_exact(3).enumerate() {
                fb.put(x + p % w, y + p / w, [c[2], c[1], c[0]]);
            }
        }
    }
    Ok(())
}

fn tight_jpeg(
    fb: &mut Framebuffer,
    jpeg: &[u8],
    x: usize,
    y: usize,
    w: usize,
    h: usize,
) -> Result<(), ProtocolError> {
    use zune_jpeg::{
        JpegDecoder,
        zune_core::{bytestream::ZCursor, colorspace::ColorSpace, options::DecoderOptions},
    };
    let options = DecoderOptions::default().jpeg_set_out_colorspace(ColorSpace::BGRA);
    let mut decoder = JpegDecoder::new_with_options(ZCursor::new(jpeg), options);
    let pixels = decoder
        .decode()
        .map_err(|_| ProtocolError("corrupt screen picture".into()))?;
    if decoder.dimensions() != Some((w, h)) || pixels.len() != w * h * 4 {
        return err("screen picture of the wrong size");
    }
    let stride = fb.width as usize * 4;
    for (line, row) in pixels.chunks_exact(w * 4).enumerate() {
        let at = (y + line) * stride + x * 4;
        fb.data[at..at + w * 4].copy_from_slice(row);
    }
    Ok(())
}

/// Decode ZRLE tiles (64×64, CPIXEL = 3 bytes B,G,R for this pixel format) into `fb`.
fn zrle(
    fb: &mut Framebuffer,
    d: &[u8],
    x0: u16,
    y0: u16,
    w: u16,
    h: u16,
) -> Result<(), ProtocolError> {
    let mut i = 0usize;
    let take = |i: &mut usize, n: usize| -> Result<usize, ProtocolError> {
        if *i + n > d.len() {
            return err("ZRLE tile ends early");
        }
        let at = *i;
        *i += n;
        Ok(at)
    };
    let cpixel = |at: usize| [d[at], d[at + 1], d[at + 2]];
    let mut ty = 0u16;
    while ty < h {
        let th = (h - ty).min(64) as usize;
        let mut tx = 0u16;
        while tx < w {
            let tw = (w - tx).min(64) as usize;
            let (bx, by) = ((x0 + tx) as usize, (y0 + ty) as usize);
            let sub = d[take(&mut i, 1)?];
            match sub {
                0 => {
                    let at = take(&mut i, tw * th * 3)?;
                    for p in 0..tw * th {
                        fb.put(bx + p % tw, by + p / tw, cpixel(at + p * 3));
                    }
                }
                1 => {
                    let c = cpixel(take(&mut i, 3)?);
                    for r in 0..th {
                        for c0 in 0..tw {
                            fb.put(bx + c0, by + r, c);
                        }
                    }
                }
                2..=16 => {
                    let n = sub as usize;
                    let at = take(&mut i, n * 3)?;
                    let palette: Vec<[u8; 3]> = (0..n).map(|k| cpixel(at + k * 3)).collect();
                    let bits = match n {
                        2 => 1,
                        3 | 4 => 2,
                        _ => 4,
                    };
                    let row_bytes = (tw * bits).div_ceil(8);
                    let at = take(&mut i, row_bytes * th)?;
                    for r in 0..th {
                        for c0 in 0..tw {
                            let bit = c0 * bits;
                            let byte = d[at + r * row_bytes + bit / 8];
                            let idx = (byte >> (8 - bits - bit % 8)) & ((1 << bits) - 1);
                            let colour = *palette.get(idx as usize).ok_or_else(|| {
                                ProtocolError("ZRLE palette index out of range".into())
                            })?;
                            fb.put(bx + c0, by + r, colour);
                        }
                    }
                }
                128 | 130..=255 => {
                    let palette: Vec<[u8; 3]> = if sub == 128 {
                        Vec::new()
                    } else {
                        let n = sub as usize - 128;
                        let at = take(&mut i, n * 3)?;
                        (0..n).map(|k| cpixel(at + k * 3)).collect()
                    };
                    let mut p = 0usize;
                    while p < tw * th {
                        let (colour, run) = if sub == 128 {
                            (cpixel(take(&mut i, 3)?), true)
                        } else {
                            let index = d[take(&mut i, 1)?];
                            let colour =
                                *palette.get((index & 0x7f) as usize).ok_or_else(|| {
                                    ProtocolError("ZRLE palette index out of range".into())
                                })?;
                            (colour, index & 0x80 != 0)
                        };
                        let mut len = 1usize;
                        if run {
                            loop {
                                let byte = d[take(&mut i, 1)?];
                                len += byte as usize;
                                if byte != 255 {
                                    break;
                                }
                            }
                        }
                        if p + len > tw * th {
                            return err("ZRLE run overflows its tile");
                        }
                        for q in p..p + len {
                            fb.put(bx + q % tw, by + q / tw, colour);
                        }
                        p += len;
                    }
                }
                _ => return err(format!("unknown ZRLE subencoding {sub}")),
            }
            tx += 64;
        }
        ty += 64;
    }
    if i != d.len() {
        return err("trailing ZRLE tile data");
    }
    Ok(())
}

// ── live stream ───────────────────────────────────────────────────────────────────────────────

/// What the stream measured, for the view's readout and the probe.
#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub struct Stats {
    pub width: u16,
    pub height: u16,
    /// Complete framebuffer updates in the last measured second.
    pub fps: f32,
    /// Wire bytes per second over the same window.
    pub bytes_per_sec: f32,
    /// Time from asking for an update to finishing it, latest sample.
    pub update_ms: f32,
    pub frames: u64,
    pub bytes: u64,
}

#[derive(Default)]
pub struct Meter {
    pub stats: Stats,
    window: Option<Instant>,
    window_frames: u32,
    window_bytes: u64,
    asked: Option<Instant>,
}

impl Meter {
    pub fn bytes(&mut self, n: usize) {
        self.stats.bytes += n as u64;
        self.window_bytes += n as u64;
    }

    pub fn asked(&mut self) {
        self.asked.get_or_insert_with(Instant::now);
    }

    pub fn frame(&mut self, fb: &Framebuffer) {
        let now = Instant::now();
        self.stats.frames += 1;
        self.stats.width = fb.width;
        self.stats.height = fb.height;
        if let Some(asked) = self.asked.take() {
            self.stats.update_ms = now.duration_since(asked).as_secs_f32() * 1000.;
        }
        self.window_frames += 1;
        let start = *self.window.get_or_insert(now);
        let span = now.duration_since(start);
        if span >= Duration::from_secs(1) {
            self.stats.fps = self.window_frames as f32 / span.as_secs_f32();
            self.stats.bytes_per_sec = self.window_bytes as f32 / span.as_secs_f32();
            self.window = Some(now);
            self.window_frames = 0;
            self.window_bytes = 0;
        }
    }
}

/// The newest complete frame, replaced in place; the UI takes it when it is ready to paint.
#[derive(Default)]
pub struct Latest {
    pub frame: Option<Framebuffer>,
    pub stats: Stats,
}

#[derive(Clone, PartialEq, Eq)]
#[cfg_attr(test, derive(Debug))]
pub enum Notice {
    Frame,
    /// Something was copied on the screen.
    CutText(String),
    /// The stream ended: the WebSocket close code when the bridge sent one, and why.
    Closed {
        code: Option<u16>,
        reason: String,
    },
}

enum Command {
    Input(Vec<Input>),
    Finish,
}

pub struct Stream {
    commands: async_channel::Sender<Command>,
    pub notices: async_channel::Receiver<Notice>,
    latest: Arc<Mutex<Latest>>,
    cancel: async_channel::Sender<()>,
}

impl Stream {
    pub fn take_frame(&self) -> Option<(Framebuffer, Stats)> {
        let mut latest = self.latest.lock().ok()?;
        let stats = latest.stats;
        latest.frame.take().map(|frame| (frame, stats))
    }

    pub fn send(&self, inputs: Vec<Input>) -> bool {
        inputs.is_empty() || self.commands.try_send(Command::Input(inputs)).is_ok()
    }

    /// Flush queued input releases, then detach without authorizing an implicit lease release.
    pub fn finish(&self) -> bool {
        self.commands.try_send(Command::Finish).is_ok()
    }
}

impl Drop for Stream {
    fn drop(&mut self) {
        let _ = self.cancel.try_send(());
    }
}

/// Redeem a ticket only at the display route on the verified RPC connection's origin.
pub fn display_url(origin: &str, path: &str, ticket: &str) -> Option<String> {
    const DISPLAY_PATH: &str = "/api/display/ws";
    if path != DISPLAY_PATH || ticket.is_empty() {
        return None;
    }
    let mut url = url::Url::parse(origin).ok()?;
    if !url.username().is_empty()
        || url.password().is_some()
        || url.query().is_some()
        || url.fragment().is_some()
    {
        return None;
    }
    let scheme = match url.scheme() {
        "https" => "wss",
        "http" => "ws",
        _ => return None,
    };
    url.set_scheme(scheme).ok()?;
    let base = url.path().trim_end_matches('/');
    url.set_path(&format!("{base}{DISPLAY_PATH}"));
    url.query_pairs_mut().append_pair("display_ticket", ticket);
    Some(url.into())
}

/// Open the screen's stream on its own thread. Dropping the stream aborts its connection.
pub fn open(url: String) -> std::io::Result<Stream> {
    let (commands, rx) = async_channel::bounded(128);
    // At most one frame signal plus the terminal notification.
    let (notice, notices) = async_channel::bounded(8);
    let (cancel, cancelled) = async_channel::bounded::<()>(1);
    let latest = Arc::new(Mutex::new(Latest::default()));
    let shared = latest.clone();
    std::thread::Builder::new()
        .name("pantheon-screen-rfb".into())
        .spawn(move || {
            let runtime = tokio::runtime::Builder::new_current_thread()
                .enable_all()
                .build();
            let closed = match runtime {
                Ok(runtime) => runtime.block_on(async {
                    tokio::select! {
                        biased;
                        _ = cancelled.recv() => None,
                        closed = run(url, rx, notice.clone(), shared) => Some(closed),
                    }
                }),
                Err(_) => Some(Notice::Closed {
                    code: None,
                    reason: "Could not start the screen stream".into(),
                }),
            };
            if let Some(closed) = closed {
                let _ = notice.try_send(closed);
            }
        })?;
    Ok(Stream {
        commands,
        notices,
        latest,
        cancel,
    })
}

async fn run(
    url: String,
    commands: async_channel::Receiver<Command>,
    notice: async_channel::Sender<Notice>,
    latest: Arc<Mutex<Latest>>,
) -> Notice {
    use tokio_tungstenite::tungstenite::protocol::WebSocketConfig;
    let config = WebSocketConfig::default()
        .max_message_size(Some(WS_CHUNK))
        .max_frame_size(Some(WS_CHUNK));
    let connected = tokio::time::timeout(
        IO_TIMEOUT,
        tokio_tungstenite::connect_async_with_config(url.as_str(), Some(config), true),
    )
    .await;
    let socket = match connected {
        Ok(Ok((socket, _))) => socket,
        // Keep handshake diagnostics free of ticket URLs and response bodies.
        Ok(Err(_)) => return stream_closed(None, "Could not open the screen stream"),
        Err(_) => return stream_closed(None, "The screen stream did not answer"),
    };

    run_socket(socket, commands, notice, latest).await
}

const IO_TIMEOUT: Duration = Duration::from_secs(5);

fn stream_closed(code: Option<u16>, reason: &str) -> Notice {
    Notice::Closed {
        code,
        reason: reason.into(),
    }
}

async fn run_socket<S: tokio::io::AsyncRead + tokio::io::AsyncWrite + Unpin>(
    mut socket: tokio_tungstenite::WebSocketStream<S>,
    commands: async_channel::Receiver<Command>,
    notice: async_channel::Sender<Notice>,
    latest: Arc<Mutex<Latest>>,
) -> Notice {
    use futures_util::{SinkExt, StreamExt};
    use tokio::time::{Instant as TokioInstant, interval_at, timeout};
    use tokio_tungstenite::tungstenite::Message;
    const PING_EVERY: Duration = Duration::from_secs(10);
    /// A backend that stalls for a while comes back; reopening the screen would cost more.
    const PINGS_LOST: u32 = 3;
    let mut decoder = Decoder::new();
    let mut meter = Meter::default();
    let mut heartbeat = interval_at(TokioInstant::now() + PING_EVERY, PING_EVERY);
    let mut unanswered = 0;
    let first_frame_deadline = tokio::time::sleep(IO_TIMEOUT + PING_EVERY);
    tokio::pin!(first_frame_deadline);
    loop {
        let out = tokio::select! {
            _ = &mut first_frame_deadline, if meter.stats.frames == 0 => {
                return stream_closed(None, "The screen did not send its first frame");
            }
            _ = heartbeat.tick() => {
                if unanswered == PINGS_LOST {
                    return stream_closed(None, "The screen stream stopped responding");
                }
                unanswered += 1;
                Message::Ping(Vec::new().into())
            }
            message = socket.next() => {
                let bytes = match message {
                    Some(Ok(Message::Binary(bytes))) => bytes,
                    Some(Ok(Message::Close(frame))) => {
                        return stream_closed(frame.map(|f| f.code.into()), "The screen stream closed");
                    }
                    Some(Ok(Message::Pong(_))) => {
                        unanswered = 0;
                        continue;
                    }
                    Some(Ok(Message::Ping(_))) => {
                        if !matches!(timeout(IO_TIMEOUT, socket.flush()).await, Ok(Ok(()))) {
                            return stream_closed(None, "The screen stream dropped");
                        }
                        continue;
                    }
                    _ => return stream_closed(None, "The screen stream dropped"),
                };
                unanswered = 0;
                meter.bytes(bytes.len());
                let events = match decoder.feed(&bytes) {
                    Ok(events) => events,
                    Err(e) => return stream_closed(None, &e.0),
                };
                let mut painted = false;
                for event in events {
                    match event {
                        Event::Frame => {
                            meter.frame(&decoder.fb);
                            painted = true;
                        }
                        Event::Ready { .. } => meter.asked(),
                        Event::CutText(text) => {
                            let _ = notice.try_send(Notice::CutText(text));
                        }
                        _ => {}
                    }
                }
                if painted {
                    if let Ok(mut slot) = latest.lock() {
                        slot.stats = meter.stats;
                        match &mut slot.frame {
                            Some(frame) if frame.data.len() == decoder.fb.data.len() => {
                                frame.width = decoder.fb.width;
                                frame.height = decoder.fb.height;
                                frame.data.copy_from_slice(&decoder.fb.data);
                            }
                            slot_frame => *slot_frame = Some(decoder.fb.clone()),
                        }
                    }
                    if notice.is_empty() {
                        let _ = notice.try_send(Notice::Frame);
                    }
                    decoder.request_update();
                    meter.asked();
                }
                let out = decoder.take_output();
                if out.is_empty() {
                    continue;
                }
                Message::Binary(out.into())
            }
            command = commands.recv() => match command {
                Ok(Command::Input(inputs)) if decoder.ready() => {
                    Message::Binary(inputs.into_iter().flat_map(Input::encode).collect::<Vec<_>>().into())
                }
                Ok(Command::Input(_)) => continue,
                Ok(Command::Finish) => return stream_closed(None, "Viewer closed"),
                Err(_) => return stream_closed(None, "Viewer closed"),
            },
        };
        if !matches!(timeout(IO_TIMEOUT, socket.send(out)).await, Ok(Ok(()))) {
            return stream_closed(None, "The screen stream dropped");
        }
    }
}

// ── keyboard ──────────────────────────────────────────────────────────────────────────────────

/// X keysym for a GPUI key name, or for the character it types.
pub fn keysym(key: &str, key_char: Option<&str>, control_or_alt: bool) -> Option<u32> {
    let named = match key {
        "backspace" => 0xff08,
        "tab" => 0xff09,
        "enter" => 0xff0d,
        "escape" => 0xff1b,
        "delete" => 0xffff,
        "home" => 0xff50,
        "left" => 0xff51,
        "up" => 0xff52,
        "right" => 0xff53,
        "down" => 0xff54,
        "pageup" => 0xff55,
        "pagedown" => 0xff56,
        "end" => 0xff57,
        "insert" => 0xff63,
        "space" => 0x20,
        "menu" => 0xff67,
        _ => 0,
    };
    if named != 0 {
        return Some(named);
    }
    if let Some(n) = key.strip_prefix('f').and_then(|n| n.parse::<u32>().ok())
        && (1..=24).contains(&n)
    {
        return Some(0xffbe + n - 1);
    }
    // With Ctrl/Alt held the typed character is a control code (or the layout's dead key): send the
    // key itself so Ctrl+C is C with Control down on the bot's side.
    let text = if control_or_alt {
        Some(key)
    } else {
        key_char.or(Some(key))
    };
    let mut chars = text?.chars();
    let c = chars.next()?;
    if chars.next().is_some() {
        return None;
    }
    let cp = c as u32;
    Some(match cp {
        0x20..=0x7e | 0xa0..=0xff => cp,
        0x100.. => 0x0100_0000 + cp,
        _ => return None,
    })
}

pub const KEYSYM_SHIFT: u32 = 0xffe1;
pub const KEYSYM_CONTROL: u32 = 0xffe3;
pub const KEYSYM_ALT: u32 = 0xffe9;
pub const KEYSYM_SUPER: u32 = 0xffeb;

#[cfg(test)]
mod tests {
    use super::*;

    fn server_init(w: u16, h: u16) -> Vec<u8> {
        let mut b = Vec::new();
        b.extend_from_slice(&w.to_be_bytes());
        b.extend_from_slice(&h.to_be_bytes());
        b.extend_from_slice(&[32, 24, 0, 1, 0, 255, 0, 255, 0, 255, 16, 8, 0, 0, 0, 0]);
        b.extend_from_slice(&4u32.to_be_bytes());
        b.extend_from_slice(b"test");
        b
    }

    fn handshaken(w: u16, h: u16) -> Decoder {
        let mut d = Decoder::new();
        let mut wire = b"RFB 003.008\n".to_vec();
        wire.extend_from_slice(&[1, 1]);
        wire.extend_from_slice(&0u32.to_be_bytes());
        wire.extend(server_init(w, h));
        // One byte at a time: the decoder must cope with any split.
        let mut events = Vec::new();
        for byte in wire {
            events.extend(d.feed(&[byte]).unwrap());
        }
        assert_eq!(
            events,
            vec![Event::Ready {
                width: w,
                height: h,
                name: "test".into()
            }]
        );
        d
    }

    fn rect(x: u16, y: u16, w: u16, h: u16, enc: i32) -> Vec<u8> {
        let mut b = Vec::new();
        for v in [x, y, w, h] {
            b.extend_from_slice(&v.to_be_bytes());
        }
        b.extend_from_slice(&enc.to_be_bytes());
        b
    }

    fn zlib(data: &[u8], z: &mut flate2::Compress) -> Vec<u8> {
        let mut out = Vec::with_capacity(data.len() + 64);
        z.compress_vec(data, &mut out, flate2::FlushCompress::Sync)
            .unwrap();
        out
    }

    #[test]
    fn handshake_replies_with_version_none_security_shared_format_encodings_and_a_full_request() {
        let mut d = handshaken(4, 2);
        let out = d.take_output();
        assert_eq!(&out[..12], b"RFB 003.008\n");
        assert_eq!(out[12], 1, "security None");
        assert_eq!(out[13], 1, "shared ClientInit");
        assert_eq!(out[14], 0, "SetPixelFormat");
        assert_eq!(&out[18..22], &[32, 24, 0, 1]);
        assert_eq!(out[34], 2, "SetEncodings");
        let n = u16::from_be_bytes([out[36], out[37]]) as usize;
        assert_eq!(n, ENCODINGS.len());
        let request = &out[38 + 4 * n..];
        assert_eq!(
            request,
            &[3, 0, 0, 0, 0, 0, 0, 4, 0, 2],
            "first update is not incremental"
        );
        d.request_update();
        assert_eq!(d.take_output()[1], 1, "later updates are incremental");
    }

    #[test]
    fn refuses_password_only_servers_and_old_versions() {
        let mut d = Decoder::new();
        let mut wire = b"RFB 003.008\n".to_vec();
        wire.extend_from_slice(&[1, 2]);
        assert!(d.feed(&wire).is_err());
        assert!(Decoder::new().feed(b"RFB 003.003\n").is_err());
    }

    #[test]
    fn raw_copyrect_and_resize_paint_the_framebuffer() {
        let mut d = handshaken(4, 2);
        let mut wire = vec![0, 0, 0, 2];
        wire.extend(rect(0, 0, 2, 1, ENC_RAW));
        wire.extend_from_slice(&[1, 2, 3, 0, 4, 5, 6, 0]);
        wire.extend(rect(2, 1, 2, 1, ENC_COPY_RECT));
        wire.extend_from_slice(&[0, 0, 0, 0]);
        let (a, b) = wire.split_at(17);
        assert!(d.feed(a).unwrap().is_empty());
        assert_eq!(d.feed(b).unwrap(), vec![Event::Frame]);
        assert_eq!(&d.fb.data[..8], &[1, 2, 3, 255, 4, 5, 6, 255]);
        assert_eq!(&d.fb.data[24..32], &[1, 2, 3, 255, 4, 5, 6, 255]);

        let mut wire = vec![0, 0, 0, 1];
        wire.extend(rect(0, 0, 8, 6, ENC_DESKTOP_SIZE));
        assert_eq!(
            d.feed(&wire).unwrap(),
            vec![
                Event::Resized {
                    width: 8,
                    height: 6
                },
                Event::Frame
            ]
        );
        assert_eq!(d.fb.data.len(), 8 * 6 * 4);
        d.request_update();
        let out = d.take_output();
        assert_eq!(&out[out.len() - 10..], &[3, 0, 0, 0, 0, 0, 0, 8, 0, 6]);
    }

    #[test]
    fn tight_fill_palette_copy_and_gradient_paint_whatever_way_the_bytes_arrive() {
        let mut d = handshaken(4, 4);
        let mut z = flate2::Compress::new(flate2::Compression::fast(), true);
        let mut wire = vec![0, 0, 0, 4];
        wire.extend(rect(0, 0, 4, 1, ENC_TIGHT));
        wire.extend_from_slice(&[0x80, 10, 20, 30]);
        // Two colours, one bit a pixel: short enough to come uncompressed.
        wire.extend(rect(0, 1, 4, 1, ENC_TIGHT));
        wire.extend_from_slice(&[0x40, 1, 1, 1, 2, 3, 4, 5, 6, 0b0101_0000]);
        wire.extend(rect(0, 2, 4, 1, ENC_TIGHT));
        let packed = zlib(&[7, 8, 9, 7, 8, 9, 1, 1, 1, 2, 2, 2], &mut z);
        wire.extend_from_slice(&[0x00, packed.len() as u8]);
        wire.extend(packed);
        // Gradient on the same zlib stream: a flat row is one pixel and then no differences.
        wire.extend(rect(0, 3, 4, 1, ENC_TIGHT));
        let packed = zlib(&[50, 60, 70, 0, 0, 0, 0, 0, 0, 0, 0, 0], &mut z);
        wire.extend_from_slice(&[0x40, 2, packed.len() as u8]);
        wire.extend(packed);
        let mut events = Vec::new();
        for byte in wire {
            events.extend(d.feed(&[byte]).unwrap());
        }
        assert_eq!(events, vec![Event::Frame]);
        let line = |n: usize| &d.fb.data[n * 16..][..16];
        assert_eq!(line(0), [30, 20, 10, 255].repeat(4));
        assert_eq!(line(1), [[3, 2, 1, 255], [6, 5, 4, 255]].concat().repeat(2));
        assert_eq!(
            line(2),
            [9, 8, 7, 255, 9, 8, 7, 255, 1, 1, 1, 255, 2, 2, 2, 255]
        );
        assert_eq!(line(3), [70, 60, 50, 255].repeat(4));
    }

    #[test]
    fn a_broken_tight_picture_ends_the_stream_instead_of_painting() {
        for body in [&[0x90, 3, 1, 2, 3][..], &[0xa0][..]] {
            let mut d = handshaken(4, 4);
            let mut wire = vec![0, 0, 0, 1];
            wire.extend(rect(0, 0, 4, 4, ENC_TIGHT));
            wire.extend_from_slice(body);
            assert!(d.feed(&wire).is_err());
        }
    }

    #[test]
    fn extended_desktop_size_errors_do_not_resize() {
        let mut d = handshaken(4, 2);
        let mut wire = vec![0, 0, 0, 1];
        wire.extend(rect(1, 3, 100, 100, ENC_EXTENDED_DESKTOP_SIZE));
        wire.extend_from_slice(&[1, 0, 0, 0]);
        wire.extend_from_slice(&[0; 16]);
        assert_eq!(d.feed(&wire).unwrap(), vec![Event::Frame]);
        assert_eq!((d.fb.width, d.fb.height), (4, 2));
    }

    #[test]
    fn zrle_tiles_share_one_zlib_stream_across_rects() {
        let mut d = handshaken(70, 2);
        let mut z = flate2::Compress::new(flate2::Compression::default(), true);
        // Rect 1: 70x2 → two tiles: a solid tile (64 wide) and a raw tile (6 wide).
        let mut tiles = vec![1, 10, 20, 30, 0];
        for p in 0..12u8 {
            tiles.extend_from_slice(&[p, p, p]);
        }
        let zipped = zlib(&tiles, &mut z);
        let mut wire = vec![0, 0, 0, 2];
        wire.extend(rect(0, 0, 70, 2, ENC_ZRLE));
        wire.extend_from_slice(&(zipped.len() as u32).to_be_bytes());
        wire.extend(zipped);
        // Rect 2 (same stream): a 4x1 packed palette (2 colours) and then plain RLE on 2x1.
        let tile = vec![2, 0, 0, 0, 9, 9, 9, 0b0101_0000];
        let zipped = zlib(&tile, &mut z);
        wire.extend(rect(10, 1, 4, 1, ENC_ZRLE));
        wire.extend_from_slice(&(zipped.len() as u32).to_be_bytes());
        wire.extend(zipped);
        assert_eq!(d.feed(&wire).unwrap(), vec![Event::Frame]);
        fn px(d: &Decoder, x: usize, y: usize) -> [u8; 4] {
            let i = (y * d.fb.width as usize + x) * 4;
            d.fb.data[i..i + 4].try_into().unwrap()
        }
        assert_eq!(px(&d, 0, 0), [10, 20, 30, 255]);
        assert_eq!(px(&d, 63, 1), [10, 20, 30, 255]);
        assert_eq!(px(&d, 64, 0), [0, 0, 0, 255]);
        assert_eq!(px(&d, 69, 1), [11, 11, 11, 255]);
        assert_eq!(px(&d, 10, 1), [0, 0, 0, 255]);
        assert_eq!(px(&d, 11, 1), [9, 9, 9, 255]);
        assert_eq!(px(&d, 13, 1), [9, 9, 9, 255]);

        // Plain RLE (128) and palette RLE (130): runs across the tile.
        let mut wire = vec![0, 0, 0, 1];
        let tile = vec![130, 1, 1, 1, 2, 2, 2, 0x81, 100, 0];
        let zipped = zlib(&tile, &mut z);
        wire.extend(rect(0, 0, 51, 2, ENC_ZRLE));
        wire.extend_from_slice(&(zipped.len() as u32).to_be_bytes());
        wire.extend(zipped);
        assert_eq!(d.feed(&wire).unwrap(), vec![Event::Frame]);
        assert_eq!(px(&d, 0, 0), [2, 2, 2, 255]);
        assert_eq!(px(&d, 50, 0), [2, 2, 2, 255]);
        assert_eq!(px(&d, 49, 1), [2, 2, 2, 255]);
        assert_eq!(px(&d, 50, 1), [1, 1, 1, 255]);
    }

    #[test]
    fn last_rect_ends_an_open_ended_update() {
        let mut d = handshaken(2, 2);
        let mut wire = vec![0, 0, 0xff, 0xff];
        wire.extend(rect(0, 0, 1, 1, ENC_RAW));
        wire.extend_from_slice(&[7, 7, 7, 0]);
        wire.extend(rect(0, 0, 0, 0, ENC_LAST_RECT));
        assert_eq!(d.feed(&wire).unwrap(), vec![Event::Frame]);
    }

    #[test]
    fn server_chatter_between_updates_is_skipped() {
        let mut d = handshaken(2, 2);
        let mut wire = vec![2]; // bell
        wire.extend_from_slice(&[3, 0, 0, 0, 0, 0, 0, 2, b'h', b'i']); // cut text
        wire.extend_from_slice(&[248, 0, 0, 0, 0, 0, 0, 0, 1, 9]); // fence
        wire.extend_from_slice(&[0, 0, 0, 0]); // empty update
        assert_eq!(
            d.feed(&wire).unwrap(),
            vec![Event::Bell, Event::CutText("hi".into()), Event::Frame]
        );
    }

    #[test]
    fn clipboard_text_is_latin1_or_refused() {
        let wire = Input::cut_text("pä").unwrap().encode();
        assert_eq!(wire, [6, 0, 0, 0, 0, 0, 0, 2, b'p', 0xe4]);
        assert!(Input::cut_text("€").is_none());
    }

    #[test]
    fn bad_rects_are_refused_not_written_out_of_bounds() {
        let mut d = handshaken(2, 2);
        let mut wire = vec![0, 0, 0, 1];
        wire.extend(rect(1, 1, 2, 2, ENC_RAW));
        wire.extend_from_slice(&[0; 16]);
        assert!(d.feed(&wire).is_err());
    }

    #[test]
    fn rejects_invalid_rectangle_dimensions_and_unbounded_lengths_before_payloads() {
        let mut raw = handshaken(2, 2);
        let mut wire = vec![0, 0, 0, 1];
        wire.extend(rect(0, 0, u16::MAX, u16::MAX, ENC_RAW));
        assert!(raw.feed(&wire).is_err());

        let mut compressed = handshaken(2, 2);
        wire.truncate(4);
        wire.extend(rect(0, 0, 2, 2, ENC_ZRLE));
        wire.extend(u32::MAX.to_be_bytes());
        assert!(compressed.feed(&wire).is_err());

        let mut decoder = Decoder::new();
        let mut wire = b"RFB 003.008\n\x01\x01\x00\x00\x00\x00".to_vec();
        let mut init = server_init(2, 2);
        init[20..24].copy_from_slice(&u32::MAX.to_be_bytes());
        wire.extend(&init[..24]);
        assert!(decoder.feed(&wire).is_err());
    }

    #[test]
    fn rejects_zrle_output_larger_than_the_rectangle_limit_at_final_flush() {
        let mut decoder = handshaken(1, 1);
        let mut z = flate2::Compress::new(flate2::Compression::default(), true);
        let mut tiles = vec![1, 1, 2, 3];
        tiles.resize(512, 0);
        let zipped = zlib(&tiles, &mut z);
        let mut wire = vec![0, 0, 0, 1];
        wire.extend(rect(0, 0, 1, 1, ENC_ZRLE));
        wire.extend((zipped.len() as u32).to_be_bytes());
        wire.extend(zipped);
        assert!(decoder.feed(&wire).is_err());
    }

    #[test]
    fn a_refused_ticket_reports_the_close_even_without_a_frame() {
        use futures_util::StreamExt;
        use tokio_tungstenite::tungstenite::protocol::{
            CloseFrame, Role, frame::coding::CloseCode,
        };

        tokio::runtime::Builder::new_current_thread()
            .enable_time()
            .build()
            .unwrap()
            .block_on(async {
                let (client, server) = tokio::io::duplex(1024);
                let (sender, commands) = async_channel::bounded(1);
                let (notice, _) = async_channel::bounded(2);
                let server = async {
                    let mut ws = tokio_tungstenite::WebSocketStream::from_raw_socket(
                        server,
                        Role::Server,
                        None,
                    )
                    .await;
                    ws.close(Some(CloseFrame {
                        code: CloseCode::Library(4401),
                        reason: "ticket expired".into(),
                    }))
                    .await
                    .unwrap();
                    // A server-initiated close never becomes a clean client close.
                    assert!(!matches!(ws.next().await, Some(Ok(message)) if message.is_close()));
                };
                let client = async {
                    let ws = tokio_tungstenite::WebSocketStream::from_raw_socket(
                        client,
                        Role::Client,
                        None,
                    )
                    .await;
                    let result = run_socket(
                        ws,
                        commands,
                        notice,
                        Arc::new(Mutex::new(Latest::default())),
                    )
                    .await;
                    assert!(matches!(
                        result,
                        Notice::Closed {
                            code: Some(4401),
                            ..
                        }
                    ));
                };
                tokio::time::timeout(Duration::from_secs(3), async {
                    tokio::join!(server, client);
                })
                .await
                .unwrap();
                drop(sender);
            });
    }

    #[test]
    fn input_messages_match_rfc_6143_layouts() {
        assert_eq!(
            Input::Pointer {
                x: 300,
                y: 2,
                buttons: 1
            }
            .encode(),
            vec![5, 1, 1, 44, 0, 2]
        );
        assert_eq!(
            Input::Key {
                keysym: 0xff0d,
                down: true
            }
            .encode(),
            vec![4, 1, 0, 0, 0, 0, 0xff, 0x0d]
        );
    }

    #[test]
    fn keysyms_for_named_keys_text_and_shortcuts() {
        assert_eq!(keysym("enter", None, false), Some(0xff0d));
        assert_eq!(keysym("f5", None, false), Some(0xffc2));
        assert_eq!(keysym("a", Some("A"), false), Some('A' as u32));
        assert_eq!(keysym("c", Some("\u{3}"), true), Some('c' as u32));
        assert_eq!(keysym("e", Some("é"), false), Some(0xe9));
        assert_eq!(keysym("x", Some("€"), false), Some(0x0100_20ac));
        assert_eq!(keysym("shift", None, false), None);
    }

    #[test]
    fn display_urls_follow_the_gateway_origin() {
        assert_eq!(
            display_url("https://noah.example.ts.net", "/api/display/ws", "t k").as_deref(),
            Some("wss://noah.example.ts.net/api/display/ws?display_ticket=t+k")
        );
        assert_eq!(
            display_url("http://127.0.0.1:9119/", "/api/display/ws", "t").as_deref(),
            Some("ws://127.0.0.1:9119/api/display/ws?display_ticket=t")
        );
        assert_eq!(display_url("file:///x", "/api/display/ws", "t"), None);
        assert_eq!(
            display_url("https://trusted.test", "//other.test/api/display/ws", "t"),
            None
        );
        assert_eq!(
            display_url("https://user@trusted.test", "/api/display/ws", "t"),
            None
        );
        assert_eq!(
            display_url("https://trusted.test?other=1", "/api/display/ws", "t"),
            None
        );
    }
}
