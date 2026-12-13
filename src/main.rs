use std::fs::File;
use std::io::{self, Write};
use std::path::{Path, PathBuf};
use std::process::ExitCode;

use networkquality::cli::{self, Command, JsonTarget, TestArgs};
use networkquality::error::Error;
use networkquality::measure::{self, Options, Progress};
use networkquality::report::{self, json};
use networkquality::term::ProgressLine;
use networkquality::{advice, diag, history, server};

/// The exit code after Ctrl+C, as shells report an interrupted program.
const INTERRUPTED: u8 = 130;

fn main() -> ExitCode {
    let command = match cli::parse(std::env::args_os().skip(1)) {
        Ok(c) => c,
        Err(e) => return fail_plain(&e),
    };
    match command {
        Command::Help => print(cli::HELP).unwrap_or(ExitCode::SUCCESS),
        Command::Version => print(&format!("networkquality {}\n", env!("CARGO_PKG_VERSION")))
            .unwrap_or(ExitCode::SUCCESS),
        Command::Server { port } => serve(port),
        Command::Test(args) => test(&args),
    }
}

/// Writes to stdout. Unlike `print!`, which panics (and, in release builds,
/// aborts) when stdout is gone, it returns the exit code to end with: 0 when
/// the reader went away, as after `networkquality | head`, and 1 for other
/// errors, such as a full disk.
fn print(text: &str) -> Option<ExitCode> {
    let mut out = io::stdout().lock();
    match out.write_all(text.as_bytes()).and_then(|()| out.flush()) {
        Ok(()) => None,
        Err(e) if e.kind() == io::ErrorKind::BrokenPipe => Some(ExitCode::SUCCESS),
        Err(e) => {
            print_error(&format!("Cannot write the output: {e}"));
            Some(ExitCode::FAILURE)
        }
    }
}

/// Writes a message to stderr; if even that fails, there is no one to tell.
fn print_error(message: &str) {
    let _ = writeln!(io::stderr().lock(), "networkquality: {message}");
}

fn runtime() -> Result<tokio::runtime::Runtime, Error> {
    Ok(tokio::runtime::Builder::new_multi_thread()
        .enable_all()
        .build()?)
}

fn fail_plain(e: &Error) -> ExitCode {
    print_error(&e.to_string());
    ExitCode::from(e.exit_code())
}

/// The file named after `-c`, opened before the test: one that cannot be
/// written is better found then than after the test, which takes time and
/// data. It stays open until the JSON is written, which a named pipe needs:
/// closing it would tell its reader that nothing more is coming.
struct JsonFile {
    path: PathBuf,
    file: File,
}

impl JsonFile {
    /// Opens the file, creating it if it is missing, and keeping what it
    /// holds until the JSON replaces it.
    fn open(path: &Path) -> Result<JsonFile, String> {
        std::fs::OpenOptions::new()
            .write(true)
            .create(true)
            .truncate(false)
            .open(path)
            .map(|file| JsonFile {
                path: path.to_path_buf(),
                file,
            })
            .map_err(|e| format!("Cannot write {}: {e}", path.display()))
    }

    /// Replaces what the file holds with `doc`.
    fn write(mut self, doc: &str) -> Result<(), String> {
        let mut write = || {
            // A file is emptied first; a pipe or a device cannot be.
            if self.file.metadata()?.is_file() {
                self.file.set_len(0)?;
            }
            self.file.write_all(doc.as_bytes())?;
            self.file.flush()
        };
        write().map_err(|e| format!("Cannot write {}: {e}", self.path.display()))
    }
}

/// With -c, a failed test still produces JSON, which carries the error.
fn write_error_document(args: &TestArgs, file: Option<JsonFile>, message: &str) {
    let doc = format!("{}\n", json::to_string(&json::error_document(message)));
    match (&args.json, file) {
        (_, Some(file)) => {
            let _ = file.write(&doc);
        }
        (Some(JsonTarget::Stdout), None) => {
            let _ = print(&doc);
        }
        _ => {}
    }
}

/// Reports a failed test.
fn fail(args: &TestArgs, file: Option<JsonFile>, e: &Error) -> ExitCode {
    write_error_document(args, file, &e.to_string());
    fail_plain(e)
}

fn test(args: &TestArgs) -> ExitCode {
    let mut opts = Options::new(args.config.clone());
    opts.config_host = args.config_host.clone();
    opts.insecure = args.insecure;
    opts.interface = args.interface.clone();
    opts.mode = args.mode;
    opts.download = args.download;
    opts.upload = args.upload;
    if let Some(d) = args.max_duration {
        opts.max_duration = d;
    }
    let json_file = match &args.json {
        Some(JsonTarget::File(path)) => match JsonFile::open(path) {
            Ok(file) => Some(file),
            Err(message) => {
                print_error(&message);
                return ExitCode::FAILURE;
            }
        },
        _ => None,
    };

    let rt = match runtime() {
        Ok(rt) => rt,
        Err(e) => return fail(args, json_file, &e),
    };
    let mut progress = ProgressLine::new();
    let mut show = |p: &Progress| progress.update(p);
    let result = rt.block_on(async {
        tokio::select! {
            result = measure::run(&opts, &mut show) => Some(result),
            // Without this, Ctrl+C would leave the progress line on the
            // screen and, with -c, no JSON at all.
            Ok(()) = tokio::signal::ctrl_c() => None,
        }
    });
    progress.clear();
    // Load connections and helpers may still be winding down; do not wait.
    rt.shutdown_background();
    let m = match result {
        Some(Ok(m)) => m,
        Some(Err(e)) => return fail(args, json_file, &e),
        None => {
            write_error_document(args, json_file, "Interrupted.");
            return ExitCode::from(INTERRUPTED);
        }
    };

    let d = diag::analyze(&m);
    let a = advice::advise(&m, &d);
    let comparison = if args.history {
        history::record(&m, &d)
    } else {
        None
    };
    let history_text = comparison
        .as_ref()
        .zip(d.grade.zip(d.worst()))
        .map(|(c, (grade, worst))| c.text(grade, worst.added_ms));

    let mut human = true;
    let mut not_written = None;
    if args.json.is_some() {
        let doc = json::to_string(&json::document(&m, &d, &a, comparison.as_ref()));
        let doc = format!("{doc}\n");
        match json_file {
            Some(file) => not_written = file.write(&doc).err(),
            None => {
                if let Some(code) = print(&doc) {
                    return code;
                }
                human = false;
            }
        }
    }
    let mut printed = None;
    if human {
        // Shown even when the JSON file could not be written: the test is
        // done, and its result is worth having.
        let mut out = String::new();
        if args.verbose {
            out.push_str(&report::verbose(&m, &d));
        }
        out.push_str(&report::summary(&m));
        out.push('\n');
        out.push_str(&report::diagnosis(&m, &d, &a, history_text.as_deref()));
        printed = print(&out);
    }
    if let Some(message) = not_written {
        print_error(&message);
        return ExitCode::FAILURE;
    }
    printed.unwrap_or(ExitCode::SUCCESS)
}

fn serve(port: u16) -> ExitCode {
    let rt = match runtime() {
        Ok(rt) => rt,
        Err(e) => return fail_plain(&e),
    };
    rt.block_on(async {
        let server = match server::start(port, false).await {
            Ok(s) => s,
            Err(e) => return fail_plain(&e),
        };
        let port = server.port();
        let addrs = server::reachable_addresses();
        let example = addrs
            .first()
            .map(|ip| ip.to_string())
            .unwrap_or_else(|| "localhost".to_string());
        let mut banner = format!("networkquality test server, port {port}\n\n");
        banner.push_str("Configuration URLs:\n");
        banner.push_str(&format!("  https://localhost:{port}/.well-known/nq\n"));
        for ip in &addrs {
            banner.push_str(&format!("  https://{ip}:{port}/.well-known/nq\n"));
        }
        banner.push_str("\nTest from another device:\n");
        banner.push_str(&format!(
            "  networkquality -k -C https://{example}:{port}/.well-known/nq\n"
        ));
        banner.push_str(&format!(
            "  networkQuality -k -C https://{example}:{port}/.well-known/nq    (macOS)\n"
        ));
        banner.push_str("\nThe certificate is self-signed, so clients need -k.\n");
        banner.push_str("Press Ctrl+C to stop.\n");
        // The banner only informs: the server keeps running without it.
        let _ = print(&banner);
        std::future::pending::<ExitCode>().await
    })
}
