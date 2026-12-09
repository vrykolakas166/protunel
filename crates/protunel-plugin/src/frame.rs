//! Packet channel wire framing (big-endian `u16` length prefix + raw Layer-3 IP packet).
//!
//! See Section 3 of `docs/vpn-plugin-protocol.md`:
//! - Each frame is `Length: u16` (big-endian) followed by `Length` bytes of IP packet payload.
//! - Valid frame length: `1 <= Length <= effective_mtu + 64`.
//! - Before the first `network` message, `effective_mtu` defaults to `9000`.
//! - `Length == 0`, `Length > effective_mtu + 64`, or unexpected EOF mid-frame is a fatal
//!   protocol error.

use thiserror::Error;

/// Byte width of the big-endian `u16` length prefix.
pub const FRAME_HEADER_LEN: usize = 2;

/// Minimum legal tunnel Layer-3 MTU reported in a `network` message.
pub const MIN_MTU: u16 = 576;

/// Maximum legal tunnel Layer-3 MTU reported in a `network` message.
pub const MAX_MTU: u16 = 9000;

/// Default `effective_mtu` used for framing bounds before the first `network` message.
pub const DEFAULT_EFFECTIVE_MTU: u16 = MAX_MTU;

/// Extra byte allowance above `effective_mtu` permitted on the packet channel (`+ 64`).
pub const MTU_ALLOWANCE: u16 = 64;

/// Absolute maximum frame payload length (`9000 + 64 = 9064` bytes).
pub const MAX_FRAME_PAYLOAD_LEN: usize = (MAX_MTU as usize) + (MTU_ALLOWANCE as usize);

/// Threshold at which [`FrameDecoder`] compacts consumed prefix bytes in its buffer.
const COMPACT_THRESHOLD: usize = 4096;

/// Computes the maximum valid frame payload length (`effective_mtu + 64`) for `effective_mtu`.
pub const fn max_payload_len(effective_mtu: u16) -> usize {
    (effective_mtu as usize) + (MTU_ALLOWANCE as usize)
}

/// Validates that `effective_mtu` lies within the spec's `576..=9000` range.
pub const fn validate_mtu(effective_mtu: u16) -> Result<u16, FrameError> {
    if effective_mtu < MIN_MTU || effective_mtu > MAX_MTU {
        Err(FrameError::InvalidMtu { mtu: effective_mtu })
    } else {
        Ok(effective_mtu)
    }
}

/// Fatal packet-channel framing errors defined by Section 3.2 of the protocol specification.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Error)]
pub enum FrameError {
    #[error("invalid effective MTU {mtu}: expected {MIN_MTU}..={MAX_MTU}")]
    InvalidMtu { mtu: u16 },

    #[error("protocol error: zero-length packet frame")]
    EmptyFrame,

    #[error(
        "protocol error: frame length {len} exceeds maximum {max_len} (effective MTU {effective_mtu} + {MTU_ALLOWANCE})"
    )]
    OversizeFrame {
        len: usize,
        max_len: usize,
        effective_mtu: u16,
    },

    #[error("protocol error: unexpected EOF with {buffered} partial-frame bytes buffered")]
    UnexpectedEof { buffered: usize },
}

/// Encodes one raw Layer-3 IP packet into `dst` as a `u16` big-endian length prefix
/// followed by `packet`, enforcing `1 <= packet.len() <= effective_mtu + 64`.
///
/// If validation fails, `dst` is left unmodified.
pub fn encode_frame_into(
    packet: &[u8],
    effective_mtu: u16,
    dst: &mut Vec<u8>,
) -> Result<(), FrameError> {
    validate_mtu(effective_mtu)?;
    let len = packet.len();
    if len == 0 {
        return Err(FrameError::EmptyFrame);
    }
    let max_len = max_payload_len(effective_mtu);
    if len > max_len {
        return Err(FrameError::OversizeFrame {
            len,
            max_len,
            effective_mtu,
        });
    }
    let header = (len as u16).to_be_bytes();
    dst.reserve(FRAME_HEADER_LEN + len);
    dst.extend_from_slice(&header);
    dst.extend_from_slice(packet);
    Ok(())
}

/// Encodes one raw Layer-3 IP packet into a newly allocated frame buffer
/// (`2 + packet.len()` bytes), enforcing `1 <= packet.len() <= effective_mtu + 64`.
pub fn encode_frame(packet: &[u8], effective_mtu: u16) -> Result<Vec<u8>, FrameError> {
    let mut out = Vec::new();
    encode_frame_into(packet, effective_mtu, &mut out)?;
    Ok(out)
}

/// Incremental stream decoder for length-prefixed packet frames.
///
/// Accepts arbitrary byte chunks (including 1-byte partial headers and chunks spanning
/// multiple back-to-back frames) and yields whole packet payloads or a fatal [`FrameError`].
/// Once a fatal [`FrameError`] occurs, the stream alignment is considered poisoned and
/// subsequent decode attempts keep returning that error unless [`FrameDecoder::reset`] is called.
#[derive(Debug, Clone)]
pub struct FrameDecoder {
    buf: Vec<u8>,
    pos: usize,
    effective_mtu: u16,
    poisoned: Option<FrameError>,
}

impl Default for FrameDecoder {
    fn default() -> Self {
        Self::new()
    }
}

impl FrameDecoder {
    /// Creates a decoder initialized with [`DEFAULT_EFFECTIVE_MTU`] (`9000`).
    pub fn new() -> Self {
        Self {
            buf: Vec::new(),
            pos: 0,
            effective_mtu: DEFAULT_EFFECTIVE_MTU,
            poisoned: None,
        }
    }

    /// Creates a decoder initialized with an explicit `effective_mtu` (`576..=9000`).
    pub fn with_effective_mtu(effective_mtu: u16) -> Result<Self, FrameError> {
        validate_mtu(effective_mtu)?;
        Ok(Self {
            buf: Vec::new(),
            pos: 0,
            effective_mtu,
            poisoned: None,
        })
    }

    /// Returns the currently active `effective_mtu`.
    pub const fn effective_mtu(&self) -> u16 {
        self.effective_mtu
    }

    /// Updates `effective_mtu` (for example, after receiving a `network` control message).
    pub fn set_effective_mtu(&mut self, effective_mtu: u16) -> Result<(), FrameError> {
        validate_mtu(effective_mtu)?;
        self.effective_mtu = effective_mtu;
        Ok(())
    }

    /// Returns the number of unread bytes currently buffered in the decoder.
    pub fn buffered_len(&self) -> usize {
        self.buf.len() - self.pos
    }

    /// Returns `true` if there are no buffered partial-frame bytes waiting to be decoded.
    pub fn is_empty(&self) -> bool {
        self.buffered_len() == 0
    }

    /// Clears all buffered bytes and resets any poisoned protocol error state,
    /// preserving the configured `effective_mtu`.
    pub fn reset(&mut self) {
        self.buf.clear();
        self.pos = 0;
        self.poisoned = None;
    }

    /// Appends raw bytes read from the packet channel into the decoder buffer.
    pub fn push(&mut self, chunk: &[u8]) {
        if self.poisoned.is_some() || chunk.is_empty() {
            return;
        }
        if self.pos == self.buf.len() {
            self.buf.clear();
            self.pos = 0;
        } else if self.pos >= COMPACT_THRESHOLD && self.pos * 2 >= self.buf.len() {
            let remaining = self.buf.len() - self.pos;
            self.buf.copy_within(self.pos.., 0);
            self.buf.truncate(remaining);
            self.pos = 0;
        }
        self.buf.extend_from_slice(chunk);
    }

    /// Attempts to decode the next complete packet payload from buffered bytes.
    ///
    /// - Validates the 2-byte big-endian length header immediately once 2 bytes are
    ///   available (without waiting for the full payload of an oversize frame).
    /// - Returns `Ok(None)` when more bytes are needed to complete the current frame.
    /// - Returns `Ok(Some(packet))` when a full frame is available.
    /// - Returns `Err(FrameError)` on `Length == 0` or `Length > effective_mtu + 64`.
    pub fn next_frame(&mut self) -> Result<Option<Vec<u8>>, FrameError> {
        if let Some(err) = self.poisoned {
            return Err(err);
        }

        let unread = &self.buf[self.pos..];
        if unread.len() < FRAME_HEADER_LEN {
            return Ok(None);
        }

        let len = u16::from_be_bytes([unread[0], unread[1]]) as usize;
        if len == 0 {
            let err = FrameError::EmptyFrame;
            self.poisoned = Some(err);
            return Err(err);
        }

        let max_len = max_payload_len(self.effective_mtu);
        if len > max_len {
            let err = FrameError::OversizeFrame {
                len,
                max_len,
                effective_mtu: self.effective_mtu,
            };
            self.poisoned = Some(err);
            return Err(err);
        }

        let frame_total = FRAME_HEADER_LEN + len;
        if unread.len() < frame_total {
            return Ok(None);
        }

        let packet = unread[FRAME_HEADER_LEN..frame_total].to_vec();
        self.pos += frame_total;
        if self.pos == self.buf.len() {
            self.buf.clear();
            self.pos = 0;
        }
        Ok(Some(packet))
    }

    /// Convenience helper that pushes `chunk` and drains every complete packet frame
    /// currently buffered.
    pub fn decode_chunk(&mut self, chunk: &[u8]) -> Result<Vec<Vec<u8>>, FrameError> {
        self.push(chunk);
        let mut packets = Vec::new();
        while let Some(pkt) = self.next_frame()? {
            packets.push(pkt);
        }
        Ok(packets)
    }

    /// Checks clean stream termination at EOF when shutting down; returns
    /// [`FrameError::UnexpectedEof`] if partial frame bytes remain buffered.
    pub fn finish(&mut self) -> Result<(), FrameError> {
        if let Some(err) = self.poisoned {
            return Err(err);
        }
        let buffered = self.buffered_len();
        if buffered > 0 {
            let err = FrameError::UnexpectedEof { buffered };
            self.poisoned = Some(err);
            return Err(err);
        }
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn sample_ipv4_packet(payload_len: usize) -> Vec<u8> {
        let mut pkt = vec![0u8; payload_len];
        if !pkt.is_empty() {
            pkt[0] = 0x45;
        }
        for (i, b) in pkt.iter_mut().enumerate().skip(1) {
            *b = (i % 251) as u8;
        }
        pkt
    }

    #[test]
    fn round_trip_single_and_boundary_lengths() {
        let mut decoder = FrameDecoder::with_effective_mtu(1420).unwrap();

        // Minimum valid length (1 byte) and maximum valid length (effective_mtu + 64 = 1484 bytes).
        let min_pkt = vec![0x45];
        let max_pkt = sample_ipv4_packet(1420 + 64);

        let f1 = encode_frame(&min_pkt, 1420).unwrap();
        assert_eq!(f1.len(), 3);
        assert_eq!(&f1[..2], &1u16.to_be_bytes());

        let f2 = encode_frame(&max_pkt, 1420).unwrap();
        assert_eq!(f2.len(), 2 + 1484);
        assert_eq!(&f2[..2], &1484u16.to_be_bytes());

        assert_eq!(decoder.decode_chunk(&f1).unwrap(), vec![min_pkt]);
        assert_eq!(decoder.decode_chunk(&f2).unwrap(), vec![max_pkt]);
        assert!(decoder.is_empty());
        decoder.finish().unwrap();
    }

    #[test]
    fn decodes_split_byte_by_byte_and_partial_headers() {
        let packets = vec![
            sample_ipv4_packet(20),
            sample_ipv4_packet(576),
            sample_ipv4_packet(1420),
            sample_ipv4_packet(40),
        ];

        let mut wire = Vec::new();
        for pkt in &packets {
            encode_frame_into(pkt, 1500, &mut wire).unwrap();
        }

        // Feed 1 byte at a time so every 2-byte header and payload is split across chunks.
        let mut decoder = FrameDecoder::with_effective_mtu(1500).unwrap();
        let mut decoded = Vec::new();
        for &byte in &wire {
            decoder.push(&[byte]);
            while let Some(pkt) = decoder.next_frame().unwrap() {
                decoded.push(pkt);
            }
        }
        assert_eq!(decoded, packets);
        decoder.finish().unwrap();

        // Also feed irregular prime-sized chunks (7 bytes) across multiple frames.
        let mut decoder2 = FrameDecoder::with_effective_mtu(1500).unwrap();
        let mut decoded2 = Vec::new();
        for chunk in wire.chunks(7) {
            decoded2.extend(decoder2.decode_chunk(chunk).unwrap());
        }
        assert_eq!(decoded2, packets);
        decoder2.finish().unwrap();
    }

    #[test]
    fn decodes_merged_multi_frame_chunk_and_compacts_buffer() {
        let mut packets = Vec::new();
        let mut wire = Vec::new();
        for i in 0..40 {
            let pkt = sample_ipv4_packet(200 + i * 5);
            encode_frame_into(&pkt, DEFAULT_EFFECTIVE_MTU, &mut wire).unwrap();
            packets.push(pkt);
        }

        let mut decoder = FrameDecoder::new();
        // Deliver all 40 frames in one merged chunk except the final 3 bytes.
        let split_at = wire.len() - 3;
        let mut out = decoder.decode_chunk(&wire[..split_at]).unwrap();
        assert_eq!(out.len(), 39);
        assert!(!decoder.is_empty());

        // Deliver the trailing 3 bytes and verify the 40th packet completes.
        out.extend(decoder.decode_chunk(&wire[split_at..]).unwrap());
        assert_eq!(out, packets);
        assert!(decoder.is_empty());
    }

    #[test]
    fn rejects_zero_length_frame_on_encode_and_decode() {
        let mut dst = vec![0xAA];
        assert_eq!(
            encode_frame_into(&[], 1500, &mut dst),
            Err(FrameError::EmptyFrame)
        );
        // `dst` must remain unmodified on error.
        assert_eq!(dst, vec![0xAA]);

        let mut decoder = FrameDecoder::new();
        // Even with trailing valid frame bytes after `[0, 0]`, decoding fails immediately
        // and stays poisoned until reset.
        let mut bad_stream = vec![0x00, 0x00];
        encode_frame_into(&sample_ipv4_packet(20), 1500, &mut bad_stream).unwrap();

        assert_eq!(
            decoder.decode_chunk(&bad_stream),
            Err(FrameError::EmptyFrame)
        );
        assert_eq!(decoder.next_frame(), Err(FrameError::EmptyFrame));

        decoder.reset();
        assert!(decoder.is_empty());
        assert_eq!(decoder.next_frame(), Ok(None));
    }

    #[test]
    fn rejects_oversize_frame_on_encode_and_immediately_on_header() {
        // Default MTU 9000 allows up to 9064 bytes; 9065 is a protocol error.
        let max_default = sample_ipv4_packet(MAX_FRAME_PAYLOAD_LEN);
        assert!(encode_frame(&max_default, DEFAULT_EFFECTIVE_MTU).is_ok());

        let too_big_default = sample_ipv4_packet(MAX_FRAME_PAYLOAD_LEN + 1);
        assert_eq!(
            encode_frame(&too_big_default, DEFAULT_EFFECTIVE_MTU),
            Err(FrameError::OversizeFrame {
                len: 9065,
                max_len: 9064,
                effective_mtu: 9000,
            })
        );

        // Configured MTU 1420 allows up to 1484 bytes; 1485 must fail as soon as the 2-byte
        // header arrives, before any payload bytes are received.
        let mut decoder = FrameDecoder::with_effective_mtu(1420).unwrap();
        let oversize_header = 1485u16.to_be_bytes();
        assert_eq!(
            decoder.decode_chunk(&oversize_header),
            Err(FrameError::OversizeFrame {
                len: 1485,
                max_len: 1484,
                effective_mtu: 1420,
            })
        );
    }

    #[test]
    fn validates_mtu_bounds_and_unexpected_eof() {
        assert_eq!(
            FrameDecoder::with_effective_mtu(575).unwrap_err(),
            FrameError::InvalidMtu { mtu: 575 }
        );
        assert_eq!(
            FrameDecoder::with_effective_mtu(9001).unwrap_err(),
            FrameError::InvalidMtu { mtu: 9001 }
        );

        let mut decoder = FrameDecoder::new();
        decoder.push(&[0x00]); // 1-byte truncated header
        assert_eq!(decoder.next_frame(), Ok(None));
        assert_eq!(
            decoder.finish(),
            Err(FrameError::UnexpectedEof { buffered: 1 })
        );
    }
}
