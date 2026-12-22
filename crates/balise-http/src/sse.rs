//! The wire format of server-sent events, read as it arrives (WHATWG HTML, "Server-sent
//! events"). Unlike a browser, it refuses bytes that are not UTF-8 and bounds each event.

use std::time::Duration;

use bytes::{Buf, Bytes};

use crate::client::StreamFailure;

/// How much longer than `max_event` a line may be: its field name and separator.
const LINE_SLACK: usize = 64;

/// One event, as the service wrote it.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) struct Event {
    pub name: String,
    pub id: Option<String>,
    pub data: String,
}

pub(crate) struct Parser {
    /// What is left to read of the last bytes received.
    chunk: Bytes,
    /// The line being received.
    line: Vec<u8>,
    /// The last line ended with `\r`: a `\n` that follows belongs to it.
    after_cr: bool,
    first_line: bool,
    name: String,
    /// The data of the event being received, each line followed by `\n`.
    data: String,
    /// The `id` of the event being received, empty to forget the last one.
    id: Option<String>,
    /// The id of the last event received whole.
    pub last_id: Option<String>,
    pub retry: Option<Duration>,
    pub max: usize,
}

impl Parser {
    pub fn new(last_id: Option<String>, max: usize) -> Parser {
        Parser {
            chunk: Bytes::new(),
            line: Vec::new(),
            after_cr: false,
            first_line: true,
            name: String::new(),
            data: String::new(),
            id: None,
            last_id,
            retry: None,
            max,
        }
    }

    /// Takes the next bytes received, once [`next`](Self::next) has returned `None`.
    pub fn feed(&mut self, chunk: Bytes) {
        self.chunk = chunk;
    }

    /// The next event the bytes received complete, if any.
    pub fn next(&mut self) -> Result<Option<Event>, StreamFailure> {
        while !self.chunk.is_empty() {
            if std::mem::take(&mut self.after_cr) && self.chunk[0] == b'\n' {
                self.chunk.advance(1);
                continue;
            }
            let end = self.chunk.iter().position(|b| matches!(b, b'\r' | b'\n'));
            let taken = end.unwrap_or(self.chunk.len());
            if self.line.len() + taken > self.max.saturating_add(LINE_SLACK) {
                return Err(StreamFailure::TooLarge(self.max));
            }
            self.line.extend_from_slice(&self.chunk[..taken]);
            let Some(end) = end else {
                self.chunk.clear();
                break;
            };
            self.after_cr = self.chunk[end] == b'\r';
            self.chunk.advance(end + 1);
            if let Some(event) = self.end_line()? {
                return Ok(Some(event));
            }
        }
        Ok(None)
    }

    fn end_line(&mut self) -> Result<Option<Event>, StreamFailure> {
        let bytes = std::mem::take(&mut self.line);
        let mut line = std::str::from_utf8(&bytes).map_err(|_| StreamFailure::InvalidUtf8)?;
        if std::mem::take(&mut self.first_line) {
            line = line.strip_prefix('\u{feff}').unwrap_or(line);
        }
        if line.is_empty() {
            return Ok(self.dispatch());
        }
        let (field, value) = line.split_once(':').unwrap_or((line, ""));
        let value = value.strip_prefix(' ').unwrap_or(value);
        match field {
            "event" => self.name = value.to_string(),
            "data" => {
                // The data so far, the `\n` that joins included, then this line.
                if self.data.len() + value.len() > self.max {
                    return Err(StreamFailure::TooLarge(self.max));
                }
                self.data.push_str(value);
                self.data.push('\n');
            }
            "id" if !value.contains('\0') => self.id = Some(value.to_string()),
            "retry" if value.bytes().all(|b| b.is_ascii_digit()) => {
                if let Ok(millis) = value.parse() {
                    self.retry = Some(Duration::from_millis(millis));
                }
            }
            // A comment (`:`), or a field this format does not have.
            _ => {}
        }
        Ok(None)
    }

    /// The end of a block. Its id counts from here only: an event cut halfway was not
    /// received, and resuming must ask for it again.
    fn dispatch(&mut self) -> Option<Event> {
        let id = self
            .id
            .take()
            .map(|id| Some(id).filter(|id| !id.is_empty()));
        if let Some(id) = &id {
            self.last_id.clone_from(id);
        }
        let name = std::mem::take(&mut self.name);
        let mut data = std::mem::take(&mut self.data);
        // No `data` field: nothing to give.
        data.pop()?;
        Some(Event {
            name: match name.is_empty() {
                true => "message".to_string(),
                false => name,
            },
            id: id.flatten(),
            data,
        })
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// The events of `chunks`, received one after the other.
    fn read(parser: &mut Parser, chunks: &[&[u8]]) -> Result<Vec<Event>, StreamFailure> {
        let mut events = Vec::new();
        for chunk in chunks {
            parser.feed(Bytes::copy_from_slice(chunk));
            while let Some(event) = parser.next()? {
                events.push(event);
            }
        }
        Ok(events)
    }

    fn event(name: &str, id: Option<&str>, data: &str) -> Event {
        Event {
            name: name.into(),
            id: id.map(Into::into),
            data: data.into(),
        }
    }

    #[test]
    fn fields_comments_and_several_events_in_one_chunk_are_read() {
        let mut parser = Parser::new(None, 1024);
        let events = read(
            &mut parser,
            &[b"\xef\xbb\xbf: hello\nevent: metric\nid: 1\ndata: a\ndata:b\ndata:  c\nretry: 250\n\
                nonsense: x\n\ndata\n\nevent: unused\n\ndata: d\n\nretry: soon\ndata: lost"],
        )
        .unwrap();
        assert_eq!(
            events,
            [
                event("metric", Some("1"), "a\nb\n c"),
                event("message", None, ""),
                event("message", None, "d"),
            ]
        );
        assert_eq!(parser.last_id.as_deref(), Some("1"));
        assert_eq!(parser.retry, Some(Duration::from_millis(250)));
    }

    #[test]
    fn line_ends_and_characters_split_across_chunks_are_read() {
        let text = "data: é\r\ndata: b\r\rdata: c\n\r\n".as_bytes();
        let expected = [event("message", None, "é\nb"), event("message", None, "c")];
        for at in 0..=text.len() {
            let mut parser = Parser::new(None, 1024);
            let events = read(&mut parser, &[&text[..at], &text[at..]]).unwrap();
            assert_eq!(events, expected, "split at {at}");
        }
        let mut parser = Parser::new(None, 1024);
        let bytes: Vec<&[u8]> = text.chunks(1).collect();
        assert_eq!(read(&mut parser, &bytes).unwrap(), expected);
    }

    #[test]
    fn the_last_id_is_that_of_the_last_block_received_whole() {
        let mut parser = Parser::new(Some("0".into()), 1024);
        read(&mut parser, &[b"data: a\n\n"]).unwrap();
        assert_eq!(parser.last_id.as_deref(), Some("0"));
        read(&mut parser, &[b"id: 1\ndata: a\n\nid: 2\ndata: b\n"]).unwrap();
        assert_eq!(parser.last_id.as_deref(), Some("1"));
        read(&mut parser, &[b"\n"]).unwrap();
        assert_eq!(parser.last_id.as_deref(), Some("2"));
        // A block without data moves it too; a NUL is ignored; an empty one forgets it.
        read(&mut parser, &[b"id: 3\n\nid: a\0b\n\n"]).unwrap();
        assert_eq!(parser.last_id.as_deref(), Some("3"));
        read(&mut parser, &[b"id:\n\n"]).unwrap();
        assert_eq!(parser.last_id, None);
    }

    #[test]
    fn an_event_over_the_limit_is_refused_and_heartbeats_do_not_count() {
        let mut parser = Parser::new(None, 8);
        let beats = ": ping\n".repeat(100);
        let events = read(&mut parser, &[beats.as_bytes(), b"data: 12345678\n\n"]).unwrap();
        assert_eq!(events.len(), 1);
        let long = "x".repeat(100);
        for text in [
            "data: 123456789\n\n".to_string(),
            "data: 1234\ndata: 5678\n\n".to_string(),
            format!(": {long}"),
            "data:\n".repeat(20),
        ] {
            let mut parser = Parser::new(None, 8);
            assert!(
                matches!(
                    read(&mut parser, &[text.as_bytes()]),
                    Err(StreamFailure::TooLarge(8))
                ),
                "{text}"
            );
        }
    }

    #[test]
    fn bytes_that_are_not_utf8_are_refused() {
        let mut parser = Parser::new(None, 64);
        assert!(matches!(
            read(&mut parser, &[b"data: \xff\n"]),
            Err(StreamFailure::InvalidUtf8)
        ));
    }
}
