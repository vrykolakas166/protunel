use thiserror::Error;

/// Error returned while lexing or parsing an OpenVPN `.ovpn` profile.
#[derive(Debug, Clone, PartialEq, Eq, Error)]
pub enum ParseError {
    #[error("line {line}: unterminated quoted string")]
    UnterminatedQuote { line: usize },

    #[error("line {line}: trailing backslash at end of line")]
    TrailingBackslash { line: usize },

    #[error("line {start_line}: unclosed inline block <{tag}>")]
    UnclosedInlineBlock { tag: String, start_line: usize },

    #[error("line {line}: unexpected closing tag </{tag}>")]
    UnexpectedClosingTag { tag: String, line: usize },

    #[error("line {line}: empty directive name")]
    EmptyDirective { line: usize },

    #[error("line {line}: directive '{directive}' missing required argument: {detail}")]
    MissingArgument {
        line: usize,
        directive: String,
        detail: String,
    },

    #[error("line {line}: invalid value for '{directive}': {detail}")]
    InvalidDirectiveValue {
        line: usize,
        directive: String,
        detail: String,
    },
}
