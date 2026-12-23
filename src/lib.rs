//! Framing for XML Cursor on Target streams.
pub mod audit;
pub mod browser_map;
pub mod channel;
pub mod device;
pub mod directory;
pub mod emergency;
pub mod encoding;
pub mod enrollment;
pub mod event_sink;
pub mod federation;
mod federation_proto;
mod federation_v2;
pub mod geofence;
pub mod history;
pub mod https;
pub mod listener;
pub mod mbtiles;
pub mod metrics;
pub mod mission;
pub mod monitor;
pub mod package;
pub mod plugin;
pub mod profile;
pub mod relay;
pub mod server;
mod shared_geometry;
pub mod shared_point;
pub mod state_backup;
pub mod store_registry;
mod tak_proto;
pub mod udp_ingest;
pub mod video;
use quick_xml::{Reader, events::Event};
use std::io::{self, BufRead, BufReader, ErrorKind, Read};

fn xml_space(byte: u8) -> bool {
    matches!(byte, b' ' | b'\n' | b'\r' | b'\t')
}

/// Maximum encoded bytes in one frame, including its optional XML declaration.
pub const MAX_EVENT_BYTES: usize = 1024 * 1024;

/// Reads one original XML event at a time. An error terminates this stream.
pub struct CotReader<R> {
    input: BufReader<R>,
    finished: bool,
    max_bytes: usize,
}

impl<R: Read> CotReader<R> {
    /// Return unread bytes as well as the transport when switching encodings.
    pub(crate) fn into_buffered(self) -> BufReader<R> {
        self.input
    }
    pub fn new(input: R) -> Self {
        Self::with_limit(input, MAX_EVENT_BYTES)
    }

    pub fn with_limit(input: R, max_bytes: usize) -> Self {
        Self {
            max_bytes,
            input: BufReader::new(input),
            finished: false,
        }
    }

    fn read_frame(&mut self, on_start: impl FnOnce()) -> io::Result<Option<Vec<u8>>> {
        // Ignore XML whitespace between frames without storing it.
        loop {
            let available = match self.input.fill_buf() {
                Err(e) if e.kind() == ErrorKind::Interrupted => continue,
                other => other?,
            };
            if available.is_empty() {
                return Ok(None);
            }
            let spaces = available.iter().take_while(|&&b| xml_space(b)).count();
            if spaces == 0 {
                if available[0] != b'<' {
                    return Err(io::Error::new(
                        ErrorKind::InvalidData,
                        "expected XML markup",
                    ));
                }
                break;
            }
            self.input.consume(spaces);
        }
        // Signal at the framing boundary, including bytes already read ahead.
        // Whitespace between events is idle time, not an incomplete frame.
        on_start();

        let mut capture = FrameInput {
            input: &mut self.input,
            frame: Vec::new(),
            max_bytes: self.max_bytes,
        };
        let mut reader = Reader::from_reader(&mut capture);
        let mut token = Vec::new();
        let mut depth = 0;
        loop {
            let event = reader.read_event_into(&mut token).map_err(|e| match e {
                quick_xml::Error::Io(err) => io::Error::new(err.kind(), err),
                other => io::Error::new(ErrorKind::InvalidData, other),
            })?;
            match event {
                Event::Start(ref tag) | Event::Empty(ref tag)
                    if depth == 0 && tag.name().as_ref() != b"event" =>
                {
                    return Err(io::Error::new(
                        ErrorKind::InvalidData,
                        "expected event root",
                    ));
                }
                Event::Start(_) => depth += 1,
                Event::Empty(_) if depth == 0 => break,
                Event::End(_) => {
                    depth -= 1;
                    if depth == 0 {
                        break;
                    }
                }
                Event::Eof => {
                    return Err(io::Error::new(
                        ErrorKind::UnexpectedEof,
                        "incomplete CoT frame",
                    ));
                }
                Event::DocType(_) => {
                    return Err(io::Error::new(
                        ErrorKind::InvalidData,
                        "DOCTYPE is unsupported",
                    ));
                }
                Event::Decl(_) if depth == 0 => (),
                Event::Text(text) if depth == 0 && text.iter().copied().all(xml_space) => {}
                Event::Comment(_) | Event::PI(_) => (),
                _ if depth == 0 => {
                    return Err(io::Error::new(
                        ErrorKind::InvalidData,
                        "expected event root",
                    ));
                }
                _ => (),
            }
            token.clear();
        }
        Ok(Some(capture.frame))
    }

    pub(crate) fn next_with_frame_start(
        &mut self,
        on_start: impl FnOnce(),
    ) -> Option<io::Result<Vec<u8>>> {
        if self.finished {
            return None;
        }
        let frame = self.read_frame(on_start);
        self.finished = !matches!(frame, Ok(Some(_)));
        frame.transpose()
    }
}

impl<R: Read> Iterator for CotReader<R> {
    type Item = io::Result<Vec<u8>>;

    fn next(&mut self) -> Option<Self::Item> {
        self.next_with_frame_start(|| {})
    }
}

// Capture bytes on consumption, not on read-ahead: the buffer can already
// contain the start of the next event when the XML reader finishes this one.
struct FrameInput<'a, R> {
    input: &'a mut BufReader<R>,
    frame: Vec<u8>,
    max_bytes: usize,
}

impl<R: Read> BufRead for FrameInput<'_, R> {
    fn fill_buf(&mut self) -> io::Result<&[u8]> {
        let remaining = self.max_bytes - self.frame.len();
        if remaining == 0 {
            return Err(io::Error::new(
                ErrorKind::InvalidData,
                "CoT event exceeds configured byte limit",
            ));
        }
        let buf = self.input.fill_buf()?;
        Ok(&buf[..buf.len().min(remaining)])
    }

    fn consume(&mut self, size: usize) {
        self.frame.extend_from_slice(&self.input.buffer()[..size]);
        self.input.consume(size);
    }
}

impl<R: Read> Read for FrameInput<'_, R> {
    fn read(&mut self, out: &mut [u8]) -> io::Result<usize> {
        if out.is_empty() {
            return Ok(0);
        }
        let count = self.fill_buf()?.read(out)?;
        self.consume(count);
        Ok(count)
    }
}
