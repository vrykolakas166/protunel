use std::collections::BTreeMap;

use crate::error::ParseError;
use crate::lexer::{parse_tag_line, strip_bom_and_split_lines, TagLine};

/// Inline block names that hold secret material and are removed by [`split_secrets`].
pub const SECRET_INLINE_BLOCKS: &[&str] = &[
    "key",
    "tls-auth",
    "tls-crypt",
    "tls-crypt-v2",
    "pkcs12",
    "secret",
    "auth-user-pass",
    "http-proxy-user",
];

/// Returns `true` if `tag` is one of the secret inline block names.
pub fn is_secret_block(tag: &str) -> bool {
    SECRET_INLINE_BLOCKS.contains(&tag)
}

/// Remove every secret inline block from `text` and return `(public_profile, secrets)`.
///
/// Public inline blocks such as `<ca>` and `<cert>` remain in `public_profile`.
/// Secret blocks (`key`, `tls-auth`, `tls-crypt`, `tls-crypt-v2`, `pkcs12`, `secret`,
/// `auth-user-pass`, `http-proxy-user`) are moved into the returned `BTreeMap`.
pub fn split_secrets(text: &str) -> Result<(String, BTreeMap<String, String>), ParseError> {
    let mut public_lines: Vec<&str> = Vec::new();
    let mut secrets: BTreeMap<String, String> = BTreeMap::new();
    let mut active_block: Option<(String, usize, bool, Vec<&str>)> = None;

    for (idx, line) in strip_bom_and_split_lines(text).enumerate() {
        let line_no = idx + 1;
        let trimmed = line.trim();

        if let Some((ref open_tag, _start_line, is_secret, ref mut body)) = active_block {
            if let Some(TagLine::Close(close_tag)) = parse_tag_line(trimmed) {
                if close_tag == open_tag {
                    let tag = open_tag.clone();
                    if is_secret {
                        secrets.insert(tag, body.join("\n"));
                    } else {
                        public_lines.push(line);
                    }
                    active_block = None;
                    continue;
                }
            }
            if is_secret {
                body.push(line);
            } else {
                public_lines.push(line);
            }
            continue;
        }

        if let Some(tag_line) = parse_tag_line(trimmed) {
            match tag_line {
                TagLine::Open(tag) => {
                    let secret = is_secret_block(tag);
                    if !secret {
                        public_lines.push(line);
                    }
                    active_block = Some((tag.to_string(), line_no, secret, Vec::new()));
                    continue;
                }
                TagLine::Close(tag) => {
                    return Err(ParseError::UnexpectedClosingTag {
                        tag: tag.to_string(),
                        line: line_no,
                    });
                }
            }
        }

        public_lines.push(line);
    }

    if let Some((tag, start_line, _, _)) = active_block {
        return Err(ParseError::UnclosedInlineBlock { tag, start_line });
    }

    let mut public_profile = public_lines.join("\n");
    if !public_profile.is_empty() && !public_profile.ends_with('\n') {
        public_profile.push('\n');
    }

    Ok((public_profile, secrets))
}

/// Re-attach `secrets` as inline `<tag>...</tag>` blocks onto `public_profile`.
pub fn join_secrets(public_profile: &str, secrets: &BTreeMap<String, String>) -> String {
    let mut out = String::from(public_profile);
    if !out.is_empty() && !out.ends_with('\n') && !secrets.is_empty() {
        out.push('\n');
    }

    for (tag, content) in secrets {
        out.push('<');
        out.push_str(tag);
        out.push_str(">\n");
        if !content.is_empty() {
            out.push_str(content);
            if !content.ends_with('\n') {
                out.push('\n');
            }
        }
        out.push_str("</");
        out.push_str(tag);
        out.push_str(">\n");
    }

    out
}
