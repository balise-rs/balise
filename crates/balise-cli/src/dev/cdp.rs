//! A minimal client of the browser's DevTools protocol (CDP), over a WebSocket (RFC 6455) on a
//! `TcpStream`: what `balise page` needs that the page's own script cannot do (the size of the
//! window, the colour scheme, the time zone, the safe area, a screenshot, the answer to a
//! dialog). It sends no `Origin`,
//! so the browser accepts it without `--remote-allow-origins`; the peer is the browser's port on
//! this machine, so the handshake's `Sec-WebSocket-Accept` is not checked.
//!
//! The overrides last while the connection is open: the caller keeps the [`Cdp`] until it is done.

use std::collections::VecDeque;
use std::fmt;
use std::io::{ErrorKind, Read, Write};
use std::net::TcpStream;
use std::time::Duration;

use balise_core::json::{self, Number, Value};

use crate::value::{get, text};

/// What goes wrong with the browser's side of a run.
#[derive(Debug)]
pub enum CdpError {
    /// The connection or the handshake failed, or the browser closed the connection.
    Connection(String),
    /// The browser answered a command with an error.
    Refused { code: i64, message: String },
}

impl fmt::Display for CdpError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            CdpError::Connection(cause) => f.write_str(cause),
            CdpError::Refused { code, message } => write!(f, "{message} ({code})"),
        }
    }
}

const TEXT: u8 = 0x1;
const CLOSE: u8 = 0x8;
const PING: u8 = 0x9;
const PONG: u8 = 0xA;

/// A connection to one target of the browser.
pub struct Cdp {
    stream: TcpStream,
    next_id: u64,
    /// Bytes read and not yet part of a frame.
    buffer: Vec<u8>,
    /// The fragments read of a message that is not whole yet.
    partial: Vec<u8>,
    /// The events that came while a command waited for its answer, for [`Cdp::next_event`].
    events: VecDeque<Value>,
    /// How long one read of an answer waits.
    timeout: Duration,
}

impl Cdp {
    /// Opens the WebSocket at `path` (`/devtools/page/<id>`) of the browser at `address`
    /// (`127.0.0.1:49153`). `timeout` is how long one read waits.
    pub fn connect(address: &str, path: &str, timeout: Duration) -> Result<Cdp, CdpError> {
        let fail = |what: &str, error: &dyn fmt::Display| {
            CdpError::Connection(format!("{what} {address}: {error}"))
        };
        let mut stream = TcpStream::connect(address).map_err(|e| fail("cannot connect to", &e))?;
        stream
            .set_read_timeout(Some(timeout))
            .map_err(|e| fail("cannot set the timeout of", &e))?;
        let key = base64_encode(&crate::commands::page::token().as_bytes()[..16]);
        let request = format!(
            "GET {path} HTTP/1.1\r\nHost: {address}\r\nUpgrade: websocket\r\nConnection: Upgrade\r\nSec-WebSocket-Key: {key}\r\nSec-WebSocket-Version: 13\r\n\r\n"
        );
        stream
            .write_all(request.as_bytes())
            .map_err(|e| fail("cannot write to", &e))?;
        let mut head = Vec::new();
        let mut byte = [0u8; 1];
        // The head ends with a blank line; what follows belongs to the frames, so one byte at a time.
        while !head.ends_with(b"\r\n\r\n") {
            match stream.read(&mut byte) {
                Ok(0) => return Err(fail("the browser closed", &"during the handshake")),
                Ok(_) => head.push(byte[0]),
                Err(error) => return Err(fail("cannot read from", &error)),
            }
            if head.len() > 16 * 1024 {
                return Err(fail("the handshake of", &"is too long"));
            }
        }
        let head = String::from_utf8_lossy(&head);
        let status = head.split(' ').nth(1).unwrap_or_default();
        if status != "101" {
            return Err(fail(
                "the browser refused the WebSocket of",
                &head.lines().next().unwrap_or_default(),
            ));
        }
        Ok(Cdp {
            stream,
            next_id: 1,
            buffer: Vec::new(),
            partial: Vec::new(),
            events: VecDeque::new(),
            timeout,
        })
    }

    /// Sends a command without waiting for its answer, which is skipped when it comes: for one
    /// that a dialog of the page can hold back.
    pub fn send(&mut self, method: &str, params: Value) -> Result<u64, CdpError> {
        let id = self.next_id;
        self.next_id += 1;
        let mut body = String::new();
        json::write_value(
            &mut body,
            &Value::Object(vec![
                ("id".into(), Value::Number(Number::Unsigned(id))),
                ("method".into(), Value::Text(method.into())),
                ("params".into(), params),
            ]),
        );
        let key = mask_key();
        self.stream
            .write_all(&encode(TEXT, body.as_bytes(), key))
            .map_err(|e| CdpError::Connection(format!("cannot write to the browser: {e}")))?;
        Ok(id)
    }

    /// Sends a command and waits for its answer; the events that come before it are kept.
    pub fn call(&mut self, method: &str, params: Value) -> Result<Value, CdpError> {
        let id = self.send(method, params)?;
        self.wait_at_most(self.timeout)?;
        loop {
            let Some(message) = self.read_message()? else {
                return Err(CdpError::Connection(
                    "the browser did not answer in time".into(),
                ));
            };
            let Ok(message) = json::parse(&message) else {
                continue;
            };
            if get(&message, "method").is_some() {
                self.events.push_back(message);
                continue;
            }
            let answered = match get(&message, "id") {
                Some(Value::Number(Number::Unsigned(n))) => *n == id,
                Some(Value::Number(Number::Integer(n))) => *n == id as i64,
                _ => false,
            };
            if !answered {
                continue;
            }
            if let Some(error) = get(&message, "error") {
                let code = match get(error, "code") {
                    Some(Value::Number(Number::Integer(n))) => *n,
                    _ => 0,
                };
                return Err(CdpError::Refused {
                    code,
                    message: text(error, "message").unwrap_or_default().to_string(),
                });
            }
            return Ok(get(&message, "result").cloned().unwrap_or(Value::Null));
        }
    }

    /// The next event of the browser (`method` and `params`), in the order they came; none
    /// when nothing comes for `wait`. The browser sends those of a domain once it is enabled.
    pub fn next_event(&mut self, wait: Duration) -> Result<Option<Value>, CdpError> {
        if let Some(event) = self.events.pop_front() {
            return Ok(Some(event));
        }
        self.wait_at_most(wait)?;
        while let Some(message) = self.read_message()? {
            match json::parse(&message) {
                Ok(message) if get(&message, "method").is_some() => return Ok(Some(message)),
                _ => {}
            }
        }
        Ok(None)
    }

    fn wait_at_most(&mut self, wait: Duration) -> Result<(), CdpError> {
        // A zero timeout is refused by the system.
        self.stream
            .set_read_timeout(Some(wait.max(Duration::from_millis(1))))
            .map_err(|e| {
                CdpError::Connection(format!("cannot set the timeout of the browser: {e}"))
            })
    }

    /// The next text message, its fragments joined; a ping is answered, a close is an error.
    /// None when a read times out: what was read of the message is kept for the next one.
    fn read_message(&mut self) -> Result<Option<Vec<u8>>, CdpError> {
        loop {
            let Some((fin, opcode, payload)) = self.read_frame()? else {
                return Ok(None);
            };
            match opcode {
                PING => {
                    let pong = encode(PONG, &payload, mask_key());
                    self.stream.write_all(&pong).map_err(|e| {
                        CdpError::Connection(format!("cannot write to the browser: {e}"))
                    })?;
                }
                PONG => {}
                CLOSE => {
                    return Err(CdpError::Connection(
                        "the browser closed the connection".into(),
                    ));
                }
                // Text, binary or continuation: the message's bytes.
                _ => {
                    self.partial.extend_from_slice(&payload);
                    if fin {
                        return Ok(Some(std::mem::take(&mut self.partial)));
                    }
                }
            }
        }
    }

    fn read_frame(&mut self) -> Result<Option<Frame>, CdpError> {
        loop {
            if let Some((frame, used)) = decode(&self.buffer) {
                self.buffer.drain(..used);
                return Ok(Some(frame));
            }
            let mut chunk = [0u8; 16 * 1024];
            match self.stream.read(&mut chunk) {
                Ok(0) => {
                    return Err(CdpError::Connection(
                        "the browser closed the connection".into(),
                    ));
                }
                Ok(read) => self.buffer.extend_from_slice(&chunk[..read]),
                Err(error)
                    if matches!(error.kind(), ErrorKind::WouldBlock | ErrorKind::TimedOut) =>
                {
                    return Ok(None);
                }
                Err(error) => {
                    return Err(CdpError::Connection(format!(
                        "the browser did not answer: {error}"
                    )));
                }
            }
        }
    }
}

/// A frame read: `(final, opcode, unmasked payload)`.
type Frame = (bool, u8, Vec<u8>);

/// A client frame: final, masked with `key`.
fn encode(opcode: u8, payload: &[u8], key: [u8; 4]) -> Vec<u8> {
    let mut out = vec![0x80 | opcode];
    match payload.len() {
        len if len < 126 => out.push(0x80 | len as u8),
        len if len <= u16::MAX as usize => {
            out.push(0x80 | 126);
            out.extend_from_slice(&(len as u16).to_be_bytes());
        }
        len => {
            out.push(0x80 | 127);
            out.extend_from_slice(&(len as u64).to_be_bytes());
        }
    }
    out.extend_from_slice(&key);
    out.extend(payload.iter().enumerate().map(|(i, b)| b ^ key[i % 4]));
    out
}

/// The first frame of `bytes` and how many bytes it takes, when they hold a whole one:
/// `(final, opcode, unmasked payload)`.
fn decode(bytes: &[u8]) -> Option<(Frame, usize)> {
    let first = *bytes.first()?;
    let second = *bytes.get(1)?;
    let masked = second & 0x80 != 0;
    let (len, mut at) = match second & 0x7f {
        126 => (
            u16::from_be_bytes(bytes.get(2..4)?.try_into().ok()?) as u64,
            4,
        ),
        127 => (u64::from_be_bytes(bytes.get(2..10)?.try_into().ok()?), 10),
        len => (len as u64, 2),
    };
    let key: Option<[u8; 4]> = match masked {
        true => {
            let key = bytes.get(at..at + 4)?.try_into().ok()?;
            at += 4;
            Some(key)
        }
        false => None,
    };
    let end = at.checked_add(usize::try_from(len).ok()?)?;
    let payload = bytes.get(at..end)?;
    let payload = match key {
        Some(key) => payload
            .iter()
            .enumerate()
            .map(|(i, b)| b ^ key[i % 4])
            .collect(),
        None => payload.to_vec(),
    };
    Some(((first & 0x80 != 0, first & 0x0f, payload), end))
}

/// A mask key from the randomness of the rendering's token.
fn mask_key() -> [u8; 4] {
    let token = crate::commands::page::token();
    let mut key = [0u8; 4];
    for (i, byte) in key.iter_mut().enumerate() {
        *byte = u8::from_str_radix(&token[i * 2..i * 2 + 2], 16).unwrap_or(0x5a);
    }
    key
}

const ALPHABET: &[u8; 64] = b"ABCDEFGHIJKLMNOPQRSTUVWXYZabcdefghijklmnopqrstuvwxyz0123456789+/";

pub fn base64_encode(bytes: &[u8]) -> String {
    let mut out = String::with_capacity(bytes.len().div_ceil(3) * 4);
    for chunk in bytes.chunks(3) {
        let n = (chunk[0] as u32) << 16
            | (*chunk.get(1).unwrap_or(&0) as u32) << 8
            | *chunk.get(2).unwrap_or(&0) as u32;
        for i in 0..4 {
            if i <= chunk.len() {
                out.push(ALPHABET[(n >> (18 - 6 * i) & 63) as usize] as char);
            } else {
                out.push('=');
            }
        }
    }
    out
}

/// The bytes of standard base64, with or without padding; none for what is not base64.
pub fn base64_decode(text: &str) -> Option<Vec<u8>> {
    let mut out = Vec::with_capacity(text.len() / 4 * 3);
    let (mut bits, mut count) = (0u32, 0);
    for byte in text.trim_end_matches('=').bytes() {
        let value = ALPHABET.iter().position(|&c| c == byte)? as u32;
        bits = bits << 6 | value;
        count += 6;
        if count >= 8 {
            count -= 8;
            out.push((bits >> count) as u8);
            bits &= (1 << count) - 1;
        }
    }
    Some(out)
}

#[cfg(test)]
pub(crate) mod tests {
    use super::*;
    use std::net::TcpListener;

    const KEY: [u8; 4] = [1, 2, 3, 4];

    #[test]
    fn base64_is_the_standard_one() {
        for (plain, coded) in [
            ("", ""),
            ("f", "Zg=="),
            ("fo", "Zm8="),
            ("foo", "Zm9v"),
            ("foob", "Zm9vYg=="),
            ("fooba", "Zm9vYmE="),
            ("foobar", "Zm9vYmFy"),
        ] {
            assert_eq!(base64_encode(plain.as_bytes()), coded);
            assert_eq!(base64_decode(coded).unwrap(), plain.as_bytes());
        }
        assert_eq!(base64_decode("Zm9vYg").unwrap(), b"foob");
        assert_eq!(base64_decode("Zm9v!g=="), None);
        let all: Vec<u8> = (0..=255).collect();
        assert_eq!(base64_decode(&base64_encode(&all)).unwrap(), all);
    }

    #[test]
    fn a_frame_round_trips_at_each_length_form() {
        for len in [0usize, 5, 125, 126, 300, 65_535, 65_536, 70_000] {
            let payload: Vec<u8> = (0..len).map(|i| (i % 251) as u8).collect();
            let frame = encode(TEXT, &payload, KEY);
            let header = match len {
                0..=125 => 6,
                126..=65_535 => 8,
                _ => 14,
            };
            assert_eq!(frame.len(), header + len, "length {len}");
            // Masked, as a client must: the payload is not on the wire as it is.
            assert_eq!(frame[1] & 0x80, 0x80);
            let ((fin, opcode, decoded), used) = decode(&frame).unwrap();
            assert!(fin);
            assert_eq!(opcode, TEXT);
            assert_eq!(decoded, payload);
            assert_eq!(used, frame.len());
            // A frame that is not whole is not decoded.
            assert!(decode(&frame[..frame.len() - 1]).is_none());
        }
    }

    #[test]
    fn a_server_frame_is_not_masked_and_two_frames_are_read_one_at_a_time() {
        let mut bytes = vec![0x01, 3, b'a', b'b', b'c', 0x80, 2, b'd', b'e'];
        let ((fin, opcode, payload), used) = decode(&bytes).unwrap();
        assert_eq!(
            (fin, opcode, payload.as_slice(), used),
            (false, 1, &b"abc"[..], 5)
        );
        bytes.drain(..used);
        let ((fin, opcode, payload), _) = decode(&bytes).unwrap();
        assert_eq!((fin, opcode, payload.as_slice()), (true, 0, &b"de"[..]));
    }

    /// A browser that upgrades, then runs `serve` on the connection.
    pub(crate) fn browser(serve: impl FnOnce(TcpStream) + Send + 'static) -> String {
        let listener = TcpListener::bind("127.0.0.1:0").unwrap();
        let address = listener.local_addr().unwrap().to_string();
        std::thread::spawn(move || {
            let (mut stream, _) = listener.accept().unwrap();
            let mut head = Vec::new();
            let mut byte = [0u8; 1];
            while !head.ends_with(b"\r\n\r\n") {
                stream.read_exact(&mut byte).unwrap();
                head.push(byte[0]);
            }
            let head = String::from_utf8(head).unwrap();
            assert!(
                head.starts_with("GET /devtools/page/T1 HTTP/1.1\r\n"),
                "{head}"
            );
            assert!(head.contains("Upgrade: websocket\r\n"), "{head}");
            assert!(head.contains("Sec-WebSocket-Version: 13\r\n"), "{head}");
            assert!(!head.to_ascii_lowercase().contains("origin:"), "{head}");
            stream
                .write_all(b"HTTP/1.1 101 Switching Protocols\r\nUpgrade: websocket\r\nConnection: Upgrade\r\n\r\n")
                .unwrap();
            serve(stream);
        });
        address
    }

    /// The command a client sent: `(id, method)`.
    fn read_command(stream: &mut TcpStream) -> (u64, String) {
        let message = read_sent(stream);
        let id = match get(&message, "id") {
            Some(Value::Number(Number::Unsigned(n))) => *n,
            Some(Value::Number(Number::Integer(n))) => *n as u64,
            other => panic!("{other:?}"),
        };
        (id, text(&message, "method").unwrap().to_string())
    }

    /// The whole of the next command a client sent: one frame, read to its end and not past it.
    pub(crate) fn read_sent(stream: &mut TcpStream) -> Value {
        let mut bytes = Vec::new();
        let mut byte = [0u8; 1];
        loop {
            if let Some(((_, _, payload), _)) = decode(&bytes) {
                return json::parse(&payload).unwrap();
            }
            stream.read_exact(&mut byte).unwrap();
            bytes.push(byte[0]);
        }
    }

    /// A frame of a server: unmasked.
    pub(crate) fn server_frame(fin: bool, opcode: u8, payload: &[u8]) -> Vec<u8> {
        let mut out = vec![(if fin { 0x80 } else { 0 }) | opcode];
        match payload.len() {
            len if len < 126 => out.push(len as u8),
            len => {
                out.push(127);
                out.extend_from_slice(&(len as u64).to_be_bytes());
            }
        }
        out.extend_from_slice(payload);
        out
    }

    #[test]
    fn a_call_skips_events_answers_a_ping_and_joins_fragments() {
        let address = browser(|mut stream| {
            let (id, method) = read_command(&mut stream);
            assert_eq!(method, "Page.captureScreenshot");
            let answer = format!(r#"{{"id":{id},"result":{{"data":"AAEC"}}}}"#);
            let (one, two) = answer.as_bytes().split_at(10);
            let mut out = server_frame(true, TEXT, br#"{"method":"Page.frameNavigated"}"#);
            out.extend(server_frame(true, PING, b"hi"));
            out.extend(server_frame(false, TEXT, one));
            out.extend(server_frame(true, 0, two));
            stream.write_all(&out).unwrap();
            // The pong the client owes.
            let mut pong = [0u8; 8];
            stream.read_exact(&mut pong).unwrap();
            assert_eq!(pong[0], 0x80 | PONG);
        });
        let mut cdp = Cdp::connect(&address, "/devtools/page/T1", Duration::from_secs(5)).unwrap();
        let result = cdp
            .call("Page.captureScreenshot", Value::Object(Vec::new()))
            .unwrap();
        assert_eq!(text(&result, "data"), Some("AAEC"));
    }

    #[test]
    fn the_events_that_came_during_a_call_are_read_after_it_in_order() {
        let address = browser(|mut stream| {
            let (id, _) = read_command(&mut stream);
            let mut out = server_frame(true, TEXT, br#"{"method":"Page.one"}"#);
            out.extend(server_frame(true, TEXT, br#"{"method":"Page.two"}"#));
            let answer = format!(r#"{{"id":{id},"result":{{}}}}"#);
            out.extend(server_frame(true, TEXT, answer.as_bytes()));
            // The answer of a command sent without waiting is no event.
            out.extend(server_frame(true, TEXT, br#"{"id":99,"result":{}}"#));
            out.extend(server_frame(true, TEXT, br#"{"method":"Page.three"}"#));
            stream.write_all(&out).unwrap();
            let _ = stream.read(&mut [0u8; 1]);
        });
        let mut cdp = Cdp::connect(&address, "/devtools/page/T1", Duration::from_secs(5)).unwrap();
        cdp.call("A.b", Value::Object(Vec::new())).unwrap();
        for method in ["Page.one", "Page.two", "Page.three"] {
            let event = cdp.next_event(Duration::from_secs(5)).unwrap().unwrap();
            assert_eq!(text(&event, "method"), Some(method));
        }
        assert!(cdp.next_event(Duration::from_millis(20)).unwrap().is_none());
    }

    #[test]
    fn a_wait_that_ends_inside_a_message_loses_nothing_of_it() {
        let (go, wait) = std::sync::mpsc::channel();
        let address = browser(move |mut stream| {
            let event = br#"{"method":"Page.loadEventFired"}"#;
            let (one, two) = event.split_at(10);
            // A first fragment, then half of the frame of the second.
            let second = server_frame(true, 0, two);
            let mut out = server_frame(false, TEXT, one);
            out.extend_from_slice(&second[..5]);
            stream.write_all(&out).unwrap();
            wait.recv().unwrap();
            stream.write_all(&second[5..]).unwrap();
            stream.write_all(&server_frame(true, PING, b"")).unwrap();
            let mut pong = [0u8; 6];
            stream.read_exact(&mut pong).unwrap();
            assert_eq!(pong[0], 0x80 | PONG);
        });
        let mut cdp = Cdp::connect(&address, "/devtools/page/T1", Duration::from_secs(5)).unwrap();
        assert!(
            cdp.next_event(Duration::from_millis(100))
                .unwrap()
                .is_none()
        );
        go.send(()).unwrap();
        let event = cdp.next_event(Duration::from_secs(5)).unwrap().unwrap();
        assert_eq!(text(&event, "method"), Some("Page.loadEventFired"));
        // The ping is answered while waiting; then the browser is gone.
        assert!(matches!(
            cdp.next_event(Duration::from_secs(5)),
            Err(CdpError::Connection(_))
        ));
    }

    #[test]
    fn an_error_of_the_browser_keeps_its_code_and_message() {
        let address = browser(|mut stream| {
            let (id, _) = read_command(&mut stream);
            let answer = format!(
                r#"{{"id":{id},"error":{{"code":-32601,"message":"'X.y' wasn't found"}}}}"#
            );
            stream
                .write_all(&server_frame(true, TEXT, answer.as_bytes()))
                .unwrap();
        });
        let mut cdp = Cdp::connect(&address, "/devtools/page/T1", Duration::from_secs(5)).unwrap();
        match cdp.call("X.y", Value::Object(Vec::new())) {
            Err(CdpError::Refused { code, message }) => {
                assert_eq!(code, -32601);
                assert_eq!(message, "'X.y' wasn't found");
            }
            other => panic!("{other:?}"),
        }
    }

    #[test]
    fn a_closed_connection_and_a_refused_upgrade_are_connection_errors() {
        let address = browser(|mut stream| {
            let _ = read_command(&mut stream);
            stream.write_all(&server_frame(true, CLOSE, b"")).unwrap();
        });
        let mut cdp = Cdp::connect(&address, "/devtools/page/T1", Duration::from_secs(5)).unwrap();
        assert!(matches!(
            cdp.call("A.b", Value::Object(Vec::new())),
            Err(CdpError::Connection(_))
        ));

        let listener = TcpListener::bind("127.0.0.1:0").unwrap();
        let address = listener.local_addr().unwrap().to_string();
        std::thread::spawn(move || {
            let (mut stream, _) = listener.accept().unwrap();
            let mut request = [0u8; 1024];
            let _ = stream.read(&mut request);
            let _ = stream.write_all(b"HTTP/1.1 403 Forbidden\r\n\r\n");
        });
        match Cdp::connect(&address, "/devtools/page/T1", Duration::from_secs(5)) {
            Err(CdpError::Connection(cause)) => assert!(cause.contains("403"), "{cause}"),
            Ok(_) => panic!("connected"),
            Err(other) => panic!("{other:?}"),
        }
    }
}
