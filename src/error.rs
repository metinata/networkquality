//! The error type, written for the person running the tool: every message
//! says what went wrong and, where possible, what to try next.

use std::fmt;
use std::io;
use std::time::Duration;

#[derive(Debug)]
pub enum Error {
    /// Wrong command line; the message is shown with a hint to use -h.
    Usage(String),
    /// The test configuration could not be loaded or is not valid.
    Config(String),
    /// The server's name could not be resolved.
    Resolve {
        host: String,
        detail: String,
    },
    /// No TCP connection could be made.
    Connect {
        target: String,
        detail: String,
    },
    /// The TLS handshake failed.
    Tls {
        host: String,
        detail: String,
    },
    /// A new connection did not get through a step in time.
    Timeout {
        target: String,
        /// What took too long: "connect" or "complete the TLS handshake".
        step: &'static str,
        limit: Duration,
    },
    /// The server does not speak HTTP/2, which the method requires.
    NoHttp2 {
        host: String,
    },
    /// The server answered with an unexpected HTTP status.
    Status {
        url: String,
        status: u16,
        retry_after: Option<String>,
    },
    /// An HTTP/2 level failure.
    Http(String),
    /// A load-generating connection failed during the test.
    LoadFailed(String),
    /// The `-I` interface does not exist or has no usable address.
    Interface(String),
    /// A requested feature is not available.
    Unsupported(String),
    /// The measurement produced no usable result.
    Measurement(String),
    Io(io::Error),
}

impl Error {
    /// Process exit code for this error: 2 for usage errors, 1 otherwise.
    pub fn exit_code(&self) -> u8 {
        match self {
            Error::Usage(_) => 2,
            _ => 1,
        }
    }

    /// A new connection or its TLS handshake took too long. During a test this
    /// means a congested or dropped link, not a server that refuses the test.
    pub fn is_timeout(&self) -> bool {
        matches!(self, Error::Timeout { .. })
    }
}

impl fmt::Display for Error {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Error::Usage(msg) => write!(f, "{msg}\nRun 'networkquality -h' for help."),
            Error::Config(msg) => write!(f, "{msg}"),
            Error::Resolve { host, detail } => write!(
                f,
                "Could not look up {host}: {detail}\nCheck that you are connected to the internet."
            ),
            Error::Connect { target, detail } => write!(
                f,
                "Could not connect to {target}: {detail}\nCheck your connection, or whether a firewall or proxy blocks it."
            ),
            Error::Tls { host, detail } => write!(
                f,
                "The secure (TLS) connection to {host} failed: {detail}\n\
                 A company proxy or antivirus that inspects HTTPS can cause this. \
                 For a test server with a self-signed certificate, use -k."
            ),
            Error::Timeout {
                target,
                step,
                limit,
            } => write!(
                f,
                "A new connection to {target} took more than {} seconds to {step}.\n\
                 The network was probably too congested, or the connection dropped. \
                 If this happens every time, a firewall may be blocking the server.",
                limit.as_secs()
            ),
            Error::NoHttp2 { host } => write!(
                f,
                "{host} does not support HTTP/2, which the responsiveness test requires."
            ),
            Error::Status {
                url,
                status,
                retry_after,
            } => {
                if *status == 429 || *status == 503 {
                    write!(f, "The test server is busy (HTTP {status}) for {url}.")?;
                    // Retry-After holds either seconds or an HTTP date.
                    match retry_after.as_deref().map(str::trim) {
                        Some(after) if after.parse::<u64>().is_ok() => {
                            write!(f, " It asks to retry in {after} seconds.")
                        }
                        Some(after) if !after.is_empty() => {
                            write!(f, " It asks to retry after {}.", printable(after, 40))
                        }
                        _ => write!(f, " Please try again later."),
                    }
                } else if *status == 413 {
                    write!(
                        f,
                        "The test server refused the upload (HTTP 413, too large) at {url}. \
                         It does not support the responsiveness test's endless upload."
                    )
                } else {
                    write!(f, "The test server answered HTTP {status} for {url}.")
                }
            }
            Error::Http(msg) => write!(f, "HTTP/2 error: {msg}"),
            Error::LoadFailed(msg) => write!(
                f,
                "A test connection failed during the measurement: {msg}\n\
                 The connection may have dropped. Run the test again."
            ),
            Error::Interface(msg) => write!(f, "{msg}"),
            Error::Unsupported(msg) => write!(f, "{msg}"),
            Error::Measurement(msg) => write!(f, "{msg}"),
            Error::Io(e) => write!(f, "{e}"),
        }
    }
}

impl std::error::Error for Error {}

impl From<io::Error> for Error {
    fn from(e: io::Error) -> Self {
        Error::Io(e)
    }
}

impl From<hyper::Error> for Error {
    fn from(e: hyper::Error) -> Self {
        // hyper hides the h2 reason in the source chain; include it.
        let mut msg = e.to_string();
        let mut source = std::error::Error::source(&e);
        while let Some(s) = source {
            msg.push_str(": ");
            msg.push_str(&s.to_string());
            source = s.source();
        }
        Error::Http(msg)
    }
}

pub type Result<T> = std::result::Result<T, Error>;

/// Text from a server or a file, made safe to show in a message: control
/// characters (which could move the cursor or recolor the terminal) and the
/// invisible ones that reorder text become `?`, and text longer than `max`
/// characters is cut.
pub fn printable(text: &str, max: usize) -> String {
    let max = max.max(4);
    let clean = |c: char| {
        let invisible = matches!(
            c,
            '\u{200B}'..='\u{200F}' | '\u{202A}'..='\u{202E}' | '\u{2066}'..='\u{2069}' | '\u{FEFF}'
        );
        if c.is_control() || invisible { '?' } else { c }
    };
    if text.chars().count() <= max {
        return text.chars().map(clean).collect();
    }
    let mut out: String = text.chars().take(max - 3).map(clean).collect();
    out.push_str("...");
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn printable_text_has_no_control_characters_and_a_limit() {
        assert_eq!(printable("Model X", 40), "Model X");
        assert_eq!(printable("a\u{1b}[2Jb\nc\u{202E}d", 40), "a?[2Jb?c?d");
        assert_eq!(printable("0123456789", 8), "01234...");
        assert_eq!(printable("0123456789", 10), "0123456789");
        assert_eq!(printable("ünïcödé", 40), "ünïcödé");
    }

    #[test]
    fn retry_after_in_seconds_or_as_a_date() {
        let busy = |after: Option<&str>| {
            Error::Status {
                url: "https://x.test/large".into(),
                status: 429,
                retry_after: after.map(str::to_string),
            }
            .to_string()
        };
        assert!(busy(Some("120")).ends_with("It asks to retry in 120 seconds."));
        assert!(
            busy(Some("Wed, 21 Oct 2026 07:28:00 GMT"))
                .ends_with("It asks to retry after Wed, 21 Oct 2026 07:28:00 GMT.")
        );
        assert!(busy(None).ends_with("Please try again later."));
    }
}
