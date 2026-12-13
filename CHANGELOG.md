# Changelog

All notable changes to this project are documented in this file.

The format is based on [Keep a Changelog](https://keepachangelog.com/en/1.1.0/),
and this project adheres to [Semantic Versioning](https://semver.org/spec/v2.0.0.html).

## [Unreleased]

## [0.1.0] - 2026-12-13

### Added

- `networkquality` command for Windows and Linux that measures responsiveness
  under working conditions with the IETF's draft-ietf-ippm-responsiveness-09:
  capacity, idle latency and round trips per minute (RPM) under load in each
  direction. It tests download, then upload (`-s`, the default), or both at once
  (`--parallel`).
- A diagnosis in plain words: how much latency a full line adds in each
  direction, graded from A+ to F with the bands of the Waveform bufferbloat test,
  and what that means for calls, games and web pages.
- Where the delay builds up: the router is pinged during the load, which tells a
  slow Wi-Fi or home network from a bloated modem or provider.
- Advice for the fix: Smart Queue Management speeds from the measured capacity,
  menu paths for routers it recognizes over UPnP, what to do when the provider's
  modem has no such setting, and notes on VPNs and weak Wi-Fi signals. The
  [guide](https://github.com/metinata/networkquality/blob/main/docs/fix.md)
  explains every fix, router by router, and covers Turkish providers.
- A comparison with the last result of the same kind on the same network, to
  check a fix. The network is stored only as a salted hash; `--no-history`
  turns this off.
- JSON output (`-c`), to the terminal or a file, with the diagnosis in a
  `networkquality` object; detailed results with `-v`; and options to skip a
  direction (`-d`, `-u`), limit the test time (`-M`), pick the network
  interface (`-I`) or use another test server (`-C`, `-r`, `-k`).
- A built-in test server (`-S`) that follows the draft, for tests within your own
  network.
- Upload speeds from the bytes the server has acknowledged, on Linux and Windows,
  so that data waiting in buffers on the computer is not counted. Where the
  system does not report them, a note says that the upload speed may read high,
  and what to do about the SQM speed.
- Release builds for Windows (x64 and ARM64) and Linux (x86_64 and ARM64, static
  for any distribution), tested before they are built, with checksums, build
  provenance attestations and the licenses of the code they include. Install
  scripts for both systems need no administrator rights.

[Unreleased]: https://github.com/metinata/networkquality/compare/v0.1.0...HEAD
[0.1.0]: https://github.com/metinata/networkquality/releases/tag/v0.1.0
