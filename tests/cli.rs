//! Tests of the networkquality binary: arguments, exit codes and output.

use std::process::{Command, Output};

/// Where no test server listens: tests that name no server of their own use
/// it, so that no test ever reaches Apple's server or the internet.
const NOWHERE: &str = "https://127.0.0.1:1/.well-known/nq";

/// The program, with its history kept in a file of the test run.
fn program() -> Command {
    let mut cmd = Command::new(env!("CARGO_BIN_EXE_networkquality"));
    cmd.env(
        "NETWORKQUALITY_HISTORY",
        std::env::temp_dir().join(format!("networkquality-cli-{}.json", std::process::id())),
    );
    cmd
}

fn nq(args: &[&str]) -> Output {
    let own_server = args.iter().any(|a| {
        ["-C", "-S", "--config", "--server"]
            .iter()
            .any(|option| a.starts_with(option))
    });
    let mut cmd = program();
    if !own_server {
        cmd.args(["-k", "--no-history", "-C", NOWHERE]);
    }
    cmd.args(args).output().expect("the binary runs")
}

fn stdout(out: &Output) -> String {
    String::from_utf8_lossy(&out.stdout).into_owned()
}

fn stderr(out: &Output) -> String {
    String::from_utf8_lossy(&out.stderr).into_owned()
}

/// The built-in server. It runs on the returned runtime until both are dropped.
fn server() -> (tokio::runtime::Runtime, networkquality::server::Server) {
    let rt = tokio::runtime::Runtime::new().unwrap();
    let server = rt.block_on(networkquality::server::start(0, true)).unwrap();
    (rt, server)
}

#[test]
fn version_and_help() {
    let out = nq(&["--version"]);
    assert!(out.status.success());
    assert_eq!(
        stdout(&out).trim(),
        format!("networkquality {}", env!("CARGO_PKG_VERSION"))
    );
    let out = nq(&["-h"]);
    assert!(out.status.success());
    let help = stdout(&out);
    assert!(help.starts_with("Usage: networkquality"), "{help}");
    assert!(help.contains("docs/fix.md"), "{help}");
    assert!(help.lines().all(|l| l.chars().count() <= 80), "{help}");
}

#[cfg(windows)]
#[test]
fn the_windows_program_stands_alone() {
    let exe = std::fs::read(env!("CARGO_BIN_EXE_networkquality")).unwrap();
    // .cargo/config.toml links the C runtime statically; RUSTFLAGS overrides it.
    assert!(
        !exe.to_ascii_lowercase()
            .windows(b"vcruntime".len())
            .any(|w| w == b"vcruntime"),
        "networkquality.exe needs vcruntime140.dll; is RUSTFLAGS set?"
    );
    // build.rs embeds the version information, as UTF-16.
    let description: Vec<u8> = "networkquality - responsiveness and bufferbloat test"
        .encode_utf16()
        .flat_map(u16::to_le_bytes)
        .collect();
    assert!(
        exe.windows(description.len()).any(|w| w == description),
        "networkquality.exe has no version information"
    );
}

#[test]
fn usage_errors_exit_with_2() {
    let out = nq(&["--bogus"]);
    assert_eq!(out.status.code(), Some(2));
    let err = stderr(&out);
    assert!(err.starts_with("networkquality: "), "{err}");
    assert!(err.contains("networkquality -h"), "{err}");
    assert_eq!(nq(&["-d", "-u"]).status.code(), Some(2));
    assert_eq!(nq(&["-M", "abc"]).status.code(), Some(2));
    for (args, message) in [
        (&["-c", "-v", "stray.txt"][..], "Unexpected argument"),
        (&["-C", "missing-config.json"], "file not found"),
        (&["-C", "https://exa mple/nq"], "not a valid URL"),
        (&["--json="], "need a file name"),
        (&["-c="], "need a file name"),
    ] {
        let out = nq(args);
        assert_eq!(out.status.code(), Some(2), "{args:?}: {}", stderr(&out));
        assert!(stderr(&out).contains(message), "{args:?}: {}", stderr(&out));
        assert!(out.stdout.is_empty(), "{args:?}: {}", stdout(&out));
    }
}

#[test]
fn a_closed_stdout_is_not_an_error() {
    // As in `networkquality -h | head -1`: the reader is gone before the
    // program writes. It must neither panic nor abort.
    let (reader, writer) = std::io::pipe().unwrap();
    drop(reader);
    let out = program().arg("-h").stdout(writer).output().unwrap();
    assert_eq!(out.status.code(), Some(0), "{}", stderr(&out));
    assert!(out.stderr.is_empty(), "{}", stderr(&out));
}

#[cfg(unix)]
#[test]
fn ctrl_c_stops_the_test_with_130() {
    let (_rt, server) = server();
    let url = server.local_config_url();
    let child = program()
        .args(["-k", "--no-history", "-C", &url, "-M", "30", "-c"])
        .stdout(std::process::Stdio::piped())
        .stderr(std::process::Stdio::piped())
        .spawn()
        .unwrap();
    // Time to start and install the Ctrl+C handler, well before the end.
    std::thread::sleep(std::time::Duration::from_secs(3));
    let sent = Command::new("kill")
        .args(["-INT", &child.id().to_string()])
        .status()
        .unwrap();
    assert!(sent.success());
    let out = child.wait_with_output().unwrap();
    assert_eq!(out.status.code(), Some(130), "{}", stderr(&out));
    let json: serde_json::Value =
        serde_json::from_slice(&out.stdout).unwrap_or_else(|e| panic!("{e}: {}", stdout(&out)));
    assert_eq!(json["error_message"], "Interrupted.");
}

#[test]
fn unsupported_features_exit_with_1() {
    let out = nq(&["-p"]);
    assert_eq!(out.status.code(), Some(1));
    assert!(stderr(&out).contains("Private Relay"));
}

#[test]
fn full_run_prints_the_report_and_writes_json() {
    let (_rt, server) = server();
    let url = server.local_config_url();
    let json_path = std::env::temp_dir().join(format!(
        "networkquality-cli-{}-out.json",
        std::process::id()
    ));
    let json_arg = json_path.to_str().unwrap();
    let out = nq(&[
        "-k",
        "-C",
        &url,
        "-M",
        "5",
        "--no-history",
        "-v",
        "-c",
        json_arg,
    ]);
    let text = stdout(&out);
    assert!(out.status.success(), "{text}\n{}", stderr(&out));
    for needle in [
        "==== VERBOSE RESULTS ====",
        "==== SUMMARY ====",
        "Uplink capacity: ",
        "==== DIAGNOSIS ====",
        "Bufferbloat: ",
        "Data used: ",
    ] {
        assert!(text.contains(needle), "missing {needle:?} in\n{text}");
    }
    let json: serde_json::Value =
        serde_json::from_slice(&std::fs::read(&json_path).unwrap()).unwrap();
    assert!(json["dl_throughput"].as_u64().unwrap() > 0);
    assert!(json["networkquality"]["diagnosis"]["grade"].is_string());
    let _ = std::fs::remove_file(&json_path);
}

#[test]
fn a_json_file_that_cannot_be_written_stops_the_test_before_it_starts() {
    // A folder cannot be opened as a file, on Windows as on Linux.
    let folder = std::env::temp_dir();
    let out = nq(&["-c", folder.to_str().unwrap()]);
    assert_eq!(out.status.code(), Some(1));
    let err = stderr(&out);
    assert!(err.starts_with("networkquality: Cannot write "), "{err}");
    // It stopped before trying to reach the (missing) test server.
    assert!(!err.contains("Could not connect"), "{err}");
    assert!(out.stdout.is_empty(), "{}", stdout(&out));
}

/// `-c` with a named pipe, as in `mkfifo p; jq . p & networkquality -c p`.
/// The reader must get the JSON: had the file been opened and closed before
/// the test, the reader would have seen the end, and writing would wait
/// forever for another one.
#[cfg(unix)]
#[test]
fn json_goes_through_a_named_pipe() {
    use std::time::{Duration, Instant};
    let (_rt, server) = server();
    let url = server.local_config_url();
    let dir = std::env::temp_dir().join(format!("networkquality-fifo-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&dir);
    std::fs::create_dir_all(&dir).unwrap();
    let fifo = dir.join("result.json");
    let made = Command::new("mkfifo").arg(&fifo).status().unwrap();
    assert!(made.success());
    let reader = {
        let fifo = fifo.clone();
        std::thread::spawn(move || std::fs::read(fifo))
    };
    let mut child = program()
        .args(["-k", "-C", &url, "-M", "5", "--no-history", "-d", "-c"])
        .arg(&fifo)
        .stdout(std::process::Stdio::null())
        .spawn()
        .unwrap();
    let deadline = Instant::now() + Duration::from_secs(60);
    let status = loop {
        if let Some(status) = child.try_wait().unwrap() {
            break status;
        }
        if Instant::now() > deadline {
            let _ = child.kill();
            panic!("networkquality did not finish writing to the pipe");
        }
        std::thread::sleep(Duration::from_millis(100));
    };
    assert!(status.success());
    let data = reader.join().unwrap().unwrap();
    let json: serde_json::Value = serde_json::from_slice(&data)
        .unwrap_or_else(|e| panic!("{e}: {}", String::from_utf8_lossy(&data)));
    assert!(json["ul_throughput"].as_u64().unwrap() > 0);
    let _ = std::fs::remove_dir_all(&dir);
}

#[test]
fn json_on_stdout_is_only_json() {
    let (_rt, server) = server();
    let url = server.local_config_url();
    let out = nq(&["-k", "-C", &url, "-M", "5", "--no-history", "-d", "-c"]);
    assert!(out.status.success(), "{}", stderr(&out));
    let json: serde_json::Value =
        serde_json::from_slice(&out.stdout).unwrap_or_else(|e| panic!("{e}: {}", stdout(&out)));
    assert!(json["ul_throughput"].as_u64().unwrap() > 0);
    assert!(json.get("dl_throughput").is_none());
    // Apple's layout: two-space indent and " : " between key and value.
    assert!(
        stdout(&out).contains("\n  \"base_rtt\" : "),
        "{}",
        stdout(&out)
    );
}

#[test]
fn failures_with_json_carry_the_error() {
    let port = {
        let listener = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
        listener.local_addr().unwrap().port()
    };
    let url = format!("https://127.0.0.1:{port}/.well-known/nq");
    let out = nq(&["-k", "-C", &url, "-c"]);
    assert_eq!(out.status.code(), Some(1));
    let json: serde_json::Value = serde_json::from_slice(&out.stdout).unwrap();
    assert_eq!(json["error_code"], 1);
    assert!(
        json["error_message"]
            .as_str()
            .unwrap()
            .contains("Could not connect")
    );
    assert!(stderr(&out).contains("Could not connect"));
}
