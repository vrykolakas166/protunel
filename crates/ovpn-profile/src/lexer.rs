use crate::error::ParseError;

#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) enum Item {
    Directive {
        line: usize,
        name: String,
        args: Vec<String>,
    },
    InlineBlock {
        start_line: usize,
        tag: String,
        content: String,
    },
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum TagLine<'a> {
    Open(&'a str),
    Close(&'a str),
}

pub(crate) fn strip_bom_and_split_lines(text: &str) -> impl Iterator<Item = &str> {
    let text = text.strip_prefix('\u{FEFF}').unwrap_or(text);
    text.split('\n').map(|line| line.strip_suffix('\r').unwrap_or(line))
}

pub(crate) fn parse_tag_line(trimmed: &str) -> Option<TagLine<'_>> {
    let inner = trimmed.strip_prefix('<')?.strip_suffix('>')?;
    if let Some(tag) = inner.strip_prefix('/') {
        if is_valid_tag_name(tag) {
            return Some(TagLine::Close(tag));
        }
    } else if is_valid_tag_name(inner) {
        return Some(TagLine::Open(inner));
    }
    None
}

fn is_valid_tag_name(s: &str) -> bool {
    !s.is_empty()
        && s.bytes()
            .all(|b| b.is_ascii_alphanumeric() || b == b'-' || b == b'_')
}

pub(crate) fn lex(text: &str) -> Result<Vec<Item>, ParseError> {
    let mut items = Vec::new();
    let mut active_block: Option<(String, usize, Vec<&str>)> = None;

    for (idx, line) in strip_bom_and_split_lines(text).enumerate() {
        let line_no = idx + 1;
        let trimmed = line.trim();

        if let Some((ref open_tag, start_line, ref mut body)) = active_block {
            if let Some(TagLine::Close(close_tag)) = parse_tag_line(trimmed) {
                if close_tag == open_tag {
                    let content = body.join("\n");
                    let tag = open_tag.clone();
                    active_block = None;
                    items.push(Item::InlineBlock {
                        start_line,
                        tag,
                        content,
                    });
                    continue;
                }
            }
            body.push(line);
            continue;
        }

        if trimmed.is_empty() || trimmed.starts_with('#') || trimmed.starts_with(';') {
            continue;
        }

        if let Some(tag_line) = parse_tag_line(trimmed) {
            match tag_line {
                TagLine::Open(tag) => {
                    active_block = Some((tag.to_string(), line_no, Vec::new()));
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

        let tokens = tokenize_line(line, line_no)?;
        if tokens.is_empty() {
            continue;
        }

        let mut iter = tokens.into_iter();
        let (first, was_quoted) = iter.next().expect("checked non-empty");
        let name = if !was_quoted {
            match first.strip_prefix("--") {
                Some("") => return Err(ParseError::EmptyDirective { line: line_no }),
                Some(stripped) => stripped.to_string(),
                None => first,
            }
        } else {
            first
        };

        if name.is_empty() {
            return Err(ParseError::EmptyDirective { line: line_no });
        }

        let args = iter.map(|(tok, _)| tok).collect();
        items.push(Item::Directive {
            line: line_no,
            name,
            args,
        });
    }

    if let Some((tag, start_line, _)) = active_block {
        return Err(ParseError::UnclosedInlineBlock { tag, start_line });
    }

    Ok(items)
}

fn tokenize_line(line: &str, line_no: usize) -> Result<Vec<(String, bool)>, ParseError> {
    let mut tokens = Vec::new();
    let mut chars = line.chars().peekable();

    while let Some(&ch) = chars.peek() {
        if ch.is_ascii_whitespace() {
            chars.next();
            continue;
        }
        if ch == '#' || ch == ';' {
            break;
        }

        let mut current = String::new();
        let mut any_quoted = false;

        while let Some(&c) = chars.peek() {
            if c.is_ascii_whitespace() || c == '#' || c == ';' {
                break;
            }
            match c {
                '"' => {
                    any_quoted = true;
                    chars.next();
                    let mut closed = false;
                    while let Some(qc) = chars.next() {
                        if qc == '\\' {
                            match chars.next() {
                                Some(escaped) => current.push(escaped),
                                None => {
                                    return Err(ParseError::UnterminatedQuote { line: line_no });
                                }
                            }
                        } else if qc == '"' {
                            closed = true;
                            break;
                        } else {
                            current.push(qc);
                        }
                    }
                    if !closed {
                        return Err(ParseError::UnterminatedQuote { line: line_no });
                    }
                }
                '\'' => {
                    any_quoted = true;
                    chars.next();
                    let mut closed = false;
                    for qc in chars.by_ref() {
                        if qc == '\'' {
                            closed = true;
                            break;
                        }
                        current.push(qc);
                    }
                    if !closed {
                        return Err(ParseError::UnterminatedQuote { line: line_no });
                    }
                }
                '\\' => {
                    chars.next();
                    match chars.next() {
                        Some(escaped) => current.push(escaped),
                        None => return Err(ParseError::TrailingBackslash { line: line_no }),
                    }
                }
                other => {
                    chars.next();
                    current.push(other);
                }
            }
        }

        tokens.push((current, any_quoted));
    }

    Ok(tokens)
}
