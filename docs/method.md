# How networkquality measures

`networkquality` follows the IETF draft *Responsiveness under Working
Conditions*
([draft-ietf-ippm-responsiveness-09](https://datatracker.ietf.org/doc/draft-ietf-ippm-responsiveness/)).
On top of it, it adds a bufferbloat grade, a check of where the delay builds
up, and advice.

This page describes what it does, and where it differs from the draft.

## 1. Configuration

The test starts with an HTTPS GET of the configuration URL. The default is
`https://mensura.cdn-apple.com/.well-known/nq`, Apple's public server. The
answer is JSON:

```json
{
  "version": 1,
  "urls": {
    "small_download_url": "https://example.net/small",
    "large_download_url": "https://example.net/large",
    "upload_url": "https://example.net/slurp"
  },
  "test_endpoint": "edge-12.example.net"
}
```

**Rules for the configuration**

- `version` must be 1.
- Each required key must appear exactly once; unknown keys are ignored.
- The three URLs must use HTTPS, with the same host and port.
- `test_endpoint` is optional. When present, connections go to its addresses
  while TLS and HTTP keep using the URL's host name, like an entry in a hosts
  file.

**Apple's extra headers**

Apple's server adds headers with the network the request came from:
`Apple-Client-ASN` and `Apple-Client-ASN-Company`. `networkquality` shows that
provider name in the report and uses it for advice specific to the provider.

**Connections**

All test connections use HTTP/2 over TLS 1.2 or 1.3. They follow Happy
Eyeballs: IPv6 first, then IPv4 after 250 ms. The client sends an X25519 key
share, as browsers do. A server that wants another group asks for it with a
HelloRetryRequest, which costs a second round trip; the TLS time is counted
per round trip (see below), so that does not distort the result. The built-in
test server (`-S`) takes X25519, so its handshakes take one round trip.

## 2. Idle latency

Before any load, `networkquality` measures the idle connection in 10 rounds,
100 ms apart. Each round has two measurements:

- **A foreign probe.** A new connection, timed in three parts: the TCP
  handshake, the TLS handshake and an HTTP GET of `small_download_url`. The
  TLS time is per round trip, so two round trips count once. That covers
  TLS 1.2, and a TLS 1.3 server that asks for another key share with a
  HelloRetryRequest.
- **A GET on a warm connection** that is already open.

**Idle Latency** in the summary is the mean of the three trimmed means (TCP,
TLS, HTTP). That is how Apple computes it.

## 3. Load

The draft's load-generating connections each run one endless transfer:

- **Download:** a GET of `large_download_url`.
- **Upload:** a POST of incompressible data to `upload_url`.

The test starts with one connection per direction and adds one every
interval, up to 16 per direction. A new connection has 10 seconds for its
TCP handshake and 10 for TLS. On a badly bloated line it can need more; when
the direction already has a working connection, that does not end the test,
because it is what the test measures. The direction then carries on with the
connections it has, and adds no more. Goodput counts what the load
connections move, without the probes:

- **Download:** the bytes of the responses as they arrive.
- **Upload:** the bytes the server's TCP has acknowledged, as the operating
  system reports them: `TCP_INFO` on Linux and `SIO_TCP_INFO` on Windows.
  These include the TLS and HTTP/2 framing, about 0.2%.

**Why the upload is not counted as it is handed over.** Data passed to
HTTP/2 can wait in buffers on the computer: in HTTP/2, in TLS and in the
socket. A new connection fills them at once, and one opens every interval.
Counting at the hand-over therefore adds those buffers to the speed of every
interval in which a connection opens. In a test on a 16 Mbit/s link with
quarter-second intervals, it read 56 Mbit/s, and the SQM advice is set from
this number.

Upload connections also keep their buffers small: 64 KB in HTTP/2, 16 KB of
TLS records, and on Linux at most 16 KB unsent in the socket
(`TCP_NOTSENT_LOWAT`). A self probe on an upload connection waits behind
these buffers, so keeping them small also keeps that wait short.

Windows has no `TCP_NOTSENT_LOWAT`: there the socket can hold about 64 KB
that is not sent yet. On a slow uplink a self probe waits behind it, so the
upload RPM can read lower on Windows than on Linux or macOS, by as much as
half on lines of a few Mbit/s. The bufferbloat grade uses foreign probes
only, which open connections of their own, so it is not affected.

Systems that do not report acknowledged bytes are Windows 10 before version
1703, Linux before 4.1, and macOS. On them the upload is counted at the
hand-over, and the results carry a note that the upload speed may read high,
with what to do about the SQM speed. On macOS it does read high: in the
end-to-end test, a 16 Mbit/s link reads more than twice its speed. This is
one reason macOS is not supported yet; Apple's `networkQuality` is the tool
there.

**Order of the directions**

- **Default (sequential):** download first, then upload, with a short pause
  between them. This shows which direction suffers, which matters for the
  diagnosis: upload bloat is the most common kind and the most often
  overlooked.
- **`--parallel`:** both directions at once.

**Probes under load**

Probes run during the whole load, alternating between two kinds:

- **Foreign probes** open a new connection, as at idle. They show what a new
  connection experiences, such as a web page opening.
- **Self probes** send a GET of `small_download_url` on a random load
  connection. They show what the busy connection itself experiences.

## 4. When a direction is done

Every interval (1 s), `networkquality` updates two moving averages over the
last **MAD = 4** intervals: one of the goodput and one of the RPM.

1. **Goodput is saturated** when the standard deviation of the last four
   moving averages is below **SDT = 5%** of the latest one. This can happen at
   the seventh interval at the earliest.
2. **Responsiveness is stable** when, after saturation, the same test holds
   for the last four RPM values.
3. **The direction is done** when both are true, or when its share of the
   time limit (`-M`, 40 s by default) runs out.

A direction is not done while it stalls: when an interval moves less than
half the goodput at which it saturated (a Wi-Fi drop, a modem resync), the
last four RPM values still come from before, and would look stable. A
result that ends in a stall carries a note, and the advice then gives no
speeds for SQM, as the measured ones read low.

Each result carries a confidence, shown as "accuracy" with `-v`:

| Confidence | Goodput | RPM |
|---|---|---|
| High | Saturated, and not stalled at the end | Stable |
| Medium | Not saturated after four moving averages (seven intervals), or stalled at the end | Goodput saturated four or more intervals before the end, but not stable |
| Low | Fewer than seven intervals | Anything less |

This is stricter than the draft, which calls a result Low only when fewer
than four intervals ran: here Low also means the value was still changing,
and a Low result adds a note that it did not settle.

## 5. Responsiveness (RPM)

The draft's formula uses the probes of the last four intervals:

```
RPM = ( 60000 / ((TM(tcp_foreign) + TM(tls_foreign) + TM(http_foreign)) / 3)
      + 60000 / TM(http_self) ) / 2
```

- `TM` is a trimmed mean that drops the slowest 5% of the values (**TMP =
  95%**).
- The result is in round trips per minute, so 60000 / RPM is the working
  latency in milliseconds.

The summary rates RPM the way Apple's tool does:

| Rating | RPM |
|---|---|
| Low | 200 or below |
| Medium | 201 to 1000 |
| High | above 1000 |

With `-v`, `networkquality` also shows the draft's categories: Poor up to 300
(the draft's "300 RPM or worse"), Fair up to 999, Good from 1000, and
Excellent from 6000.

Each pair of numbers is printed as Apple's tool prints it: the latency beside
an RPM is 60000 divided by the RPM as printed ("869.565 milliseconds | 69
RPM"), and the idle RPM comes from the whole milliseconds ("15.125
milliseconds | 4000 RPM").

## 6. Bufferbloat grade

RPM includes the distance to the server. A connection with no bufferbloat
still scores low against a far-away server. The grade therefore uses the
**latency the load adds** instead:

```
added = max( p90(loaded) − p90(idle), median(loaded) − median(idle) )
```

- **Round trip** is the mean of a foreign probe's TCP, TLS and HTTP times.
- **Loaded** means the foreign probes of the direction's last four intervals.
- **The 90th percentile** counts because the worst moments are the ones
  people notice. It is compared with the idle 90th percentile, so a line
  whose round trip varies as much at idle as under load (mobile, satellite,
  a weak Wi-Fi) is not graded as bloated for its jitter.
- **The median** catches a general rise even when a few slow idle probes
  raise the idle 90th percentile.

**Probes that do not finish.** On a badly bloated line a probe can take
longer than the test. A probe still running at the end of the direction, or
given up (after 15 s, or when its TCP or TLS handshake took more than 10 s),
has a round trip of at least a quarter of the time it ran, as it waits for
three or four round trips (TCP, one or two for TLS, HTTP). Such a probe,
running in the last four intervals, counts with that least value once it is
above the 90th percentile of the probes that finished in them, or, when none
did, above the idle 90th percentile: it is then surely one of the slow ones.
A probe that ran too briefly to show that does not count. One cut off a
moment after it started would read as almost no delay, and pull the result
down. Without the probes that count, the worst direction could lose its
slowest measurements, or drop out of the grade altogether. When such a lower
bound affects the result, the report says "or more". A direction left with
no measurement at all gets no grade; the report says so, and the result is
not kept for the before/after comparison.

Each direction is graded on its own, with the same bands as the Waveform
bufferbloat test. The two tests measure differently, so they can grade the
same line differently. The overall grade is that of the worse direction.

| Grade | Added latency |
|---|---|
| A+ | under 5 ms |
| A | under 30 ms |
| B | under 60 ms |
| C | under 200 ms |
| D | under 400 ms |
| F | 400 ms or more |

## 7. Where the delay builds up

During the whole test, `networkquality` pings the default gateway (your
router) ten times a second. The pings do not wait for each other: each has
1.5 s for its answer, and a slow or lost answer holds up no other ping, so
every part of the test gets its ten pings a second. When the router left a
ping unanswered, it is pinged on for 2 s after the load (see below). At the
end, the test waits for the answers to the last pings. The pings go:

- **With ICMP.** On Windows this uses `IcmpSendEcho`, which needs no
  administrator rights. On Linux it uses an unprivileged ICMP socket, where
  `net.ipv4.ping_group_range` allows it.
- **With TCP, when ICMP gets no answer.** It times a TCP connection to port
  80, 443 or 53 instead.

**Baseline and router delay**

- **Baseline:** the median of the router pings before the load starts, or the
  fastest answer of the whole test when fewer than three came before it.
- **Router delay:** for each direction, the 90th percentile of the router
  pings during the direction's last four intervals, minus that baseline. A
  ping without an answer can count as 1.5 s, the time it waited: under load,
  a lost ping is as much a sign of a congested Wi-Fi as a late one.
- **Pings lost when idle too:** some routers leave pings unanswered whether
  the line is busy or not, for example when they answer only so many pings
  a second, often after a first burst; some links lose a packet now and
  then. That is no queue. So the test takes the share of pings the router
  leaves unanswered while the line is idle: before the load, and from 0.5 s
  to 2 s after it, when any burst is long used up. The larger share counts,
  each from at least five pings, and smoothed as if one more ping had been
  lost and one more answered. Lost pings count as 1.5 s only when there are
  clearly more under load than that share leads one to expect, by over two
  standard deviations; then those beyond the expected number count.

For a direction graded B or worse:

| Router delay | Where | Why |
|---|---|---|
| at least max(30 ms, half the added latency) | Local: the Wi-Fi or home network | The queue is between the computer and the router |
| at most a quarter of the added latency, but never below 10 ms or above 30 ms | Upstream: the modem or the provider | The router stays fast while the internet gets slow |
| in between | Both | |

This tells the user which fix to try: SQM in the router for an upstream
queue, and better Wi-Fi or a cable for a local one. The 30 ms limits keep
small rises, which router pings show on their own under load, from deciding
the matter, and a router that adds hundreds of milliseconds from being
called fast. At grade B the advice says it less firmly.

**When there is no router to ask.** The router checks run only when the
gateway looks like a router of your own: an IPv4 gateway with a private
address, or an IPv6 one. They are skipped on a mobile connection, through a
VPN, and when the gateway has a public or carrier-grade NAT (100.64.0.0/10)
address, as when the computer is plugged straight into a bridged modem. The
gateway's pings would then cross the loaded line too; the location stays
unknown, and the report says why.

**Limits**

- **Routers answer pings with their own processor.** A busy router can
  answer late even though it forwards traffic quickly.
- **Router pings can take another path.** On some home networks they go
  through a different queue than the internet traffic, for example through
  a mesh unit.
- **When the router does not answer at all,** the location stays unknown,
  and the report says so.

## 8. Other checks

These checks only explain the result; they never change the grade:

- **Interface.** The type (Wi-Fi, Ethernet, mobile, tunnel) comes from the
  operating system. For Wi-Fi it also reads the signal strength, band,
  standard and link rate: through the WLAN API on Windows, and through
  `/proc/net/wireless` and `iw` on Linux. From Windows 11 24H2 on, Windows
  gives these details only to apps allowed to use the location (Settings >
  Privacy & security > Location > Let desktop apps access your location);
  without that, the report leaves them out, and the rest of the test is
  unchanged.
- **VPN.** Tunnel interfaces, and well-known VPN adapter names, are reported
  as a VPN. The router checks are then skipped, because they would test the
  wrong network.
- **Router model.** The router is asked for its make and model over UPnP. It
  must answer from the gateway's address. The answer picks the matching
  section of the [guide](fix.md), by whole words, so that "Pegasus" is not
  taken for ASUS. As any device can answer, a name is shown only if it has
  at most 64 characters and no control characters, markup, links, or web,
  mail or IP addresses; values with such addresses are left out of the JSON
  too. The report names the router by its make and model only: the name the
  owner gave it can help to recognize the make, but it is never shown, nor
  written to the JSON.
- **Local test server.** A test server with a private, link-local or
  loopback address measures the local network, not the internet line. The
  advice then speaks of that network, gives no SQM speeds, and the result is
  not kept for the before/after comparison.
- **Busy start.** If the idle round trips vary a lot, another device was
  probably using the line when the test started.
- **Distant server.** A high idle latency with a good grade means low RPM
  comes from distance, not from bufferbloat.

## 9. Differences from the draft

| Draft 09 | networkquality | Why |
|---|---|---|
| Interval (ID) of 5 s, called provisional | 1 s | Drafts 02 to 08 and Apple's tool use 1 s. With 5 s, one direction would take at least 35 s. |
| Up to 100 probes per second (MPS) | Up to 10 foreign and 10 self probes per second, and at most 5% of the capacity, but at least one of each per second | About 40 foreign probes per window are enough for a trimmed mean and a 90th percentile, and the lower rate is gentler on public servers. Below about 1 Mbit/s, one pair per second is more than 5%. |
| Both directions at once | Sequential by default; `--parallel` is available | To tell which direction suffers |
| HTTP/1.1, HTTP/2 or HTTP/3 | HTTP/2 only | Self probes share the load connections, which needs multiplexing (HTTP/2 or HTTP/3). HTTP/3 may come later. |

## 10. Output compatibility

**Text output.** The `==== SUMMARY ====` block matches Apple's
`networkQuality` on macOS 14 and later, as do its number formats: RPM
truncated, latency in milliseconds up to one second.

**JSON.** `-c` uses Apple's field names:

- dates: `start_date`, `end_date`;
- capacity and flows: `dl_throughput`, `ul_throughput`, `dl_flows`,
  `ul_flows`;
- idle latency: `base_rtt`, `il_h2_req_resp`, `il_tcp_handshake_443`,
  `il_tls_handshake`;
- probes under load: the `lud_foreign_*` and `lud_self_*` arrays;
- RPM: `responsiveness` with `--parallel`, or `dl_responsiveness` and
  `ul_responsiveness` in sequential mode, the default (Apple's tool tests
  both directions at once by default, so a script that reads
  `responsiveness` needs `--parallel`);
- other: `interface_name`, `os_version`, `test_endpoint`, and
  `error_code`/`error_domain` on failure.

The keys are sorted, and written as `"key" : value` as Apple writes them. The
diagnosis, the advice and the details are added under one extra key,
`networkquality`.

## 11. The test server (`-S`)

`networkquality -S <port>` serves the four endpoints the draft defines. It is
used by the tests, and is handy for testing a local network:

| Path | Serves |
|---|---|
| `/.well-known/nq` | The configuration. It points at the host and port the client used. |
| `/small` | 1 byte |
| `/large` | 8 GiB of incompressible data |
| `/slurp` | Accepts an upload of any size |

The server uses HTTP/2 over TLS, with a self-signed certificate made at start,
so clients need `-k`. Apple's `networkQuality -k -C <url>` works with it as
well. The certificate names only `localhost`, `127.0.0.1` and `::1`, so it
shows nothing of the computer's networks to those who connect.

The server takes up to 512 connections at once, and closes those that do not
finish the TLS handshake within 10 seconds, or that stop answering for 20.
