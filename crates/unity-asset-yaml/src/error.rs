//! Parse errors carrying a source position.

use std::fmt;

/// A syntax error with the 1-based line and column where it was detected.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct ParseError {
    /// 1-based line number in the input text.
    pub line: usize,
    /// 1-based column (in bytes) in that line.
    pub column: usize,
    /// What is wrong.
    pub message: String,
}

impl ParseError {
    /// Build an error at `line`/`column` (both 1-based).
    pub fn new(line: usize, column: usize, message: impl Into<String>) -> ParseError {
        ParseError {
            line,
            column,
            message: message.into(),
        }
    }
}

impl fmt::Display for ParseError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(
            f,
            "line {}, column {}: {}",
            self.line, self.column, self.message
        )
    }
}

impl std::error::Error for ParseError {}

/// Internal result type of the parser.
pub(crate) type Res<T> = std::result::Result<T, ParseError>;
