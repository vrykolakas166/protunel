/// One `--out-format` line ("<bytes>:<name>") as the name: rsync writes
/// unprintable bytes as "\#ooo" (octal); a name that does not decode to
/// UTF-8 is left out (that file is only copied again on a retry).
pub(super) fn rsync_name(line: &[u8]) -> Option<String> {
    let (_, name) = std::str::from_utf8(line).ok()?.split_once(':')?;
    let raw = name.as_bytes();
    let mut out = Vec::with_capacity(raw.len());
    let mut i = 0;
    while i < raw.len() {
        // Only a complete escape: "\\#" followed by anything else is literal.
        let escape = raw
            .get(i..i + 5)
            .filter(|e| e.starts_with(b"\\#") && e[2..].iter().all(|d| (b'0'..=b'7').contains(d)));
        if let Some(e) = escape {
            out.push((e[2] - b'0') * 64 + (e[3] - b'0') * 8 + (e[4] - b'0'));
            i += 5;
        } else {
            out.push(raw[i]);
            i += 1;
        }
    }
    String::from_utf8(out).ok()
}

pub(super) fn parse_progress2(line: &str) -> Option<(u64, Option<u64>)> {
    let mut fields = line.split_whitespace();
    let bytes = fields.next()?;
    let done: u64 = bytes
        .strip_suffix('B')
        .unwrap_or(bytes)
        .replace(',', "")
        .parse()
        .ok()?;
    let percent: u64 = fields.next()?.strip_suffix('%')?.parse().ok()?;
    if percent > 100 || !fields.next()?.ends_with("/s") || !fields.next()?.contains(':') {
        return None;
    }
    // Progress2 exposes a rounded percentage, so this is an estimate until EOF.
    let total = (u128::from(done) * 100)
        .checked_div(u128::from(percent))
        .map(|total| total.min(u128::from(u64::MAX)) as u64);
    Some((done, total))
}
