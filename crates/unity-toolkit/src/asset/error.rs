//! Failure classification: what kind of failure it was, the hint a user can act on, and the
//! exit code the process leaves behind.
//!
//! A command fails with an [`anyhow::Error`]; this module classifies it once, in one place, so
//! `--json` (one object on stderr, one marker on stdout) and the human form (`error: …` on
//! stderr) cannot disagree about the kind or the code.

use std::fmt;

/// What kind of failure a run produced.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Kind {
    /// The invocation itself is wrong (unknown flag value, two inputs as `-`, `--out -`).
    Usage,
    /// The input could not be read, decoded or no longer describes an object.
    Input,
    /// Writing an output failed.
    Io,
    /// A bug in the tool: a broken invariant rather than bad input.
    #[allow(dead_code)]
    Internal,
}

impl Kind {
    /// The name the error object carries.
    pub fn as_str(self) -> &'static str {
        match self {
            Kind::Usage => "usage",
            Kind::Input => "input",
            Kind::Io => "io",
            Kind::Internal => "internal",
        }
    }

    /// The process exit code for this kind.
    pub fn exit_code(self) -> i32 {
        match self {
            Kind::Usage => 2,
            Kind::Input => 3,
            Kind::Io => 4,
            Kind::Internal => 5,
        }
    }
}

/// A failure with the classification the error envelope needs.
#[derive(Debug)]
pub struct CliError {
    kind: Kind,
    message: String,
    hint: Option<String>,
}

impl CliError {
    /// A failure of `kind` with `message`.
    pub fn new(kind: Kind, message: impl Into<String>) -> CliError {
        CliError {
            kind,
            message: message.into(),
            hint: None,
        }
    }

    /// A wrong invocation.
    pub fn usage(message: impl Into<String>) -> CliError {
        CliError::new(Kind::Usage, message)
    }

    /// An input that cannot be read or decoded.
    pub fn input(message: impl Into<String>) -> CliError {
        CliError::new(Kind::Input, message)
    }

    /// A failure of our own: the program contradicted itself, the asset did not.
    pub fn internal(message: impl Into<String>) -> CliError {
        CliError::new(Kind::Internal, message)
    }

    /// A suggestion the user can act on (printed as `hint` in the JSON envelope).
    pub fn hint(mut self, hint: impl Into<String>) -> CliError {
        self.hint = Some(hint.into());
        self
    }

    /// What kind of failure this is.
    pub fn kind(&self) -> Kind {
        self.kind
    }

    /// The suggestion, when there is one.
    pub fn hint_text(&self) -> Option<&str> {
        self.hint.as_deref()
    }
}

impl fmt::Display for CliError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(&self.message)
    }
}

impl std::error::Error for CliError {}

/// The kind of `err`: an explicit [`CliError`] wins, an I/O failure is `io`, and everything
/// else comes from the input the command was asked to work on.
pub fn kind_of(err: &anyhow::Error) -> Kind {
    if let Some(e) = err.downcast_ref::<CliError>() {
        return e.kind();
    }
    if err.chain().any(|c| c.is::<std::io::Error>()) {
        return Kind::Io;
    }
    Kind::Input
}

/// The message of `err` as a person reads it (the outermost context, then its causes).
pub fn message_of(err: &anyhow::Error) -> String {
    if let Some(e) = err.downcast_ref::<CliError>() {
        return e.to_string();
    }
    format!("{err:#}")
}

/// The hint of `err`, when it (or a cause) carries one.
///
/// The nearest-sibling suggestion a field lookup already appends to its message
/// (`; nearest existing sibling: `m_Name``) also becomes the hint, so a `--json` consumer
/// gets it as a field instead of having to cut the message apart.
pub fn hint_of(err: &anyhow::Error) -> Option<String> {
    err.chain()
        .find_map(|c| c.downcast_ref::<CliError>().and_then(CliError::hint_text))
        .map(str::to_owned)
        .or_else(|| {
            let message = message_of(err);
            let (_, tail) = message.split_once("nearest existing sibling: ")?;
            Some(format!("nearest existing sibling: {}", tail.trim()))
        })
}

/// The exit code of a failed run.
pub fn exit_code(err: &anyhow::Error) -> i32 {
    kind_of(err).exit_code()
}

/// A required argument the parser could not enforce (`unity-toolkit asset yaml parse` shares the base
/// command of `unity-toolkit asset yaml`), with the usage line as the hint.
pub fn missing_arguments(usage: &str) -> anyhow::Error {
    anyhow::Error::new(CliError::usage(format!("missing arguments: {usage}")).hint(usage))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn kinds_map_onto_the_documented_codes() {
        assert_eq!(Kind::Usage.exit_code(), 2);
        assert_eq!(Kind::Input.exit_code(), 3);
        assert_eq!(Kind::Io.exit_code(), 4);
        assert_eq!(Kind::Internal.exit_code(), 5);
    }

    #[test]
    fn a_plain_error_is_an_input_error() {
        let e = anyhow::anyhow!("no field m_Nam");
        assert_eq!(kind_of(&e), Kind::Input);
        assert_eq!(exit_code(&e), 3);
    }

    #[test]
    fn an_io_cause_is_an_io_error() {
        let e = anyhow::Error::new(std::io::Error::other("broken pipe")).context("writing out");
        assert_eq!(kind_of(&e), Kind::Io);
        assert_eq!(exit_code(&e), 4);
    }

    #[test]
    fn a_cli_error_keeps_its_kind_and_hint() {
        let e = anyhow::Error::new(CliError::usage("bad flag").hint("pass --out <file>"));
        assert_eq!(kind_of(&e), Kind::Usage);
        assert_eq!(hint_of(&e).as_deref(), Some("pass --out <file>"));
    }
}
