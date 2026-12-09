//! JSON Lines control-channel reader and writer (`stdin` / `stdout`) with incremental
//! maximum line-length enforcement.
//!
//! See Section 4.1 of `docs/vpn-plugin-protocol.md`:
//! - Each line is one UTF-8 JSON object (`{...}`) terminated by `\n` (optional `\r` before `\n`
//!   is stripped on input; UTF-8 BOM is forbidden).
//! - Maximum line length is `1,048,576` bytes (1 MiB) including the terminating `\n`.
//! - Overlong lines are rejected incrementally without unbounded buffer growth while consuming
//!   through the offending line's `\n` so the reader stays usable for subsequent lines.
//! - Writers reject messages exceeding `max_line_len` before writing and flush after every `\n`.

use std::io::{self, BufRead, Write};
use std::str::Utf8Error;

use serde::de::DeserializeOwned;
use serde::Serialize;
use thiserror::Error;

/// Maximum control-channel line length in bytes, including the terminating `\n` (1 MiB).
pub const MAX_CONTROL_LINE_LEN: usize = 1_048_576;

/// Errors returned while reading or writing JSON Lines control messages.
#[derive(Debug, Error)]
pub enum ControlError {
    #[error("control channel I/O error: {0}")]
    Io(#[from] io::Error),

    #[error("control message line exceeds maximum length of {max_len} bytes")]
    LineTooLong { max_len: usize },

    #[error("control message line is not valid UTF-8: {0}")]
    InvalidUtf8(#[from] Utf8Error),

    #[error("control message line must not start with a UTF-8 BOM")]
    Utf8Bom,

    #[error("control message must be a JSON object (`{{...}}`)")]
    NonObjectJson,

    #[error("control message JSON error: {0}")]
    Json(#[from] serde_json::Error),
}

enum LineStep {
    Eof,
    FoundNewline { take: usize, overlong: bool },
    Chunk { len: usize, overlong: bool },
}

fn inspect_available_chunk(available: &[u8], current_len: usize, max_len: usize) -> LineStep {
    if available.is_empty() {
        return LineStep::Eof;
    }
    if let Some(nl_pos) = available.iter().position(|&b| b == b'\n') {
        let take = nl_pos + 1;
        let overlong = current_len.saturating_add(take) > max_len;
        LineStep::FoundNewline { take, overlong }
    } else {
        let len = available.len();
        let overlong = current_len.saturating_add(len) > max_len;
        LineStep::Chunk { len, overlong }
    }
}

fn read_bounded_line<R: BufRead + ?Sized>(
    reader: &mut R,
    max_len: usize,
    buf: &mut Vec<u8>,
) -> Result<bool, ControlError> {
    buf.clear();
    if max_len == 0 {
        return Err(ControlError::LineTooLong { max_len });
    }

    loop {
        let step = {
            let available = match reader.fill_buf() {
                Ok(b) => b,
                Err(e) if e.kind() == io::ErrorKind::Interrupted => continue,
                Err(e) => return Err(ControlError::Io(e)),
            };
            let step = inspect_available_chunk(available, buf.len(), max_len);
            match step {
                LineStep::FoundNewline {
                    take,
                    overlong: false,
                } => buf.extend_from_slice(&available[..take]),
                LineStep::Chunk {
                    len,
                    overlong: false,
                } => buf.extend_from_slice(&available[..len]),
                LineStep::Eof
                | LineStep::FoundNewline { overlong: true, .. }
                | LineStep::Chunk { overlong: true, .. } => {}
            }
            step
        };

        match step {
            LineStep::Eof => return Ok(!buf.is_empty()),
            LineStep::FoundNewline {
                take,
                overlong: false,
            } => {
                reader.consume(take);
                return Ok(true);
            }
            LineStep::FoundNewline {
                take,
                overlong: true,
            } => {
                reader.consume(take);
                buf.clear();
                return Err(ControlError::LineTooLong { max_len });
            }
            LineStep::Chunk {
                len,
                overlong: false,
            } => {
                reader.consume(len);
            }
            LineStep::Chunk {
                len,
                overlong: true,
            } => {
                reader.consume(len);
                buf.clear();
                drain_until_newline(reader)?;
                return Err(ControlError::LineTooLong { max_len });
            }
        }
    }
}

fn drain_until_newline<R: BufRead + ?Sized>(reader: &mut R) -> Result<(), ControlError> {
    loop {
        let (consume_amt, done) = {
            let available = match reader.fill_buf() {
                Ok(b) => b,
                Err(e) if e.kind() == io::ErrorKind::Interrupted => continue,
                Err(e) => return Err(ControlError::Io(e)),
            };
            if available.is_empty() {
                (0, true)
            } else if let Some(nl_pos) = available.iter().position(|&b| b == b'\n') {
                (nl_pos + 1, true)
            } else {
                (available.len(), false)
            }
        };

        if consume_amt > 0 {
            reader.consume(consume_amt);
        }
        if done {
            return Ok(());
        }
    }
}

fn parse_json_object_line<T: DeserializeOwned>(raw: &[u8]) -> Result<T, ControlError> {
    let without_lf = raw.strip_suffix(b"\n").unwrap_or(raw);
    let without_crlf = without_lf.strip_suffix(b"\r").unwrap_or(without_lf);
    let text = std::str::from_utf8(without_crlf)?;

    if text.starts_with('\u{FEFF}') {
        return Err(ControlError::Utf8Bom);
    }

    let trimmed = text.trim_matches(&[' ', '\t', '\r'][..]);
    if !trimmed.starts_with('{') || !trimmed.ends_with('}') {
        let _: serde_json::Value = serde_json::from_str(text)?;
        return Err(ControlError::NonObjectJson);
    }

    let msg = serde_json::from_str(text)?;
    Ok(msg)
}

fn encode_json_object_line<T: Serialize>(
    msg: &T,
    max_len: usize,
) -> Result<Vec<u8>, ControlError> {
    let mut bytes = serde_json::to_vec(msg)?;
    if bytes.first() != Some(&b'{') || bytes.last() != Some(&b'}') {
        return Err(ControlError::NonObjectJson);
    }
    bytes.push(b'\n');
    if bytes.len() > max_len {
        return Err(ControlError::LineTooLong { max_len });
    }
    Ok(bytes)
}

/// Reads a single JSON Lines control message from `reader` enforcing [`MAX_CONTROL_LINE_LEN`].
///
/// Returns `Ok(None)` on clean EOF at a line boundary.
pub fn read_message<R, T>(reader: &mut R) -> Result<Option<T>, ControlError>
where
    R: BufRead + ?Sized,
    T: DeserializeOwned,
{
    let mut buf = Vec::new();
    if !read_bounded_line(reader, MAX_CONTROL_LINE_LEN, &mut buf)? {
        return Ok(None);
    }
    parse_json_object_line(&buf).map(Some)
}

/// Serializes `msg` as a `\n`-terminated JSON object line (enforcing [`MAX_CONTROL_LINE_LEN`]),
/// writes it to `writer`, and flushes `writer`.
pub fn write_message<W, T>(writer: &mut W, msg: &T) -> Result<(), ControlError>
where
    W: Write + ?Sized,
    T: Serialize,
{
    let bytes = encode_json_object_line(msg, MAX_CONTROL_LINE_LEN)?;
    writer.write_all(&bytes)?;
    writer.flush()?;
    Ok(())
}

/// Reusable synchronous JSON Lines reader over [`std::io::BufRead`] with bounded line length.
#[derive(Debug)]
pub struct ControlReader<R> {
    reader: R,
    buf: Vec<u8>,
    max_line_len: usize,
}

impl<R: BufRead> ControlReader<R> {
    /// Wraps `reader` using [`MAX_CONTROL_LINE_LEN`] (`1,048,576` bytes).
    pub fn new(reader: R) -> Self {
        Self::with_max_line_len(reader, MAX_CONTROL_LINE_LEN)
    }

    /// Wraps `reader` with a custom `max_line_len` (including the terminating `\n`).
    pub fn with_max_line_len(reader: R, max_line_len: usize) -> Self {
        Self {
            reader,
            buf: Vec::new(),
            max_line_len,
        }
    }

    /// Returns the configured maximum line length in bytes.
    pub const fn max_line_len(&self) -> usize {
        self.max_line_len
    }

    /// Reads and deserializes the next JSON object line, or returns `Ok(None)` on EOF.
    ///
    /// If a line exceeds `max_line_len`, drains through that line's terminating `\n` and
    /// returns [`ControlError::LineTooLong`], leaving `self` positioned at the next line.
    pub fn read_message<T: DeserializeOwned>(&mut self) -> Result<Option<T>, ControlError> {
        if !read_bounded_line(&mut self.reader, self.max_line_len, &mut self.buf)? {
            return Ok(None);
        }
        parse_json_object_line(&self.buf).map(Some)
    }

    /// Borrows the underlying reader.
    pub const fn inner(&self) -> &R {
        &self.reader
    }

    /// Mutably borrows the underlying reader.
    pub fn inner_mut(&mut self) -> &mut R {
        &mut self.reader
    }

    /// Unwraps and returns the underlying reader.
    pub fn into_inner(self) -> R {
        self.reader
    }
}

/// Reusable synchronous JSON Lines writer over [`std::io::Write`] with bounded line length.
#[derive(Debug)]
pub struct ControlWriter<W> {
    writer: W,
    max_line_len: usize,
}

impl<W: Write> ControlWriter<W> {
    /// Wraps `writer` using [`MAX_CONTROL_LINE_LEN`] (`1,048,576` bytes).
    pub fn new(writer: W) -> Self {
        Self::with_max_line_len(writer, MAX_CONTROL_LINE_LEN)
    }

    /// Wraps `writer` with a custom `max_line_len` (including the terminating `\n`).
    pub fn with_max_line_len(writer: W, max_line_len: usize) -> Self {
        Self {
            writer,
            max_line_len,
        }
    }

    /// Returns the configured maximum line length in bytes.
    pub const fn max_line_len(&self) -> usize {
        self.max_line_len
    }

    /// Serializes `msg` as a single JSON object line, writes it with a trailing `\n`,
    /// and flushes the underlying stream.
    pub fn write_message<T: Serialize>(&mut self, msg: &T) -> Result<(), ControlError> {
        let bytes = encode_json_object_line(msg, self.max_line_len)?;
        self.writer.write_all(&bytes)?;
        self.writer.flush()?;
        Ok(())
    }

    /// Borrows the underlying writer.
    pub const fn inner(&self) -> &W {
        &self.writer
    }

    /// Mutably borrows the underlying writer.
    pub fn inner_mut(&mut self) -> &mut W {
        &mut self.writer
    }

    /// Unwraps and returns the underlying writer.
    pub fn into_inner(self) -> W {
        self.writer
    }
}

#[cfg(feature = "tokio")]
mod async_control {
    use std::io;

    use serde::de::DeserializeOwned;
    use serde::Serialize;
    use tokio::io::{AsyncBufRead, AsyncBufReadExt, AsyncWrite, AsyncWriteExt};

    use super::{
        encode_json_object_line, inspect_available_chunk, parse_json_object_line, ControlError,
        LineStep, MAX_CONTROL_LINE_LEN,
    };

    async fn read_bounded_line_async<R>(
        reader: &mut R,
        max_len: usize,
        buf: &mut Vec<u8>,
    ) -> Result<bool, ControlError>
    where
        R: AsyncBufRead + Unpin + ?Sized,
    {
        buf.clear();
        if max_len == 0 {
            return Err(ControlError::LineTooLong { max_len });
        }

        loop {
            let step = {
                let available = match reader.fill_buf().await {
                    Ok(b) => b,
                    Err(e) if e.kind() == io::ErrorKind::Interrupted => continue,
                    Err(e) => return Err(ControlError::Io(e)),
                };
                let step = inspect_available_chunk(available, buf.len(), max_len);
                match step {
                    LineStep::FoundNewline {
                        take,
                        overlong: false,
                    } => buf.extend_from_slice(&available[..take]),
                    LineStep::Chunk {
                        len,
                        overlong: false,
                    } => buf.extend_from_slice(&available[..len]),
                    LineStep::Eof
                    | LineStep::FoundNewline { overlong: true, .. }
                    | LineStep::Chunk { overlong: true, .. } => {}
                }
                step
            };

            match step {
                LineStep::Eof => return Ok(!buf.is_empty()),
                LineStep::FoundNewline {
                    take,
                    overlong: false,
                } => {
                    reader.consume(take);
                    return Ok(true);
                }
                LineStep::FoundNewline {
                    take,
                    overlong: true,
                } => {
                    reader.consume(take);
                    buf.clear();
                    return Err(ControlError::LineTooLong { max_len });
                }
                LineStep::Chunk {
                    len,
                    overlong: false,
                } => {
                    reader.consume(len);
                }
                LineStep::Chunk {
                    len,
                    overlong: true,
                } => {
                    reader.consume(len);
                    buf.clear();
                    drain_until_newline_async(reader).await?;
                    return Err(ControlError::LineTooLong { max_len });
                }
            }
        }
    }

    async fn drain_until_newline_async<R>(reader: &mut R) -> Result<(), ControlError>
    where
        R: AsyncBufRead + Unpin + ?Sized,
    {
        loop {
            let (consume_amt, done) = {
                let available = match reader.fill_buf().await {
                    Ok(b) => b,
                    Err(e) if e.kind() == io::ErrorKind::Interrupted => continue,
                    Err(e) => return Err(ControlError::Io(e)),
                };
                if available.is_empty() {
                    (0, true)
                } else if let Some(nl_pos) = available.iter().position(|&b| b == b'\n') {
                    (nl_pos + 1, true)
                } else {
                    (available.len(), false)
                }
            };

            if consume_amt > 0 {
                reader.consume(consume_amt);
            }
            if done {
                return Ok(());
            }
        }
    }

    /// Reads a single JSON Lines control message asynchronously enforcing [`MAX_CONTROL_LINE_LEN`].
    pub async fn read_message_async<R, T>(reader: &mut R) -> Result<Option<T>, ControlError>
    where
        R: AsyncBufRead + Unpin + ?Sized,
        T: DeserializeOwned,
    {
        let mut buf = Vec::new();
        if !read_bounded_line_async(reader, MAX_CONTROL_LINE_LEN, &mut buf).await? {
            return Ok(None);
        }
        parse_json_object_line(&buf).map(Some)
    }

    /// Serializes `msg` as a `\n`-terminated JSON object line, writes it asynchronously,
    /// and flushes `writer`.
    pub async fn write_message_async<W, T>(writer: &mut W, msg: &T) -> Result<(), ControlError>
    where
        W: AsyncWrite + Unpin + ?Sized,
        T: Serialize,
    {
        let bytes = encode_json_object_line(msg, MAX_CONTROL_LINE_LEN)?;
        writer.write_all(&bytes).await?;
        writer.flush().await?;
        Ok(())
    }

    /// Reusable async JSON Lines reader over [`tokio::io::AsyncBufRead`].
    #[derive(Debug)]
    pub struct AsyncControlReader<R> {
        reader: R,
        buf: Vec<u8>,
        max_line_len: usize,
    }

    impl<R: AsyncBufRead + Unpin> AsyncControlReader<R> {
        /// Wraps `reader` using [`MAX_CONTROL_LINE_LEN`] (`1,048,576` bytes).
        pub fn new(reader: R) -> Self {
            Self::with_max_line_len(reader, MAX_CONTROL_LINE_LEN)
        }

        /// Wraps `reader` with a custom `max_line_len` (including the terminating `\n`).
        pub fn with_max_line_len(reader: R, max_line_len: usize) -> Self {
            Self {
                reader,
                buf: Vec::new(),
                max_line_len,
            }
        }

        /// Returns the configured maximum line length in bytes.
        pub const fn max_line_len(&self) -> usize {
            self.max_line_len
        }

        /// Reads and deserializes the next JSON object line, or returns `Ok(None)` on EOF.
        ///
        /// If a line exceeds `max_line_len`, drains through that line's terminating `\n`
        /// and returns [`ControlError::LineTooLong`], leaving `self` usable for the next line.
        pub async fn read_message<T: DeserializeOwned>(&mut self) -> Result<Option<T>, ControlError> {
            if !read_bounded_line_async(&mut self.reader, self.max_line_len, &mut self.buf).await? {
                return Ok(None);
            }
            parse_json_object_line(&self.buf).map(Some)
        }

        /// Borrows the underlying async reader.
        pub const fn inner(&self) -> &R {
            &self.reader
        }

        /// Mutably borrows the underlying async reader.
        pub fn inner_mut(&mut self) -> &mut R {
            &mut self.reader
        }

        /// Unwraps and returns the underlying async reader.
        pub fn into_inner(self) -> R {
            self.reader
        }
    }

    /// Reusable async JSON Lines writer over [`tokio::io::AsyncWrite`].
    #[derive(Debug)]
    pub struct AsyncControlWriter<W> {
        writer: W,
        max_line_len: usize,
    }

    impl<W: AsyncWrite + Unpin> AsyncControlWriter<W> {
        /// Wraps `writer` using [`MAX_CONTROL_LINE_LEN`] (`1,048,576` bytes).
        pub fn new(writer: W) -> Self {
            Self::with_max_line_len(writer, MAX_CONTROL_LINE_LEN)
        }

        /// Wraps `writer` with a custom `max_line_len` (including the terminating `\n`).
        pub fn with_max_line_len(writer: W, max_line_len: usize) -> Self {
            Self {
                writer,
                max_line_len,
            }
        }

        /// Returns the configured maximum line length in bytes.
        pub const fn max_line_len(&self) -> usize {
            self.max_line_len
        }

        /// Serializes `msg` as a single JSON object line, writes it with a trailing `\n`,
        /// and flushes the underlying async stream.
        pub async fn write_message<T: Serialize>(&mut self, msg: &T) -> Result<(), ControlError> {
            let bytes = encode_json_object_line(msg, self.max_line_len)?;
            self.writer.write_all(&bytes).await?;
            self.writer.flush().await?;
            Ok(())
        }

        /// Borrows the underlying async writer.
        pub const fn inner(&self) -> &W {
            &self.writer
        }

        /// Mutably borrows the underlying async writer.
        pub fn inner_mut(&mut self) -> &mut W {
            &mut self.writer
        }

        /// Unwraps and returns the underlying async writer.
        pub fn into_inner(self) -> W {
            self.writer
        }
    }
}

#[cfg(feature = "tokio")]
pub use self::async_control::{
    read_message_async, write_message_async, AsyncControlReader, AsyncControlWriter,
};

#[cfg(test)]
mod tests {
    use std::io::{BufReader, Cursor};

    use crate::messages::{
        HostHelloMessage, HostToPlugin, LogLevel, LogMessage, PluginToHost, StatsMessage,
    };

    use super::*;

    #[test]
    fn sync_round_trip_and_crlf_stripping() {
        let mut out = Vec::new();
        {
            let mut writer = ControlWriter::new(&mut out);
            writer
                .write_message(&HostToPlugin::Hello(HostHelloMessage {
                    min_protocol: 1,
                    max_protocol: 1,
                    features: vec![],
                }))
                .unwrap();
            writer.write_message(&HostToPlugin::Stop).unwrap();
        }

        // Convert `\n` to `\r\n` to verify optional CR stripping on input.
        let crlf_bytes = String::from_utf8(out)
            .unwrap()
            .replace('\n', "\r\n")
            .into_bytes();

        let mut reader = ControlReader::new(Cursor::new(crlf_bytes));
        assert_eq!(
            reader.read_message::<HostToPlugin>().unwrap(),
            Some(HostToPlugin::Hello(HostHelloMessage {
                min_protocol: 1,
                max_protocol: 1,
                features: vec![],
            }))
        );
        assert_eq!(
            reader.read_message::<HostToPlugin>().unwrap(),
            Some(HostToPlugin::Stop)
        );
        assert_eq!(reader.read_message::<HostToPlugin>().unwrap(), None);
    }

    #[test]
    fn overlong_line_errors_and_reader_stays_usable_for_next_line() {
        // Test both single-chunk and multi-chunk `BufReader` draining with a small cap (32 bytes)
        // and with the spec's full 1 MiB (`MAX_CONTROL_LINE_LEN`) cap.
        let valid_before = b"{\"type\":\"stop\"}\n"; // 16 bytes (<= 32)
        let exact_limit = b"{\"type\":\"stop\",\"a\":\"1234567890\"}\n"; // 33 bytes -> over 32, exact at 33
        let overlong_multi_chunk = format!(
            "{{\"type\":\"log\",\"level\":\"info\",\"message\":\"{}\"}}\n",
            "x".repeat(200)
        );
        let valid_after = b"{\"type\":\"hello\",\"minProtocol\":1,\"maxProtocol\":1}\n";

        let mut stream = Vec::new();
        stream.extend_from_slice(valid_before);
        stream.extend_from_slice(exact_limit);
        stream.extend_from_slice(overlong_multi_chunk.as_bytes());
        stream.extend_from_slice(valid_after);

        // Use a tiny 11-byte BufReader capacity to force multi-chunk `fill_buf` draining.
        let buf_reader = BufReader::with_capacity(11, Cursor::new(stream));
        let mut reader = ControlReader::with_max_line_len(buf_reader, 33);

        assert_eq!(
            reader.read_message::<HostToPlugin>().unwrap(),
            Some(HostToPlugin::Stop)
        );
        // Exactly 33 bytes including `\n` must succeed under max_line_len == 33.
        assert_eq!(
            reader.read_message::<HostToPlugin>().unwrap(),
            Some(HostToPlugin::Stop)
        );
        // The 200+ byte line must return `LineTooLong` and drain up to its `\n`.
        assert!(matches!(
            reader.read_message::<PluginToHost>(),
            Err(ControlError::LineTooLong { max_len: 33 })
        ));

        // Now raise or create a reader at the exact remaining offset: even with max_line_len == 64,
        // the next line (`valid_after`, 49 bytes) must be intact at byte 0!
        let mut inner = reader.into_inner();
        let mut reader2 = ControlReader::with_max_line_len(&mut inner, 64);
        assert_eq!(
            reader2.read_message::<HostToPlugin>().unwrap(),
            Some(HostToPlugin::Hello(HostHelloMessage {
                min_protocol: 1,
                max_protocol: 1,
                features: vec![],
            }))
        );
        assert_eq!(reader2.read_message::<HostToPlugin>().unwrap(), None);
    }

    #[test]
    fn enforces_spec_one_mib_limit_on_reader_and_writer() {
        assert_eq!(MAX_CONTROL_LINE_LEN, 1_048_576);

        // Writer rejects a message exceeding 1 MiB without writing partial output.
        let huge_log = PluginToHost::Log(LogMessage {
            level: LogLevel::Debug,
            message: "A".repeat(MAX_CONTROL_LINE_LEN),
        });
        let mut sink = Vec::new();
        let err = write_message(&mut sink, &huge_log).unwrap_err();
        assert!(matches!(
            err,
            ControlError::LineTooLong {
                max_len: MAX_CONTROL_LINE_LEN
            }
        ));
        assert!(sink.is_empty());

        // Reader rejects a > 1 MiB line across an 8 KiB BufReader and reads the next valid line.
        let mut wire = serde_json::to_vec(&huge_log).unwrap();
        wire.push(b'\n');
        assert!(wire.len() > MAX_CONTROL_LINE_LEN);
        wire.extend_from_slice(b"{\"type\":\"stats\",\"bytesIn\":100,\"bytesOut\":200}\n");

        let mut reader = BufReader::with_capacity(8192, Cursor::new(wire));
        assert!(matches!(
            read_message::<_, PluginToHost>(&mut reader),
            Err(ControlError::LineTooLong {
                max_len: MAX_CONTROL_LINE_LEN
            })
        ));
        assert_eq!(
            read_message::<_, PluginToHost>(&mut reader).unwrap(),
            Some(PluginToHost::Stats(StatsMessage {
                bytes_in: 100,
                bytes_out: 200,
            }))
        );
        assert_eq!(read_message::<_, PluginToHost>(&mut reader).unwrap(), None);
    }

    #[test]
    fn rejects_bom_non_object_json_and_invalid_utf8() {
        let mut bom = Cursor::new("\u{FEFF}{\"type\":\"stop\"}\n".as_bytes());
        assert!(matches!(
            read_message::<_, HostToPlugin>(&mut bom),
            Err(ControlError::Utf8Bom)
        ));

        let mut arr = Cursor::new(&b"[1, 2, 3]\n"[..]);
        assert!(matches!(
            read_message::<_, serde_json::Value>(&mut arr),
            Err(ControlError::NonObjectJson)
        ));

        let mut bad_utf8 = Cursor::new(&b"{\"type\":\"\xFF\"}\n"[..]);
        assert!(matches!(
            read_message::<_, HostToPlugin>(&mut bad_utf8),
            Err(ControlError::InvalidUtf8(_))
        ));
    }

    #[cfg(feature = "tokio")]
    #[test]
    fn async_reader_writer_round_trip_and_overlong_recovery() {
        let rt = tokio::runtime::Builder::new_current_thread()
            .build()
            .unwrap();

        rt.block_on(async {
            // Whole duplex ends (not split halves): dropping the writer's end must
            // deliver EOF to the reader.
            let (client_wr, server_rd) = tokio::io::duplex(64);

            let writer_task = async move {
                let mut writer = AsyncControlWriter::with_max_line_len(client_wr, 512);
                // First message fits writer's 512-byte limit, but exceeds reader's 40-byte limit.
                writer
                    .write_message(&PluginToHost::Log(LogMessage {
                        level: LogLevel::Info,
                        message: "overlong-for-small-reader".to_string(),
                    }))
                    .await
                    .unwrap();
                // Second message fits reader's 40-byte limit (`{"type":"stats","bytesIn":1,"bytesOut":2}\n` = 42 bytes -> use `Stop` = 16 bytes).
                writer.write_message(&HostToPlugin::Stop).await.unwrap();
            };

            let reader_task = async move {
                let buf_rd = tokio::io::BufReader::with_capacity(13, server_rd);
                let mut reader = AsyncControlReader::with_max_line_len(buf_rd, 32);

                let first = reader.read_message::<PluginToHost>().await;
                assert!(matches!(
                    first,
                    Err(ControlError::LineTooLong { max_len: 32 })
                ));

                let second = reader.read_message::<HostToPlugin>().await.unwrap();
                assert_eq!(second, Some(HostToPlugin::Stop));

                let eof = reader.read_message::<HostToPlugin>().await.unwrap();
                assert_eq!(eof, None);
            };

            let ((), ()) = tokio::join!(writer_task, reader_task);
        });
    }
}
