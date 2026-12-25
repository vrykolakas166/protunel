//! The pipe's stream format: a little-endian u16 length, then one IP packet.

pub const MIN_PACKET: usize = 20;

pub fn push(out: &mut Vec<u8>, packet: &[u8]) {
    out.extend_from_slice(&(packet.len() as u16).to_le_bytes());
    out.extend_from_slice(packet);
}

/// Hands every complete packet in `buf` to `each` and returns the bytes used.
pub fn drain(buf: &[u8], max: usize, mut each: impl FnMut(&[u8])) -> Result<usize, String> {
    let mut pos = 0;
    while let Some(head) = buf.get(pos..pos + 2) {
        let len = u16::from_le_bytes([head[0], head[1]]) as usize;
        if !(MIN_PACKET..=max).contains(&len) {
            return Err(format!("bad packet length {len}"));
        }
        let Some(packet) = buf.get(pos + 2..pos + 2 + len) else { break };
        each(packet);
        pos += 2 + len;
    }
    Ok(pos)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn packets_survive_any_split() {
        let packets: Vec<Vec<u8>> = [20usize, 1500, 21, 700].iter().map(|n| vec![*n as u8; *n]).collect();
        let mut stream = Vec::new();
        packets.iter().for_each(|p| push(&mut stream, p));
        for cut in 0..=stream.len() {
            let mut got = Vec::new();
            let mut held = stream[..cut].to_vec();
            let used = drain(&held, 1500, |p| got.push(p.to_vec())).unwrap();
            held.drain(..used);
            held.extend_from_slice(&stream[cut..]);
            assert_eq!(drain(&held, 1500, |p| got.push(p.to_vec())).unwrap(), held.len());
            assert_eq!(got, packets, "cut at {cut}");
        }
    }

    #[test]
    fn bad_lengths_are_refused() {
        for len in [0u16, 19, 1501, u16::MAX] {
            assert!(drain(&len.to_le_bytes(), 1500, |_| ()).is_err(), "{len}");
        }
    }
}
