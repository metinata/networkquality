<p align="center">
  <img src="docs/assets/logo.svg" width="112" height="112" alt="">
</p>

<h1 align="center">networkquality</h1>

<p align="center">
  Find out why your internet lags when it is busy, and how to fix it.<br>
  Measures responsiveness under load on Windows and Linux,<br>
  then tells you where the delay builds up and what to change.
</p>

<p align="center">
  <a href="https://github.com/metinata/networkquality/actions/workflows/ci.yml"><img src="https://github.com/metinata/networkquality/actions/workflows/ci.yml/badge.svg" alt="CI"></a>
  <a href="https://github.com/metinata/networkquality/releases/latest"><img src="https://img.shields.io/github/v/release/metinata/networkquality" alt="Latest release"></a>
  <a href="https://github.com/microsoft/winget-pkgs/tree/master/manifests/m/metinata/networkquality"><img src="https://img.shields.io/winget/v/metinata.networkquality?label=winget" alt="winget"></a>
  <a href="LICENSE"><img src="https://img.shields.io/badge/license-MIT-blue" alt="License: MIT"></a>
  <img src="https://img.shields.io/badge/platform-Windows%20%7C%20Linux-0078D6" alt="Windows and Linux">
</p>

<p align="center">
  <img src="docs/assets/demo.svg" width="680" alt="networkquality in a terminal. The first run grades the connection D: +398 ms of lag while uploading and +74 ms while downloading. The delay builds up in the modem or router, not in the Wi-Fi. To fix it, turn on Smart Queue Management (SQM) on the router with upload 17.2 Mbit/s and download 80.6 Mbit/s. After turning on SQM at those speeds, the same command again: Bufferbloat A, +22 ms while uploading and +9 ms while downloading. Before: D (+398 ms). Now: A (+22 ms). Fixed!">
</p>

<details>
<summary>The same two runs as text</summary>

```
# Test the connection, and find out why it lags when it is busy.
$ networkquality
==== SUMMARY ====
Uplink capacity: 19.214 Mbps
Downlink capacity: 94.870 Mbps
Uplink Responsiveness: Low (413.793 milliseconds | 145 RPM)
Downlink Responsiveness: Medium (88.235 milliseconds | 680 RPM)
Idle Latency: 20.000 milliseconds | 3000 RPM

==== DIAGNOSIS ====
Bufferbloat: D  (+398 ms while uploading, +74 ms while downloading)

Your connection is fast, but it gets very laggy when it is busy.
While something uploads (a photo backup, a cloud sync, sending a large file),
everything else waits about 0.4 seconds longer: video calls freeze, games lag
and pages load slowly. Downloads add about 74 milliseconds.

The delay builds up in your modem or router (or at your internet provider), not
in your Wi-Fi.

How to fix it:
  1. Turn on Smart Queue Management (SQM) on your router and set the speeds
     below. It may be called SQM, Smart Queue, QoS with fq_codel or CAKE, or
     Anti-Bufferbloat.
       upload     17.2 Mbit/s   (90% of the measured 19.2)
       download   80.6 Mbit/s   (85% of the measured 94.8)
  2. If your router has no such setting (most modems from internet providers do
     not), put a router that has one between the modem and your devices.
     OpenWrt-based routers (such as GL.iNet), eero, UniFi and MikroTik have it.
  3. Until then, limit uploads where they start: cap the upload speed of
     OneDrive, Google Drive, iCloud or Dropbox, and schedule backups for the
     night.

After a change, run networkquality again to see the difference.
More help:
  https://github.com/metinata/networkquality/blob/main/docs/fix.md#sqm

ISP: EXAMPLE-NET (AS64500) | Server: Apple (Frankfurt) | Wi-Fi 5 GHz, -56 dBm
Data used: 150 MB

# After turning on SQM at those speeds, run it again.
$ networkquality
==== SUMMARY ====
Uplink capacity: 16.908 Mbps
Downlink capacity: 79.412 Mbps
Uplink Responsiveness: High (42.493 milliseconds | 1412 RPM)
Downlink Responsiveness: High (30.303 milliseconds | 1980 RPM)
Idle Latency: 20.000 milliseconds | 3000 RPM

==== DIAGNOSIS ====
Bufferbloat: A  (+22 ms while uploading, +9 ms while downloading)
Before (2026-12-11 21:04): D (+398 ms). Now: A (+22 ms). Fixed!

Your connection stays responsive when it is busy.
Even with the line full, everything else waits only about 22 milliseconds
longer. Video calls and games will not lag because of other traffic.

ISP: EXAMPLE-NET (AS64500) | Server: Apple (Frankfurt) | Wi-Fi 5 GHz, -56 dBm
Data used: 122 MB
```

</details>

<p align="center">
  <a href="#installation"><img src="docs/assets/winget.svg" width="410" alt="Install with winget: winget install networkquality"></a>
</p>

## Why

A speed test tells you how much data your line can carry. It does not tell
you what happens to everything else while the line is full.

On most home connections, a big upload or download fills a waiting line in
the modem or router. Every other packet waits behind it, so video calls freeze
and games lag while the speed test still looks great. This is called
*bufferbloat*. It is common, and it is usually fixable at home with a router
setting, for free.

`networkquality` measures it, explains the result in plain words and walks
you through the fix.

## Features

- **Grades the lag.** It measures how much latency a full line adds, and
  grades it from A+ to F with the bands of the Waveform bufferbloat test.
- **Finds where it builds up.** It pings your router during the test, so it can
  tell a slow Wi-Fi link from a bloated modem. The two need different fixes.
- **Says what to change.** It gives the exact speeds for Smart Queue
  Management. For many routers it also gives the menu path: eero, GL.iNet,
  OpenWrt, UniFi, MikroTik, pfSense, OPNsense, Firewalla, ASUS and Netgear.
  When your provider's modem has no such setting, it says what to do instead.
  The [guide](docs/fix.md) covers the rest, including Turkish providers.
- **Checks the fix.** It remembers the last result of the same kind on the
  same network and shows the change:
  `Before (2026-12-11 21:04): D (+398 ms). Now: A (+22 ms). Fixed!`
- **Follows the standard.** The method is the IETF's *Responsiveness under
  Working Conditions* (draft 09). It works with any server that follows the
  draft, and it can run one itself, to test your own network.
- **Private.** There is no account and no telemetry, and results stay on your
  computer.

## Installation

**Windows** 10 or 11, x64 or ARM64, with
[winget](https://learn.microsoft.com/windows/package-manager/winget/), the
package manager built into Windows 11 and recent versions of Windows 10:

```powershell
winget install networkquality
```

Or with the [install script](install.ps1), in PowerShell:

```powershell
irm https://github.com/metinata/networkquality/releases/latest/download/install.ps1 | iex
```

**Linux**, x86_64 or ARM64, any distribution, with the
[install script](install.sh):

```sh
curl -fsSL https://github.com/metinata/networkquality/releases/latest/download/install.sh | sh
```

The install scripts download the latest release for your machine, check its
SHA-256 checksum, and install `networkquality` for your user: on Windows in
`%LOCALAPPDATA%\Programs\networkquality`, which they add to your `PATH`, and on
Linux in `~/.local/bin` (in `/usr/local/bin` when run as root). None of these
ways needs administrator rights. To update, run `winget upgrade networkquality`,
or the install script again.

The checksum comes from the same release, so it guards against a damaged
download; for the release itself, the scripts trust GitHub. To check that a
release was built from this repository by its release workflow, verify its
attestation, as shown below.

<details>
<summary><b>Other ways to install</b></summary>

#### Download

Download the archive for your machine from the
[latest release](https://github.com/metinata/networkquality/releases/latest):
`x86_64` for most computers, `aarch64` for ARM. The Linux programs are static,
so they run on any distribution. Extract `networkquality` into a folder on your
`PATH`.

Each release comes with SHA-256 checksums and
[build provenance attestations](https://docs.github.com/actions/security-for-github-actions/using-artifact-attestations/using-artifact-attestations-to-establish-provenance-for-builds).
To check that a download was built from this repository by its release
workflow:

```sh
gh attestation verify networkquality-x86_64-unknown-linux-musl.tar.gz --repo metinata/networkquality
```

#### Build from source

With [Rust](https://rustup.rs) 1.88 or newer and a C compiler (on Windows, the
MSVC build tools):

```sh
cargo install --locked --git https://github.com/metinata/networkquality
```

On Windows, `cargo install` does not read the repository's
`.cargo/config.toml`, so the program it builds needs the Visual C++
Redistributable. To link the C runtime statically instead, set
`$env:RUSTFLAGS = '-C target-feature=+crt-static'` first.

#### Uninstall

With winget:

```powershell
winget uninstall networkquality
```

If you used an install script, delete the program:
`%LOCALAPPDATA%\Programs\networkquality` on Windows (and its entry in your
`PATH`), `~/.local/bin/networkquality` on Linux.

Either way, the before/after history stays. It is stored where the Privacy
section below says.

</details>

## Usage

```sh
networkquality              # test, then explain the result
networkquality -v           # with all the details
networkquality -c           # the results as JSON
networkquality --parallel   # download and upload at once
networkquality -I Wi-Fi     # test over one network interface
networkquality -S 4043      # run a test server for your own network
```

A test takes about half a minute. It sends data as fast as your line allows,
first down, then up: up to 500 MB on a 100 Mbit/s line (1 GB with
`--parallel`), and more on faster ones. Usually it is less, as each direction
stops once its results settle.

| Option | Meaning |
|---|---|
| `-s` | Test download, then upload (the default) |
| `--parallel` | Test both at the same time |
| `-d`, `-u` | Skip the download or the upload test |
| `-M <seconds>` | Maximum test time (default: 40) |
| `-I <interface>` | Use this network interface |
| `-C <url\|file>` | Use another test server's configuration |
| `-r <host>` | Connect to this host or IP for the configuration |
| `-k` | Do not verify the server's certificate |
| `-c [file]` | Print the results as JSON, or write them to a file |
| `-v` | Show detailed results |
| `--no-history` | Do not keep this result for the next comparison |
| `-S <port>` | Run a test server on this port |


## The result

- **Capacity** is your speed in each direction.
- **Responsiveness** is how many round trips per minute (RPM) the connection
  manages while it is full. Higher is better. It includes the distance to
  the server.
- **Bufferbloat** is how much the full line slows everything else down,
  compared with an idle line. This is what you can fix.
- **Where** compares the latency to your router with the latency to the
  internet:
  - when only the internet latency rises, the queue is in the modem or at
    the provider;
  - when both rise, it is in your Wi-Fi or home network.

The [guide to fixing it](docs/fix.md) explains the grades and the fixes, router
by router. The [method](docs/method.md) describes exactly what is measured.

## Test servers

By default, `networkquality` uses Apple's public test servers, which answer
from a site near you. Any server that follows the IETF draft works with `-C`.
You can run one yourself, for example to test your Wi-Fi alone:

```sh
networkquality -S 4043                                        # on one computer
networkquality -k -C https://192.168.1.10:4043/.well-known/nq # on another
```

*`networkquality` is an independent project. It is not affiliated with or
endorsed by Apple.*

## Privacy

`networkquality` has no telemetry and sends your results nowhere.

- **The test server** sees your IP address, as any website does.
- **Your router** is pinged during the test, and asked for its make and
  model over UPnP. Both stay on your local network.
- **The history** used for the before/after comparison is stored on your
  computer:
  - Windows: `%LOCALAPPDATA%\networkquality\history.json`
  - Linux: `~/.local/state/networkquality/history.json`

  It keeps the date, the grade and the speeds. It recognizes your network by
  the router's MAC address, but stores only a hash of it, salted with a
  random secret made on your computer. Without the router's MAC address,
  against a test server on your own network, or when a direction got no
  grade, nothing is kept. `--no-history` turns it off.
- **Results you share**, the output or the JSON from `-c`, name your internet
  provider, the test server, your network adapter, and your router's make and
  model. They show your router's address only when it is a private IPv4
  address, such as 192.168.1.1, as most home networks use. They contain no
  MAC address, not the history's hash, not the name you gave your router, and
  not your public IP address.

## Building and testing

```sh
cargo build --release
cargo test
```

The tests include end-to-end runs against the built-in test server. On
Linux, `testing/netem/run.sh` builds a small network out of namespaces and
creates real bufferbloat, so you can check the grades and locations:

```sh
sudo bash testing/netem/run.sh target/release/networkquality
```

## License

[MIT](LICENSE)
