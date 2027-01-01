# Contributing

Thanks for your interest in networkquality! Bug reports, ideas, router
instructions, documentation fixes and pull requests are all welcome.

## Issues

- Search the [existing issues](https://github.com/metinata/networkquality/issues)
  first; someone may have reported the same thing.
- For bugs, use the bug report form. The output of `networkquality --version`,
  your operating system, how you connect, and the output of the same command
  with `-v` make a bug much easier to fix. The README's Privacy section lists
  what the output contains, so you can remove what you prefer to keep private.
- Advice that did not work, or did not fit your router or provider, is a bug
  too: say what you changed and what the next test showed.
- Security vulnerabilities should be reported privately as described in
  [SECURITY.md](SECURITY.md), not in public issues.

## Development setup

You need:

- [Rust](https://rustup.rs) 1.88 or newer
- A C compiler, for the *ring* cryptography library: on Windows, Visual Studio
  or Build Tools with the "Desktop development with C++" workload; on Linux,
  your distribution's build tools (`build-essential` on Debian and Ubuntu)

Then:

```sh
git clone https://github.com/metinata/networkquality
cd networkquality
cargo build
```

A test against the default servers moves hundreds of megabytes. While you work,
use the built-in test server instead:

```sh
cargo run -- -S 4043                                          # in one terminal
cargo run -- -k -C https://127.0.0.1:4043/.well-known/nq -v   # in another
```

Over loopback the speeds are meaningless and the router checks are skipped. For
realistic numbers, run the server on another computer on your network, or use
the bufferbloat scenarios below.

## Checks

Run these before you open a pull request:

```sh
cargo fmt --all
cargo clippy --all-targets -- -D warnings
cargo test
```

CI runs the same checks on Windows, Linux and macOS, runs the bufferbloat
scenarios, checks the shell scripts and the third-party licenses, and checks
the minimum supported Rust version (1.88).

On Windows, `.cargo/config.toml` links the C runtime statically, so that
`networkquality.exe` runs without the Visual C++ Redistributable. A `RUSTFLAGS`
environment variable replaces that setting, and a test then fails; unset it to
build.

### About the tests

- **Unit tests** live next to the code. The report's text is checked with
  [insta](https://insta.rs) snapshots: when you change it, `cargo test` fails
  and saves the new text, and `cargo insta review` (from `cargo install
  cargo-insta`) shows the difference and accepts it.
- **`tests/end_to_end.rs`** runs the real client against the built-in server
  over loopback. Some tests send the upload through a slow uplink with a queue,
  built into the test, and check the speed and the grade. They run one at a
  time and take a few seconds each.
- **`tests/cli.rs`** runs the `networkquality` program itself.

No test uses Apple's servers.

### Bufferbloat scenarios

On Linux, `testing/netem/run.sh` builds a small network out of network
namespaces (client, router, provider and server), with real queues, and checks
that networkquality grades the delay and finds where it builds up:

```sh
cargo build --release
sudo bash testing/netem/run.sh target/release/networkquality
```

It needs root, `ip`, `tc`, `python3`, `nft` or `iptables`, and the kernel
modules `sch_htb`, `sch_netem` and `sch_fq_codel`. Each scenario takes about
half a minute:

| Scenario | Queue | Expected |
|---|---|---|
| `upstream-bloat` | Large buffers in the modem and at the provider | D or F, upstream |
| `upstream-sqm` | The same line with `fq_codel`, as SQM sets up | A+, A or B |
| `local-bloat` | Large buffers in the home network, as with slow Wi-Fi | D or F, local |
| `ping-limit` | As `upstream-bloat`, with a router that answers five pings a second | D or F, upstream |

Each also checks that the measured speeds match the line. To run some of them,
name them after the program. WSL 2 works too.

### Comparing with Apple's tool

The *Compare with Apple* workflow runs networkquality and Apple's
`networkQuality` one after the other on a macOS runner, against Apple's
servers. It starts only by hand, from the Actions tab, so that Apple's servers
see a test only when someone needs it.

## Guidelines

- **Plain words.** People read the diagnosis to fix their connection, not to
  learn networking. Advice says what to change, where to find it and how to
  check that it worked. New advice also goes in [docs/fix.md](docs/fix.md).
- **Follow the method.** Measurements follow the IETF's
  draft-ietf-ippm-responsiveness-09. Describe any change, and the reason for
  it, in [docs/method.md](docs/method.md).
- **Be gentle with the servers.** The default servers are Apple's. Do not raise
  the probe rate or the load, and use the built-in server while you work.
- **Keep it private.** There is no telemetry. Results and history must not hold
  more than the README's Privacy section lists. Tests and documentation use
  made-up data, such as AS64500 "EXAMPLE-NET", never real results.
- **Explain `unsafe`.** Every `unsafe` block needs a `// SAFETY:` comment that
  says why it is sound. Clippy enforces this.
- **Test changes.** Unit tests live next to the code; tests of the whole
  program go in `tests/`.
- **Record user-facing changes** in `CHANGELOG.md` under `[Unreleased]`.

Commit messages should start with a short summary in the imperative mood, for
example "Find the router on networks with two gateways", with details in the
body when the reason is not obvious.

## Releasing

For maintainers:

1. Set the new version in `Cargo.toml` and run `cargo check` to update
   `Cargo.lock`.
2. In `CHANGELOG.md`, rename `[Unreleased]` to `[X.Y.Z] - YYYY-MM-DD`, add a
   fresh empty `[Unreleased]` section above it, and update the links at the
   bottom.
3. Commit as "Release vX.Y.Z", then tag and push:

   ```sh
   git tag vX.Y.Z
   git push origin main vX.Y.Z
   ```

The release workflow checks that the tag matches `Cargo.toml` and runs the
tests. It then builds static Linux programs and Windows programs for x86_64
and ARM64. All but the ARM64 Windows program, which the runner cannot run, run
a short test against their own server; the ARM64 Linux program runs under
qemu. The workflow packs them with the third-party licenses and
publishes a GitHub release. The release has checksums and provenance
attestations, the install scripts, and the changelog section as its notes. The
install scripts download from the latest release, so keep the archive names
they expect (`networkquality-<target>.zip` and `.tar.gz`) stable.

4. Once the release is published, update the winget package. This opens a pull
   request at [microsoft/winget-pkgs](https://github.com/microsoft/winget-pkgs)
   with [wingetcreate](https://github.com/microsoft/winget-create)
   (`winget install wingetcreate`), which asks you to sign in to GitHub:

   ```powershell
   $v = 'X.Y.Z'
   $base = "https://github.com/metinata/networkquality/releases/download/v$v"
   wingetcreate update metinata.networkquality --version $v --submit --urls `
     "$base/networkquality-x86_64-pc-windows-msvc.zip|x64" `
     "$base/networkquality-aarch64-pc-windows-msvc.zip|arm64"
   ```

The winget package is updated by hand on purpose: automating it would mean
storing a token that can write to the repository in its secrets.

To rehearse a release, start the Release workflow by hand on the Actions tab:
it builds and checks the archives and keeps them as workflow artifacts, but
publishes nothing.

## License

By contributing, you agree that your contributions are licensed under the
[MIT License](LICENSE).
