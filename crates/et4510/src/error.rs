//! Error type shared by the whole crate.

use std::time::Duration;

/// Every fallible operation in this crate returns this error.
#[derive(Debug, thiserror::Error)]
pub enum Error {
    #[error("I/O error: {0}")]
    Io(#[from] std::io::Error),

    #[error("serial port error: {0}")]
    Serial(#[from] serialport::Error),

    #[error("timed out after {elapsed:?} waiting for a reply to {command:?}")]
    Timeout { command: String, elapsed: Duration },

    /// The firmware does not know the command at all (`cmd err`).
    #[error("instrument does not implement {command:?} (replied {reply:?})")]
    Unsupported { command: String, reply: String },

    /// The command exists but the instrument refused to execute it (`exec err`),
    /// usually because a parameter is out of range or a query form is missing.
    #[error("instrument refused {command:?} (replied {reply:?})")]
    Execution { command: String, reply: String },

    #[error("unexpected reply to {command:?}: {reply:?}")]
    UnexpectedReply { command: String, reply: String },

    #[error("could not parse {what} from {raw:?}")]
    Parse { what: &'static str, raw: String },

    #[error("invalid argument: {0}")]
    InvalidArgument(String),

    #[error("the device link is closed")]
    Closed,

    #[error("device is busy with another operation")]
    Busy,
}

pub type Result<T> = std::result::Result<T, Error>;

impl Error {
    pub(crate) fn parse(what: &'static str, raw: impl Into<String>) -> Self {
        Error::Parse {
            what,
            raw: raw.into(),
        }
    }

    pub(crate) fn invalid(msg: impl Into<String>) -> Self {
        Error::InvalidArgument(msg.into())
    }
}
