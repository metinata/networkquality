# Fixing a laggy connection

`networkquality` measured how much longer everything waits while your
connection is busy. This guide explains the result and how to fix it.

Most people need only three sections:

1. [What is happening](#what-is-happening)
2. [Turn on Smart Queue Management](#turn-on-smart-queue-management)
3. The section for your router, from the [list of routers](#routers)

## What is happening

Your connection has a waiting line at its slowest point. That point is
usually your modem or router, sometimes the provider's equipment, and
sometimes your Wi-Fi.

When something fills the connection, data piles up in that line. It might be
a game update, a cloud backup or someone's video upload. Everything else
waits behind it: your video call, your game, the click that opens a page.

A speed test still shows good numbers, but the connection feels slow. This is
called *bufferbloat*.

Buying a faster plan rarely fixes it: the line gets shorter, but it is still
there. Managing the line fixes it. Routers do this with a feature called
**Smart Queue Management (SQM)**. It keeps the line short and lets small,
urgent traffic go first.

### The grade

`networkquality` compares round trips to the test server while the
connection is idle and while it is fully loaded: the typical ones (the
median) and the slow ones (the 90th percentile). The larger rise is the
*added latency*. The grade uses the same bands as the Waveform bufferbloat
test; the two tests measure differently, so their grades for the same line
can differ:

| Grade | Added latency | What you notice |
|---|---|---|
| A+ | under 5 ms | Nothing |
| A | under 30 ms | Nothing |
| B | under 60 ms | Fast-paced games may notice |
| C | under 200 ms | Calls and games stutter while something downloads or uploads |
| D | under 400 ms | Calls freeze, games lag, pages hesitate |
| F | 400 ms or more | The connection feels broken while busy |

An A+ is not required. Good SQM keeps a few milliseconds of queue on
purpose, so an A is a great result.

Upload is usually worse than download. The upload speed is lower, so the same
amount of waiting data takes longer to clear.

### Where the delay builds up

While the test runs, `networkquality` also pings your router. The result
tells you which kind of fix you need:

| Router latency under load | Where the line is | What helps |
|---|---|---|
| Stays flat | In the modem, or at the provider | [SQM](#turn-on-smart-queue-management) |
| Rises too | In your Wi-Fi or home network | [Fix the Wi-Fi](#when-the-delay-is-in-your-wi-fi) |
| Rises partly | Both | Both |

To check, run the test from a computer connected to the router by an
Ethernet cable. If the cable result is good and the Wi-Fi result is bad, the
problem is the Wi-Fi.

<a id="sqm"></a>
## Turn on Smart Queue Management

SQM limits your traffic to just below the speed of your line. The waiting line
then forms inside your router, which keeps it short and fair, instead of in
the modem's large buffer. Look for a setting called one of these:

- SQM, or Smart Queue
- QoS with fq_codel, or QoS with CAKE
- Anti-Bufferbloat

### Which speeds to enter

`networkquality` prints them under *How to fix it*. They are a share of what
it measured:

- **Upload: 90%** of the measured upload.
- **Download: 85%** of the measured download. Download shaping is less
  precise, so it needs more room.

Then fine-tune:

1. Enter the speeds and save.
2. Run `networkquality` again. It shows the change since your last run.
3. If the grade is still C or worse, lower both speeds by about 10% and test
   again.
4. If the grade is A, you can raise the speeds in small steps until the delay
   comes back, then go one step down.

With SQM on, the measured speed will be close to the limit you set, a bit
lower than before. That is expected: you trade a little speed for a
connection that stays responsive.

On cable, mobile and satellite connections the speed changes during the day.
Use lower settings there, or a router that adjusts them automatically. On
OpenWrt and GL.iNet that is cake-autorate.

### Overhead (if your router asks)

Some routers ask for the *link layer* or *overhead*, because a shaper counts
bytes on the wire and a speed test counts only data. If you do not know
yours, use **Ethernet with 44 bytes of overhead**. A value a little too high
costs a bit of speed; a value too low lets the delay come back.

| Connection | CAKE keyword | Overhead |
|---|---|---|
| Cable (DOCSIS) | `docsis` | 18 |
| VDSL2 with PPPoE | `pppoe-ptm` | 30 |
| VDSL2 without PPPoE | `bridged-ptm` | 22 |
| Fiber with PPPoE and a VLAN (common in Turkey) | `ethernet` | 44 or more |
| Not sure | `conservative` | 44 to 48 |

### Router speed limits

SQM needs processing power. Many home routers handle SQM only up to a few
hundred Mbit/s, and some turn off hardware acceleration when SQM is on.

If the measured speed falls well below the limit you entered and the delay is
still high, the router's processor is the bottleneck. Shape only the upload
(the direction that usually matters most), or use faster hardware. Limits
mentioned by vendors and users are listed under each router.

<a id="routers"></a>
## Routers

`networkquality` asks your router for its make and model over UPnP and links
here. Menu names change with firmware updates. If yours looks different,
search the router's settings for *SQM*, *Smart Queue*, *QoS* or
*bandwidth*.

| Router | Real SQM? | Section |
|---|---|---|
| eero | Yes | [eero](#eero) |
| GL.iNet | Yes | [GL.iNet](#glinet) |
| OpenWrt (any router) | Yes | [OpenWrt](#openwrt) |
| Ubiquiti UniFi, EdgeRouter | Yes | [UniFi](#unifi) |
| MikroTik | Yes | [MikroTik](#mikrotik) |
| pfSense | Yes | [pfSense](#pfsense) |
| OPNsense | Yes | [OPNsense](#opnsense) |
| Firewalla | Yes | [Firewalla](#firewalla) |
| ASUS with Asuswrt-Merlin | Yes | [ASUS](#asus) |
| ASUS | Partly | [ASUS](#asus) |
| Netgear | Partly | [Netgear](#netgear) |
| Starlink | Built in, no settings | [Starlink](#starlink) |
| FRITZ!Box | No (priorities only) | [FRITZ!Box](#fritzbox) |
| TP-Link Archer and Deco | No (priorities only) | [TP-Link](#tp-link) |
| Google Nest Wifi | No (priorities only) | [Google](#google) |
| A modem from your internet provider | Almost never | [Provider modems](#isp-modem) |

"Priorities only" means the router can put one device or app first. That does
not shorten the waiting line, so it rarely fixes bufferbloat.

<a id="eero"></a>
### eero

1. Open the eero app and go to **Settings > Advanced networking > Network
   services**.
2. Turn on **SQM**. Older app versions call it *Optimize for Conferencing
   and Gaming*, under *eero Labs*.

eero sets the speeds itself, and there is nothing to enter. SQM is not
available in bridge mode or on eero Business. eero describes it as best for
connections under 500 Mbit/s, and newer models are reported to handle more.

<a id="glinet"></a>
### GL.iNet

1. Open the admin panel (usually `http://192.168.8.1`).
2. Go to **FLOW CONTROL > SQM**.
3. Choose **cake**, then enter the speeds from `networkquality`, or use **Run
   Speedtest** and reduce the result to 90% for upload and 85% for download.
4. On cable, mobile or satellite internet, turn on **Cake Autorate** if your
   model has it.

This applies to firmware 4.x, for example Flint 2, 3 and 4, Beryl AX and
Slate 7. SQM turns off network acceleration and is not available in Drop-in
Gateway mode.

<a id="openwrt"></a>
### OpenWrt

1. Install **luci-app-sqm** under **System > Software**.
2. Open **Network > SQM QoS** and tick **Enable**.
3. Interface: your WAN device. With PPPoE, that is `pppoe-wan`.
4. Download and upload: the speeds from `networkquality`, **in kbit/s**
   (multiply Mbit/s by 1000).
5. Queue discipline: **cake**, with **piece_of_cake.qos**.
6. Link layer adaptation: **Ethernet** with the overhead from the table
   [above](#overhead-if-your-router-asks), or 44 if unsure.

Turn off hardware flow offloading. SQM runs on one processor core per
direction, so small routers may top out at a few hundred Mbit/s.

<a id="unifi"></a>
### UniFi (Ubiquiti)

1. In UniFi Network, go to **Settings > Internet** and select your WAN.
2. Under **Advanced**, choose **Manual**.
3. Turn on **Smart Queues** and enter the download and upload speeds.
4. Apply.

Ubiquiti does not recommend Smart Queues for connections of 300 Mbit/s or
more, because the gateway's processor limits the speed. EdgeRouters have the
same feature in the EdgeOS web interface under **QoS > Smart Queue**: add a
policy for the WAN interface with the download and upload speeds.

<a id="mikrotik"></a>
### MikroTik (RouterOS 7)

Create a CAKE queue type, then a simple queue that uses it. `max-limit` is
upload/download. Use the speeds from `networkquality`, and the address range
of your LAN as the target:

```
/queue type add name=cake-default kind=cake cake-nat=yes
/queue simple add name=internet target=192.168.88.0/24 max-limit=17M/80M queue=cake-default/cake-default
```

Things to watch:

- **FastTrack.** Connections handled by FastTrack skip simple queues, so
  disable FastTrack, or use a queue tree on the interfaces instead.
- **One shaper only.** Let `max-limit` do the limiting and leave
  `cake-bandwidth` unset, not both.
- **Optional extras.** `cake-overhead-scheme` (for example `pppoe-ptm` or
  `docsis`) and `cake-ack-filter=filter` on the upload queue.

<a id="pfsense"></a>
### pfSense

Netgate's recipe is called *Configuring CoDel Limiters for Bufferbloat*:

1. Under **Firewall > Traffic Shaper > Limiters**, create *WANDown* and
   *WANUp* with your speeds.
   - Queue management algorithm: **Tail Drop**.
   - Scheduler: **FQ_CODEL**.
   - ECN: on.
2. Add a child queue to each: *WANDownQ* and *WANUpQ*.
3. Under **Firewall > Rules > Floating**, add a rule on WAN:
   - direction **out**, source **WAN address**;
   - In pipe: *WANUpQ*; Out pipe: *WANDownQ*.
4. Reset the firewall states and test again.

<a id="opnsense"></a>
### OPNsense

1. Under **Firewall > Shaper > Pipes**, use the advanced view to create two
   pipes:
   - one for download and one for upload, with your speeds;
   - scheduler **FlowQueue-CoDel**, with ECN on.
2. Under **Queues**, add one queue for each pipe.
3. Under **Rules**, add rules on WAN:
   - direction **in** goes to the download queue;
   - direction **out** goes to the upload queue.
4. Test again, and raise the speeds until the delay starts to come back.

<a id="firewalla"></a>
### Firewalla

In the Firewalla app, open **Smart Queue**, choose **fq_codel** or **CAKE**,
and enter your speeds. This works on Gold, Purple and other models in router
mode.

<a id="starlink"></a>
### Starlink

The Starlink router already runs fq_codel, and Starlink improved its network
buffers in 2024. There is nothing to configure.

If you still see a C or worse, you can use your own SQM router:

1. In the Starlink app, go to **Settings > Bypass Mode**. Turning it off later
   needs a factory reset, and the Gen 2 router needs the Ethernet adapter.
2. Connect an OpenWrt or GL.iNet router running CAKE with **cake-autorate**.
   Starlink's speed changes often, so a fixed speed does not work well.

Short, regular delay spikes every 15 seconds are satellite handovers, not
bufferbloat.

<a id="asus"></a>
### ASUS

**Stock ASUS firmware**

1. Go to **Adaptive QoS > QoS** and turn on **Enable QoS**.
2. Set the QoS type to **Traditional QoS**, or Bandwidth Limiter.
3. Enter your upload and download speeds.

*Adaptive QoS* only sets priorities. Newer firmware has *Adaptive QoE*,
which only sets priorities too and has no speed entry, so it does not fix
bufferbloat.

**Asuswrt-Merlin** (free replacement firmware for many ASUS models)

1. Go to **Adaptive QoS > QoS** and set the QoS type to **Cake**.
2. Enter your speeds.

Cake turns off hardware acceleration, so expect a limit around 350 Mbit/s.
Merlin 3006.102.9 and later also have a hardware-accelerated AQM for upload.
It works with DHCP and static connections, but not PPPoE.

<a id="netgear"></a>
### Netgear

- **Nighthawk and Orbi with Dynamic QoS:** open `routerlogin.net`, go to
  **BASIC > Home > Dynamic QoS**, enable it, and enter your speeds.
  Speedtest detection is possible, but entering your speeds is more
  reliable. Netgear says it helps up to about 250 Mbit/s.
- **Older models:** **ADVANCED > Setup > QoS Setup > Upstream QoS**, then
  "Enable Upstream QoS" and enter the upload speed. This shapes upload only.
- **Nighthawk Pro Gaming (DumaOS):** **QoS > Anti-Bufferbloat**, set to
  *Always*, then set the bandwidth sliders.

Netgear does not say which queue management these use. Test before and after.

<a id="fritzbox"></a>
### FRITZ!Box

The FRITZ!Box has prioritization (**Internet > Filters > Prioritization**)
but no SQM. Priorities can protect calls a little, but the waiting line stays.

- **Behind another modem or a fiber ONT** (common in Turkey): enter your real
  speeds under **Internet > Account Information > Connection Settings**.
  Without them, prioritization cannot work.
- **If the delay stays high:** put an SQM router behind it, as described in
  [Provider modems](#isp-modem).

<a id="tp-link"></a>
### TP-Link (Archer and Deco)

TP-Link's QoS gives some devices priority, and it is not SQM:

- **Archer:** **Advanced > QoS**, or **HomeCare > QoS**.
- **Deco:** in the app, **More > QoS**.

In 2025 and 2026, users of several Archer models reported that QoS made
bufferbloat *worse* after a firmware update (grades dropped from A/B to F).
If you have QoS on, turn it off and test again.

For real SQM, put an SQM router behind it, or replace it.

<a id="google"></a>
### Google Nest Wifi

Google Home's **Wi-Fi > Network settings > Preferred activities** puts video
calls first. It sets priorities only, and there is no SQM and no speed
setting.

If the delay is upstream, put an SQM router between the modem and the Nest
Wifi, as described in [Provider modems](#isp-modem).

<a id="isp-modem"></a>
### A modem from your internet provider

Modems supplied by internet providers almost never have SQM. This covers ZTE,
Huawei, Sagemcom, Zyxel, Technicolor, Sercomm, Arcadyan, Askey, Nokia, AirTies
and similar models. The fix is to add a router that has SQM, and let it handle
the traffic.

**Pick a router with SQM**

- OpenWrt-based routers such as GL.iNet, eero, UniFi, MikroTik or Firewalla.
- For speeds above 300 Mbit/s, check that the model can run SQM at your speed.

**Connect it** (best layout first)

1. **The modem in bridge mode, your router dials PPPoE.** You need the PPPoE
   username, password and VLAN from your provider. The modem then only
   converts the signal, and your router does everything else.
2. **Fiber with a separate ONT box:** connect your router directly to the
   ONT and set up PPPoE on it.
3. **If bridge mode is not possible:** connect your router's WAN port to the
   modem, and add the router's address to the modem's **DMZ** (also called
   *exposed host*). This is *double NAT*. It still works for SQM, because
   your router becomes the slowest point.

Whatever the layout:

- **Turn off the modem's Wi-Fi.**
- **Connect every device to your new router.** A device on the modem
  bypasses SQM and can still fill the line.
- **Then run `networkquality` again** from a device on the new router.

<a id="turkey"></a>
## Turkey

Most fiber and VDSL lines in Turkey use **PPPoE**. Lines on Türk Telekom
infrastructure, including resellers such as TurkNet, usually use **VLAN 35**.

Provider modems do not have SQM, so the fix is your own router with SQM, as
described in [Provider modems](#isp-modem).

The details below are reported by users on Turkish forums and change over
time. **Confirm them with your provider.**

| Provider | What users report |
|---|---|
| **Türk Telekom** | **Credentials:** ask 444 1 444 for the PPPoE details. **Own modem:** fiber lines reportedly require TT's rented modem. **Bridge mode:** some modem firmware disables it; if bridge mode is not available, use the DMZ layout. |
| **TurkNet** | **Own router:** reported to work with PPPoE and VLAN 35. **Credentials:** by SMS or from the *Online İşlemler* page. **MAC address:** some lines need it cloned. |
| **Turkcell Superonline** | **Network:** Superonline runs its own fiber network. **Own router:** some users connect one with PPPoE after cloning the Superonline modem's MAC address. **VLAN:** reports differ. **Ask first:** some users say Superonline accepts only its own devices. |
| **Vodafone Net** | **Network:** runs on Türk Telekom or Superonline infrastructure depending on the area, so the settings follow that network. **Credentials:** ask Vodafone for the PPPoE username, password and VLAN. |
| **Türksat Kablonet** | **Connection:** cable (DOCSIS) with no PPPoE; the modem is identified by its MAC address. **Bridge mode:** Türksat may need to turn it on for you. **Upload delay:** older DOCSIS 3.0 modems often have large upload delays. |

If you cannot replace or bridge the modem, shaping only the upload on your own
router still fixes the most common complaint: calls breaking while something
uploads.

<a id="limit-at-the-source"></a>
## No new hardware: limit the heavy traffic where it starts

If you know what fills the line, limit it there. This helps even without SQM.

**Windows Update**

- Go to **Settings > Windows Update > Advanced options > Delivery
  Optimization > Advanced options**.
- Set download limits, as a speed or a percentage of your bandwidth. The page
  also has upload limits and a monthly upload cap.

**Apps that move a lot of data**

| App | Where to look (menus change between versions) |
|---|---|
| Steam | **Settings > Downloads > Limit download speed** |
| Epic Games Launcher, Battle.net | Their settings have a download limit |
| OneDrive | **Settings > Sync and back up > Advanced settings > Upload rate** |
| Google Drive | **Settings > Bandwidth settings** |
| Dropbox | **Preferences > Bandwidth** |
| iCloud and photo backups | Let them run at night, or pause them during calls |
| Backup software | Most have a speed limit or a schedule; run them at night |

**Advanced: cap an app's upload on Windows** (as administrator)

The policy below is lost at restart:

```powershell
New-NetQosPolicy -Name "BackupCap" -AppPathNameMatchCondition "backup.exe" -ThrottleRateActionBitsPerSecond 5MB -PolicyStore ActiveStore
```

**Advanced: a Linux computer that uploads a lot** (a NAS or a backup server)

This fixes that computer's own uploads:

```sh
sudo tc qdisc replace dev eth0 root cake bandwidth 18mbit
```

<a id="wifi"></a>
## When the delay is in your Wi-Fi

When the router's own latency rises during the test, the waiting line is
between your computer and the router. Settings for the internet line cannot
fix that. Instead:

1. **Move closer to the router**, or remove obstacles. Walls and floors weaken
   the signal, and a weak signal makes everything slower.
2. **Use the 5 GHz or 6 GHz network.** 2.4 GHz is slower and crowded by
   neighbors.
3. **Use Ethernet** for the devices where lag matters: a game console, a work
   computer, a TV.
4. **With mesh Wi-Fi**, the link between mesh units may be the slow part.
   Test next to the main unit, or connect the units with cable.
5. **Powerline adapters and Wi-Fi extenders** often add delay under load.
6. **Consider a better access point.** Those with *airtime fairness* and
   fq_codel for Wi-Fi keep the delay low; OpenWrt, eero and Google mesh
   routers have them.

<a id="look-alikes"></a>
## Things that look like bufferbloat

| What you see | Likely cause | What to do |
|---|---|---|
| Note about a VPN | The test measured the VPN's path | Turn off the VPN and test again |
| "Not idle when the test started" | Another device or app was using the line | Test when the network is quiet |
| Low RPM but a good grade | The test server is far away | Nothing to fix. RPM includes the distance; the grade does not. |
| Results worse in the evening | The provider's network is congested at peak hours | Test at different times. SQM fixes your own queue, not the provider's. |
| Mobile connection (4G/5G) | The mobile network's capacity changes from moment to moment | Test at a different place or time |
| Speed far below the SQM limit, and still a high delay | The router's processor cannot keep up | Lower the limit, shape upload only, or use faster hardware |

## Check the result

Run `networkquality` again after each change. It keeps a small history of
your results on this computer, per network, and shows the change. For
example:

```
Before (2026-12-11 21:04): F (+398 ms). Now: A (+22 ms). Fixed!
```

To turn the history off, use `--no-history`. The history file never leaves
your computer and holds no addresses.

## Sources

Checked in December 2026.

**General**

- bufferbloat.net, *What can I do about Bufferbloat?*:
  https://www.bufferbloat.net/projects/bloat/wiki/What_can_I_do_about_Bufferbloat/
- Waveform bufferbloat test and grade bands:
  https://www.waveform.com/tools/bufferbloat
- IETF draft *Responsiveness under Working Conditions* (draft 09):
  https://datatracker.ietf.org/doc/draft-ietf-ippm-responsiveness/

**OpenWrt and CAKE**

- OpenWrt SQM guide:
  https://openwrt.org/docs/guide-user/network/traffic-shaping/sqm
- *How OpenWrt vanquishes bufferbloat*:
  https://forum.openwrt.org/t/how-openwrt-vanquishes-bufferbloat/189381
- tc-cake(8): https://man7.org/linux/man-pages/man8/tc-cake.8.html
- cake-autorate: https://github.com/lynxthecat/cake-autorate

**Routers and firewalls**

- GL.iNet SQM: https://docs.gl-inet.com/router/en/4/interface_guide/sqm/
- eero SQM:
  https://eero.com/support/articles/what-is-smart-queue-management-sqm
- UniFi Smart Queues:
  https://help.ui.com/hc/en-us/articles/12648661321367
- MikroTik CAKE:
  https://manual.mikrotik.com/docs/firewall-and-quality-of-service/queues/queue-types/cake
- pfSense CoDel limiters:
  https://docs.netgate.com/pfsense/en/latest/recipes/codel-limiters.html
- OPNsense shaper:
  https://docs.opnsense.org/manual/how-tos/shaper_bufferbloat.html
- Netgear Dynamic QoS: https://kb.netgear.com/25613
- ASUS QoS: https://www.asus.com/support/faq/1010935
- Asuswrt-Merlin changelog: https://github.com/RMerl/asuswrt-merlin.ng

**Consumer routers and services**

- TP-Link QoS: https://www.tp-link.com/us/support/faq/1104/
- TP-Link community, QoS regression thread:
  https://community.tp-link.com/us/home/forum/topic/850416
- FRITZ!Box prioritization:
  https://fritz.com/en/apps/knowledge-base/FRITZ-Box-7690/228_Prioritizing-internet-access-for-important-network-applications-and-devices
- Google Nest Wifi preferred activities:
  https://support.google.com/googlenest/answer/9541371
- Starlink bypass mode:
  https://www.starlink.com/support/article/a0fe8d51-32f7-d2b9-d74a-801e31ad9f6a

**Windows**

- Delivery Optimization:
  https://learn.microsoft.com/windows/deployment/do/waas-delivery-optimization-reference
- New-NetQosPolicy:
  https://learn.microsoft.com/powershell/module/netqos/new-netqospolicy

Corrections are welcome: open an issue with your router model, firmware
version and the menu path you see.
