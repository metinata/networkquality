//! Command-line arguments. The flags follow Apple's networkQuality(8), so
//! commands people already know keep working.

use std::ffi::OsString;
use std::path::PathBuf;
use std::time::Duration;

use lexopt::prelude::*;

use crate::config::{ConfigSource, DEFAULT_CONFIG_URL};
use crate::error::{Error, Result};
use crate::measure::Mode;

#[derive(Debug, PartialEq)]
pub enum Command {
    Test(Box<TestArgs>),
    Server { port: u16 },
    Help,
    Version,
}

#[derive(Debug, Clone, PartialEq)]
pub enum JsonTarget {
    Stdout,
    File(PathBuf),
}

#[derive(Debug, PartialEq)]
pub struct TestArgs {
    pub config: ConfigSource,
    pub config_host: Option<String>,
    pub insecure: bool,
    pub interface: Option<String>,
    pub mode: Mode,
    pub download: bool,
    pub upload: bool,
    pub max_duration: Option<Duration>,
    pub json: Option<JsonTarget>,
    pub verbose: bool,
    pub history: bool,
}

pub const HELP: &str = "\
Usage: networkquality [options]

Measures how responsive your internet connection stays when it is busy,
finds where the delay builds up, and explains how to fix it.

Test options:
  -s                Test download, then upload (the default)
      --parallel    Test both at the same time
  -d                Skip the download test
  -u                Skip the upload test
  -M <seconds>      Maximum test time (default: 40)
  -I <interface>    Use this network interface, such as \"Wi-Fi\" or eth0
  -C <url|file>     Use another test server's configuration
  -r <host>         Connect to this host or IP for the configuration
  -k                Do not verify the server's certificate

Output options:
  -c [file]         Print the results as JSON, or write them to a file
  -v                Show detailed results
      --no-history  Do not keep this result to compare with the next run

Other:
  -S <port>         Run a test server on this port (clients need -k)
  -h, --help        Show this help
  -V, --version     Show the version

The default test server is Apple's (mensura.cdn-apple.com). A test moves a
lot of data: up to 500 MB on a 100 Mbit/s line (1 GB with --parallel) and
more on faster lines; a smaller -M moves less.

How to read and fix the results:
  https://github.com/metinata/networkquality/blob/main/docs/fix.md
";

fn usage(e: lexopt::Error) -> Error {
    Error::Usage(e.to_string())
}

fn text(value: OsString, what: &str) -> Result<String> {
    value
        .into_string()
        .map_err(|v| Error::Usage(format!("The {what} {v:?} is not valid text.")))
}

/// Where `-c` sends the JSON. As in Apple's tool, `-c` itself takes no value,
/// so `-cv` is `-c -v`. A file comes as `--json=FILE`, `-c=FILE`, or as the
/// argument right after a `-c` that ends its argument (`-c FILE`, `-vc FILE`),
/// unless that argument starts with `-`.
fn json_target(parser: &mut lexopt::Parser, attached: Option<OsString>) -> Result<JsonTarget> {
    if attached.as_ref().is_some_and(|file| file.is_empty()) {
        return Err(Error::Usage(
            "-c= and --json= need a file name after the =, as in --json=result.json. \
             To print the JSON instead, use -c alone."
                .into(),
        ));
    }
    let next = || {
        parser.try_raw_args()?.next_if(|arg| {
            let arg = arg.as_encoded_bytes();
            !arg.is_empty() && !arg.starts_with(b"-")
        })
    };
    Ok(match attached.or_else(next) {
        Some(file) => JsonTarget::File(file.into()),
        None => JsonTarget::Stdout,
    })
}

/// `-c=FILE` becomes `--json=FILE`: lexopt would read `-c=FILE` like `-cFILE`,
/// which is a cluster of flags here.
fn rewrite_json_file(arg: OsString) -> OsString {
    match arg.to_str().and_then(|a| a.strip_prefix("-c=")) {
        Some(file) => format!("--json={file}").into(),
        None => arg,
    }
}

pub fn parse(args: impl IntoIterator<Item = OsString>) -> Result<Command> {
    let mut parser = lexopt::Parser::from_args(args.into_iter().map(rewrite_json_file));
    let mut config: Option<String> = None;
    let mut config_host = None;
    let mut insecure = false;
    let mut interface = None;
    let mut parallel = false;
    let mut download = true;
    let mut upload = true;
    let mut max_duration = None;
    let mut json: Option<JsonTarget> = None;
    let mut verbose = false;
    let mut history = true;
    let mut server = None;

    while let Some(arg) = parser.next().map_err(usage)? {
        match arg {
            Short('h') | Long("help") => return Ok(Command::Help),
            Short('V') | Long("version") => return Ok(Command::Version),
            Short('C') | Long("config") => {
                config = Some(text(parser.value().map_err(usage)?, "configuration")?);
            }
            Short('r') => config_host = Some(text(parser.value().map_err(usage)?, "host")?),
            Short('k') | Long("insecure") => insecure = true,
            Short('I') | Long("interface") => {
                interface = Some(text(parser.value().map_err(usage)?, "interface")?);
            }
            Short('s') | Long("sequential") => parallel = false,
            Long("parallel") => parallel = true,
            Short('d') => download = false,
            Short('u') => upload = false,
            Short('M') => {
                let secs: u64 = parser.value().map_err(usage)?.parse().map_err(usage)?;
                if !(5..=3600).contains(&secs) {
                    return Err(Error::Usage(
                        "-M takes a time between 5 and 3600 seconds.".into(),
                    ));
                }
                max_duration = Some(Duration::from_secs(secs));
            }
            Short('c') => json = Some(json_target(&mut parser, None)?),
            Long("json") => {
                let attached = parser.optional_value();
                json = Some(json_target(&mut parser, attached)?);
            }
            Short('v') | Long("verbose") => verbose = true,
            Long("no-history") => history = false,
            Short('S') | Long("server") => {
                let port: u16 = parser.value().map_err(usage)?.parse().map_err(usage)?;
                server = Some(port);
            }
            // Apple's values that this tool cannot do are unsupported features
            // (exit 1, like -p and -b); any other value is a mistake (exit 2).
            Short('f') => {
                let value = text(parser.value().map_err(usage)?, "protocol selection")?;
                for option in value.split(',') {
                    match option.trim() {
                        "h2" => {}
                        "h1" | "h3" => {
                            return Err(Error::Unsupported(format!(
                                "-f {option}: networkquality tests over HTTP/2 only."
                            )));
                        }
                        "L4S" | "noL4S" => {
                            return Err(Error::Unsupported(format!(
                                "-f {option}: choosing L4S is not supported yet."
                            )));
                        }
                        other => {
                            return Err(Error::Usage(format!(
                                "-f: unknown protocol selection {other:?}."
                            )));
                        }
                    }
                }
            }
            Short('p') => {
                return Err(Error::Unsupported(
                    "-p: iCloud Private Relay is available only on Apple devices.".into(),
                ));
            }
            Short('b') | Short('B') => {
                return Err(Error::Unsupported(
                    "-b and -B: Bonjour servers are not supported. Use -C with the \
                     server's configuration URL."
                        .into(),
                ));
            }
            Value(v) => {
                return Err(Error::Usage(format!(
                    "Unexpected argument {:?}.",
                    v.to_string_lossy()
                )));
            }
            other => return Err(usage(other.unexpected())),
        }
    }

    if let Some(port) = server {
        return Ok(Command::Server { port });
    }
    if !download && !upload {
        return Err(Error::Usage(
            "Nothing to test: -d skips the download and -u the upload.".into(),
        ));
    }
    if parallel && !(download && upload) {
        return Err(Error::Usage(
            "--parallel needs both directions, so it cannot be used with -d or -u.".into(),
        ));
    }
    let config = ConfigSource::parse(config.as_deref().unwrap_or(DEFAULT_CONFIG_URL))?;
    Ok(Command::Test(Box::new(TestArgs {
        config,
        config_host,
        insecure,
        interface,
        mode: if parallel {
            Mode::Parallel
        } else {
            Mode::Sequential
        },
        download,
        upload,
        max_duration,
        json,
        verbose,
        history,
    })))
}

#[cfg(test)]
mod tests {
    use super::*;

    fn run(args: &[&str]) -> Result<Command> {
        parse(args.iter().map(OsString::from))
    }

    fn test_args(args: &[&str]) -> TestArgs {
        match run(args).unwrap() {
            Command::Test(t) => *t,
            other => panic!("expected a test, got {other:?}"),
        }
    }

    #[test]
    fn defaults() {
        let t = test_args(&[]);
        assert_eq!(t.mode, Mode::Sequential);
        assert!(t.download && t.upload && t.history);
        assert!(t.json.is_none());
        assert_eq!(t.config, ConfigSource::parse(DEFAULT_CONFIG_URL).unwrap());
    }

    #[test]
    fn apple_flags() {
        let t = test_args(&[
            "-v",
            "-k",
            "-M",
            "30",
            "-I",
            "Wi-Fi",
            "-C",
            "https://example.com/nq",
            "-r",
            "1.2.3.4",
        ]);
        assert!(t.verbose && t.insecure);
        assert_eq!(t.max_duration, Some(Duration::from_secs(30)));
        assert_eq!(t.interface.as_deref(), Some("Wi-Fi"));
        assert_eq!(t.config_host.as_deref(), Some("1.2.3.4"));
        assert_eq!(
            t.config,
            ConfigSource::parse("https://example.com/nq").unwrap()
        );
        // Combined short flags, as with getopt.
        let t = test_args(&["-sv"]);
        assert!(t.verbose);
        assert_eq!(test_args(&["-f", "h2"]).mode, Mode::Sequential);
    }

    #[test]
    fn json_goes_to_stdout_or_a_file() {
        let file = |name: &str| Some(JsonTarget::File(name.into()));
        assert_eq!(test_args(&["-c"]).json, Some(JsonTarget::Stdout));
        assert_eq!(test_args(&["-c", "out.json"]).json, file("out.json"));
        assert_eq!(test_args(&["-c=out.json", "-v"]).json, file("out.json"));
        assert_eq!(test_args(&["--json=r.json", "-v"]).json, file("r.json"));
        assert_eq!(test_args(&["--json", "r.json"]).json, file("r.json"));
        assert_eq!(test_args(&["-vc", "out.json"]).json, file("out.json"));
        let t = test_args(&["-c", "-v"]);
        assert_eq!((t.json, t.verbose), (Some(JsonTarget::Stdout), true));
        // An `=` with nothing after it names no file.
        for args in [&["-c="][..], &["--json="], &["--json=", "out.json"]] {
            assert!(matches!(run(args), Err(Error::Usage(_))), "{args:?}");
        }
    }

    #[test]
    fn c_takes_no_value_in_a_cluster_as_on_macos() {
        // `networkQuality -cs` and `-cv` are `-c -s` and `-c -v`.
        for args in [&["-cv"][..], &["-vc"], &["-cvs"]] {
            let t = test_args(args);
            assert_eq!(
                (t.json, t.verbose),
                (Some(JsonTarget::Stdout), true),
                "{args:?}"
            );
        }
        // -s after --parallel turns it off again, so this shows -s was read.
        let t = test_args(&["--parallel", "-cs"]);
        assert_eq!(t.json, Some(JsonTarget::Stdout));
        assert_eq!(t.mode, Mode::Sequential);
        // A file name glued to -c is not a file: -cout.json has -o in it.
        assert!(matches!(run(&["-cout.json"]), Err(Error::Usage(_))));
    }

    #[test]
    fn stray_arguments_are_errors() {
        // Only the argument right after -c names a file.
        for args in [
            &["-c", "-v", "stray.txt"][..],
            &["stray.txt", "-c"],
            &["-c", "out.json", "stray.txt"],
            &["-c", ""],
        ] {
            let err = run(args).unwrap_err().to_string();
            assert!(err.contains("Unexpected argument"), "{args:?}: {err}");
            // One hint, not two.
            assert_eq!(err.matches("-h").count(), 1, "{err}");
        }
    }

    #[test]
    fn directions_and_modes() {
        let t = test_args(&["-d"]);
        assert!(!t.download && t.upload);
        assert_eq!(test_args(&["--parallel"]).mode, Mode::Parallel);
        assert!(matches!(run(&["-d", "-u"]), Err(Error::Usage(_))));
        assert!(matches!(run(&["--parallel", "-u"]), Err(Error::Usage(_))));
    }

    #[test]
    fn other_commands() {
        assert_eq!(run(&["-h"]).unwrap(), Command::Help);
        assert_eq!(run(&["--version"]).unwrap(), Command::Version);
        assert_eq!(
            run(&["-S", "4043"]).unwrap(),
            Command::Server { port: 4043 }
        );
    }

    #[test]
    fn clear_errors() {
        for (args, needle) in [
            (&["-p"][..], "Private Relay"),
            (&["-b"][..], "Bonjour"),
            (&["-f", "h3"][..], "HTTP/2 only"),
            (&["-f", "L4S"][..], "L4S"),
            (&["-M", "2"][..], "between 5 and 3600"),
            (&["-M", "x"][..], "x"),
            (&["extra"][..], "Unexpected argument"),
            (&["--nope"][..], "nope"),
            (&["-C", "http://example.com/nq"][..], "https"),
            (&["-C", "https://exa mple/nq"][..], "not a valid URL"),
            (&["-C", "missing-config.json"][..], "file not found"),
        ] {
            let err = run(args).unwrap_err().to_string();
            assert!(err.contains(needle), "{args:?}: {err}");
        }
    }
}
