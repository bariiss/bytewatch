<p align="center">
  <img src="docs/icon.png" alt="Bytewatch logo: an eye made of eight bars" width="128">
</p>

<h1 align="center">Bytewatch</h1>

<p align="center">See which apps are using your network, live.</p>

![The Bytewatch window: total speed, a two-minute chart and a list of apps (sample data)](docs/screenshot.png)

- Download and upload speed right now, with a two-minute chart
- Drag across a spike to see which apps were busy during that interval
- Optional [local history](docs/history.md) for up to 30 days with CSV and JSON export
- Every app sorted by session total, download or upload
- What started it: not just `curl`, but `curl via install.sh, Terminal`. A program that was
  started in several ways is one row, which opens to show each of them
- **Countries and networks**: a chart or a live world map of where the traffic of all apps goes, and how much of it
- Click an app to see where it is connected: site, country, network (ASN) and address
- **Quality** view: latency, how much it varies and how much data was lost
- **Ports** view: which programs wait for connections, and whether your network can
  reach them
- **VPN, Wi-Fi or cable**: see which apps go around your VPN
- Search by app, network, country, address or port
- **Why is it slow?** One sentence that names the app which fills your connection
- **Is my call all right?** During a call in Teams, Zoom, Meet or FaceTime, Bytewatch says
  what makes it stutter: *Photos fills your upload*
- **Who made it?** The company that signed a program, or the package it is from. Programs
  that nobody vouches for get a mark
- A mark for **connections without encryption**
- **Alerts** when a new app uses the internet, uploads for a long time, opens a port to
  your network, goes around your VPN, reaches a new country or its own daily limit
- A **small window** that stays on top of all others
- **Data limit**: how much of your monthly or daily data is used, and by which app.
  It can count only on metered networks, such as the hotspot of your phone
- 16 languages, and settings for how often to measure, how it looks and more
- The current speed in the macOS menu bar, the Windows notification area or the panel
  of your Linux desktop
- **Watch a server from your desktop**: `bytewatch --host server1` opens its traffic in the
  same window, over [your own SSH](#another-computer)
- `bytewatch top` shows it all in the terminal
- [`bytewatch fleet`](docs/fleet.md) shows several SSH hosts side by side
- **Docker, Podman and Kubernetes**: on Linux, the name of the container behind each app
- `bytewatch run` tells you how much of the network one command used, what changed since
  the last time, and can fail if it was too much
- The right mouse button copies addresses, sites and paths or shows a program in its folder,
  and every row can be reached with the keyboard
- **Ask your AI assistant**: with [`bytewatch mcp`](#ai-assistants), Claude, Codex, Cursor
  and others can tell you what is using your network
- A [GitHub Action](#in-pull-requests) that tells you when a pull request makes your build
  download more
- Runs on macOS, Linux and Windows
- **No dependencies.** The window, the text, the drawing and the measuring are
  all in this repository and talk directly to the operating system.

![The connections of one app, with flag, site, network and address (sample data)](docs/connections.png)

Bytewatch only counts bytes. It does not read, store or send what your apps
transfer. Countries and networks come from a database inside the app.
[Site name lookups](#site-names) and GitHub checks for [new versions](#new-versions)
start off. [My IP](#my-ip) contacts ipify.org on request or if you explicitly
enable refresh on network changes. The optional speed test contacts Cloudflare.
Its separate connection test resolves example.com and pings the local IPv4 gateway.
[Outage monitoring](#outage-monitoring) is off by default and checks two public
IPv4 addresses and DNS when enabled. [Trace route](#traffic-map-and-route-checks)
sends ICMP only after you select an observed peer and start the check.
A window about
[another computer](#another-computer) uses the SSH connection that you ask for. An
[AI assistant](#ai-assistants) that you connect yourself sends what it reads to the
company behind it.

## Install

**macOS and Linux**, with [Homebrew](https://brew.sh):

```sh
brew install bariiss/bytewatch/bytewatch
```

Then run `bytewatch`.

**Debian, Ubuntu, Linux Mint** and others with `.deb` packages. For ARM computers, write
`arm64` instead of `amd64`:

```sh
curl -LO https://github.com/bariiss/bytewatch/releases/latest/download/bytewatch_amd64.deb
sudo apt install ./bytewatch_amd64.deb
```

**Fedora, openSUSE, RHEL** and others with `.rpm` packages. For ARM computers, write
`aarch64` instead of `x86_64`:

```sh
sudo dnf install https://github.com/bariiss/bytewatch/releases/latest/download/bytewatch.x86_64.rpm
```

The packages do not update themselves: repeat the command for a new version. They work
on Debian 10, Ubuntu 20.04, RHEL 8 and newer. Afterwards, [allow Bytewatch to see all
traffic](#what-each-system-allows).

**Windows**: download the `.zip` from the
[latest release](https://github.com/bariiss/bytewatch/releases/latest), unpack
it and open `bytewatch.exe`. Take `x86_64` for Intel and AMD processors and `aarch64`
for ARM, such as Snapdragon. Keep `bytewatch.com` next to it: it is the same
program for the terminal.

**From source**, with Rust 1.101 or newer:

```sh
cargo install --git https://github.com/bariiss/bytewatch
```

## Use

| Action | Result |
| --- | --- |
| Click an app | Show its chart and connections; press `Esc` to go back |
| Click a connection | Open [Network Inspector](#network-inspector). Press `Esc` to return to the same list |
| Click the number next to an app | List the ways it was started, each with its own numbers |
| Click a column title | Sort by it; click again to reverse |
| `Tab` | Switch between **Traffic**, **Quality** and **Ports** |
| Start typing | Search; `Enter` opens the first result, `Esc` clears |
| `↑` `↓`, then `Enter` | Choose a row and open it; `→` and `←` list the ways an app was started |
| Right click, or the menu key (`Ctrl+Enter` on a Mac) | Copy the address, site, name or path of a row, or show the program in its folder |
| `Cmd+C` (`Ctrl+C`) | Copy the name or address of the chosen row |
| Point at the chart | See speeds, available TCP latency and the three busiest apps in that sample |
| Drag across the main Apps traffic chart | Zoom and rank apps over the selection. Click the chart again, press Space or Esc to resume |
| Right-click a local app → Pin | Keep it above other apps when sorting |
| Cmd+K (Ctrl+K) | Open the commands menu. Use arrows and Enter to choose a view, show events or toggle active apps |
| `Space` | Pause the display (measuring continues) |
| Click the gear, or `Cmd+,` (`Ctrl+,`) | Open the [settings](#settings) |
| Click the small window button, or `Cmd+T` (`Ctrl+T`) | Switch to the [small window](#small-window) and back |
| Click **i** | Show the version and a link to this page |

Closing the window keeps the speed in the menu bar, the notification area or the
panel. Choose **Quit** there to stop Bytewatch, or let the settings quit it with the
window.

On Linux, the icon appears in KDE Plasma, Xfce, Cinnamon and other desktops that support
StatusNotifierItem. GNOME needs the extension
[AppIndicator](https://extensions.gnome.org/extension/615/appindicator-support/), which
Ubuntu already has. Where there is no icon, closing the window quits Bytewatch.

In the live lists, moving the pointer over a row holds the order while
the numbers update. Move off the list to resume ranking by current traffic.
If a row disappears, move to another row before selecting its replacement.

### Investigate a spike

The chart covers 1, 2, 5 or 10 minutes. In the main Apps view the tooltip
ranks programs by combined download and upload speed over the point shown.
Samples may be averaged to fit the chart. Drag in either direction to
freeze that interval. Speeds become interval averages, and the totals
column shows bytes in the selection. Partial samples are proportional.
Background measurement continues. With [Time Travel](#time-travel) enabled,
opening an app here shows its saved connections for the selected minutes.
Otherwise the app view shows live connections and session totals.
Back or Esc restores the selected interval and your place in the list. Choose **Return to live** to end the selection.

Point at the large speeds to compare the interface totals with the usage
attributed to apps. The card also shows unattributed bytes when available.

Under a connection, the strip marks seconds with observed traffic in the
last minute, newest on the right. A five-second measurement marks only
the second it arrived. The macOS menu bar also shows the last minute next
to the speeds, with upload above download.

Open **Settings → Timeline** for the latest 200 alerts and changes in
measurement status in this window, including dismissed notifications.
Filter by day or type, or click a dot on the live traffic chart to see
what happened there. App links require a live app in the current session.
With detailed recording enabled, use **Time Travel** on an event to open
its minute and app when known. Replay pauses there, including in gaps.
Back restores the timeline. In-app alerts and macOS notifications can
also open the recorded minute. Stale notifications open the timeline.
The log stays in memory by default. Under **Timeline** you can save up to
200 new local events between sessions. These messages may include app names.
Clearing the log also dismisses pending alerts and resets outage totals.
Turning off event storage clears the log and totals after confirmation.
This version can read older logs. After it saves categories, version 0.12
can no longer read that file.

Under **Settings → History**, choose 1, 7 or 30 days to start keeping
usage summaries locally. The report shows hourly activity for each day
and totals per app. From an app's detail view, use Cmd+K or Ctrl+K and
choose History for that program. Select an hour to see its apps, sort by
upload, save a new file or copy CSV and JSON to the clipboard. Comparisons
cover the same hours in each period and appear when
there is enough recorded history. See [storage and export](docs/history.md).

Daily and weekly cards show up to three leading apps, busiest hour,
coverage and observed downtime. With Time Travel on, refresh to include
recorded countries, networks, routes and distinct minutes with VPN traffic.
This cannot measure how long a tunnel stayed connected. Background
estimates cover the current session. Comparisons use
matching recorded hours. The current partial hour is excluded from comparisons.

### Traffic insights

Click **Traffic insights** in the Traffic footer, use the commands menu, or
open Settings. The report runs locally. It shows two session coverage ratios:
bytes with an app divided by observed bytes, then bytes with a peer IP divided
by app bytes. Observed bytes use the higher of the physical interface and
app counters for each reading, including any unmatched system traffic.
A VPN can count a transfer on two paths. These ratios describe measurement
coverage, not unique bytes on the wire. Hover over the speeds for a shortcut
to the ratios. Opening live connections from a chart selection marks the
scope as **Live · Session total**.

Physical interface totals, app totals and the VPN-tagged subset of app
traffic overlap. After ten continuous minutes the Apps footer flags uploads
of at least 5 MB in the last five minutes and at least twice the previous
five. Below a 100 KB baseline it shows the increase in bytes. The named
app had the largest positive change. The bars show current shares.
Neither establishes causation.

Open an app first to see its leading countries and networks by retained
bytes and recent ASNs with their earliest retained observations. The
report combines launchers by app name. With summary history enabled it
also shows an average over recorded prior days and a comparison with
yesterday over matching completed hours when available. On macOS the
background estimate counts bytes for observed process trees that did not
include the last sampled foreground PID. Rapid app switching and helper
processes can affect this estimate. These extra counters stay in memory.
The report is unavailable in privacy mode, during screen sharing and on
remote monitors.

### Time Travel

Open **Settings → Time Travel** or the commands menu. Detailed recording
starts off. Choose **1**, **7** or **30** days of local storage independently
of summary history. Select a date, hour, minute and app to review the observed
addresses, ports, protocols, country estimates, routes, byte totals and
available TCP measurements. Refresh to include new readings. Graph selections
round outwards to whole local minutes and combine launchers with the same
app name. A missing interval stays empty.

These records are sensitive. They include application names and IP addresses
in private, unencrypted local files named `travel-YYYY-MM-DD-HH.tsv`.
Bytewatch omits DNS names and program paths. It keeps up to 2,048 aggregate
connection rows per hour. When these fill up, older connections become
minute summaries of downloads and uploads per app. Up to 512 such summaries
are stored per hour. Additional traffic is grouped by minute as **Other
traffic**, excluded from app filters. Summaries have no endpoint details.
With an app selected, only minutes with recorded traffic for that app are
selectable. Existing files remain readable. Earlier gaps cannot be recovered.
The report marks incomplete coverage. A crash can lose the current minute.
Privacy mode pauses recording
and hides the report. Remote windows do not record these details.
Reducing retention, clearing records and turning recording off require
confirmation. Turning it off deletes its files. Clearing leaves recording on.

**Replay** opens a map of the selected local hour and app from Time Travel.
Drag the minute bar to inspect all 60 slots. Playback shows gaps between
recorded minutes. Arrows skip to a minute with details. Done restores
the report. Summaries without connection detail are excluded and partial
coverage is marked. Replay never enables recording or runs a trace.

### Network Doctor

Open **Settings → Network Doctor** or use the commands menu. See the
current diagnosis, measured paths, last speed test and observed uptime
together. Open Quality, My IP or Timeline for details. An estimated
score requires at least three signals from the last minute, including
external TCP latency. The measured count appears next to the score and
in copied reports. Wi-Fi counts only for Wi-Fi traffic. A gateway that
ignores every ping does not count as a conclusive loss measurement.
High scores with partial coverage use the accent color instead of green.
The report shows deductions for high latency,
variation, retransmissions and available diagnostics. Missing measurements
are omitted, so even a full score covers only the observed traffic.
The 24-hour chart groups this session's readings into 30-minute bars.
Compare observed VPN, direct, Wi-Fi, mobile and wired paths. These can
carry different applications and destinations.

**Test connection** explicitly measures gateway response and DNS resolution.
[Outage monitoring](#outage-monitoring) is optional. Opening the page does
not run either test. **Copy anonymous report** puts a short set of numeric
measurements and check results on the clipboard. It omits addresses, names,
identifiers and timestamps. Privacy mode clears the session chart.

### My IP

Choose **My IP** from the Traffic view, **Settings** or the commands menu
(`Cmd+K` or `Ctrl+K`). The shortcut next to the speeds appears when there is
room and no data limit is shown. This feature is available in local windows only.

Click **Check my IP** or press Enter to check IPv4 and IPv6 independently.
Bytewatch uses the system's `curl` to contact `api.ipify.org` and
`api6.ipify.org` over HTTPS. Each shows the public address the service sees,
which may belong to your VPN, proxy or provider. The local address comes from
the same connection. Country and network estimates use the built-in database.
You can copy either address. A failed check can mean that this network lacks
IPv6, the service is unreachable or `curl` is unavailable.

Use **Refresh** after switching networks. Each address is compared with its
last successful check in this window. A change appears beside that protocol.
**Refresh IP on network change** is off by default. When enabled, Bytewatch
checks the local route about once a minute and contacts ipify.org if the
interface or IPv4 gateway changes. It skips the first observation and
doesn't make requests in privacy mode or in remote windows. Changing VPN
servers without a route change may require a manual refresh. The timeline
records a change without either address. Results and check times stay in
memory for this window, including when you leave the page. They are
never written to usage history. The network section lists the default
interface, gateway, DNS servers and Wi-Fi signal when available.

**Test connection** looks up example.com through the system resolver and
sends three pings to the default IPv4 gateway. A cached DNS result can be
fast. The latency and loss readings describe the path to the gateway only.
A gateway may ignore pings even while internet access works.

The separate **Speed test** contacts speed.cloudflare.com only on request.
It downloads 4 MB and uploads 1 MB of zeros. Allow up to 5.1 MB plus protocol
overhead, including latency probes. The result describes this short transfer
to Cloudflare. Loaded latency is shown only when probes overlap the transfer.
You can cancel the test, or close the report to stop it.

### Outage monitoring

In **Settings → Timeline**, turn on **Monitor internet outages** to check
TCP port 443 on Cloudflare (1.1.1.1) about every 30 seconds and Google
(8.8.8.8) if the first check fails. These services can see your public IP.
No application data is sent. A separate system DNS lookup for example.com
can be cached. Privacy mode pauses monitoring. Remote windows never run it.

When both TCP checks fail, the timeline marks a possible outage and includes
any recent signs of congestion or packet loss. The next success shows the
approximate duration. Filtering, a captive portal or IPv6-only access can
mislead these tests. Brief interruptions between checks can go unnoticed.
A slow DNS lookup (at least 500 ms) or failed lookup has a separate entry.
The next lookup under 500 ms shows how long the DNS problem lasted.
About once a minute the default IPv4 interface name can suggest a switch
to or from a VPN. This can miss split tunnels and custom interface names.

Daily uptime and total downtime cover the last seven measured local days.
Each check describes the interval until the following check.
Gaps over 45 seconds, clock jumps and pauses are excluded. Durations use
hours, minutes and seconds. With **Save events locally** enabled, Bytewatch
also saves the date and total observed and offline seconds for each day
in `outages.txt`. Only intervals measured after opt-in are saved. After a
restart, timing begins with the first new check. Clearing the timeline or
turning off event storage deletes the saved totals.

### In the terminal

`bytewatch top` shows the same numbers in the terminal, for example on a server without a
desktop:

```text
 Bytewatch                                                      75.8 MB since the start
 Download 3.32 MB/s                         Upload 173 KB/s
                          ▂▅▇▆▃                                       ▁▁▂▁▃
                        ▃▇█████▆▄▁                                   ▅█████▇▅▃
                       ▆██████████▇▅▃                              ▃▆██████████▆▄▂

 App                                 Download ▼      Upload       Total  Countries
 node via my-api container            3.13 MB/s    120 KB/s     34.7 MB  US DE
 postgres via db container            7.64 KB/s   11.9 KB/s     43.8 KB
 curl via install.sh, sshd                    -           -     29.0 MB  US CA GB
 1 Apps   2 Countries   3 Networks   Enter connections   s sort: download   p pause   q quit
```

The arrow keys choose an app and `Enter` shows its connections. Set `NO_COLOR=1` to turn off
the colors. `bytewatch --text` prints a plain list every second instead, for scripts.

### Another computer

![The window with the traffic of a server; its name is in the upper right corner (sample data)](docs/remote.png)

```sh
bytewatch --host server1
```

This opens the traffic of `server1` in a window on your desktop, with its apps, connections,
quality and open ports. The name can be anything that you would give to `ssh`, such as
`me@10.0.0.7` or a name from your SSH configuration.

- Bytewatch must be installed on both computers, in version 0.10 or newer. The other one can
  run Linux or macOS, and needs no desktop.
- It starts `bytewatch --stream` there through the `ssh` program of your system, with your
  keys and settings. No port is opened, and nothing keeps running there after you close the
  window.
- What the window can show depends on [the rights](#what-each-system-allows) that Bytewatch
  has on the other computer.
- When the connection breaks, the last numbers stay and Bytewatch tries again. It cannot ask
  for a password then, so use a key or an SSH agent.
- The data limit, alerts and assistants are always about your own computer. The window about
  the other one leaves them out, and has settings of its own.

Open as many of these windows as you like, also next to the normal one.
After an interruption, the footer shows when the last sample arrived.
The graph leaves a gap on reconnection. For several servers together,
try [`bytewatch fleet server1 server2`](docs/fleet.md) and press Enter
to inspect a host in its own window.

### Containers

On a Linux node, [`bytewatch workloads`](docs/workloads.md) groups traffic
by container, pod or namespace and lists peers. Use `--dot` to export a
Graphviz map of observed connections.

On Linux, Bytewatch names the container that an app runs in: `node via my-api container`.
This works with Docker, Podman, LXC and containers that Kubernetes starts, where it shows
the name of the pod. It needs all three rights [described below](#what-each-system-allows).

Containers mostly have a network of their own, so Bytewatch also watches the bridges that
lead to them. It only counts what leaves the computer, not what containers send to each
other, and shows no latency for them. The traffic of Podman without root belongs to
`pasta` or `slirp4netns`, the programs that carry it. On macOS and Windows, containers run
in a virtual machine, whose traffic belongs to the program that runs it.

On macOS, **Pinned apps first** prioritizes active pinned apps in the
menu without reordering items under the pointer while it is open. The VPN
line can show an observed interface or gateway change for one minute.

### Small window

Choose Home, Work, VPN or Hotspot under the small window settings. Home
keeps your existing choices. Each profile remembers the row count, apps,
order and split rates. Switching is manual by default. In a local window,
turn on **Switch profiles automatically** to use the first matching rule.

1. **VPN** when an app recently sent or received traffic over a VPN.
2. An explicit **Profile for this network** assignment.
3. **Hotspot** on a metered connection or with recent mobile traffic.
4. **Work** when the system reports an active external display.

An unrecognized Wi-Fi network keeps the current profile. Assign a profile
in the automatic switching settings or choose **Off** there to remove it.
Manual profile selection turns off automatic switching. Network matching
uses a local fingerprint of the IPv4 gateway address and its cached hardware
address. No Wi-Fi names are read. A shared gateway can match more than one
network. Missing neighbor information prevents a match. A change may take
about 15 seconds to detect. Privacy mode pauses matching.

Switching waits while you choose apps or drag the resize grip. An open
small window keeps its height until you resize it or switch back to the
full window. Next time you open it, the selected profile's saved size applies.

<img src="docs/small.png" alt="The small window: speed, a chart and the three busiest apps (sample data)" width="290">

The small window stays on top and starts with the three busiest apps. Drag the
bottom edge to show 1–20 rows while keeping the width fixed. Drag anywhere
else on the body to move the window. The header and app rows use the latest
sample, just like the menu bar. The menu bar shows upload above download.
The small window shows download on the left and upload on the right.

Click the gear in the small window for the compact picker. **Settings → Choose apps**
opens the same controls inside the main window and keeps its size and position.
Type to search, drag the handles to reorder your selection, and use ↓↑
to show downloads and uploads separately. The counter shows how many of
the 20 slots are in use.

<img src="docs/choose-apps.png" alt="The compact app picker with five ordered apps, search and separate speed controls" width="290">

Scroll the compact list and click apps to keep them in the order you select
them, even while idle. Switch back to **Busiest** without losing your selection.
In **Selected**, choose at least one app to enable the checkmark and Enter.
Esc returns to the previous view, using **Busiest** if the selection is empty.
Drag the bottom edge in either view to change the height. If your selection
exceeds the available rows, scroll or use ↑ and ↓ to see the rest.
From the traffic display, the expand button, `Enter` or `Cmd+T` (`Ctrl+T`)
lead back to the full window.
Bytewatch remembers the height and selection.

**Pin selected apps in Busiest** keeps your selection first, then fills
the remaining rows with active apps. Hover over a row for both rates and its
session totals by direction. In Selected or the pinned part of Busiest,
drag a dotted handle onto another selected row to reorder it. Esc cancels.
**Show speeds only** reduces the window to 290 × 38 points
at normal text size. The gear still opens the full picker. The optional
gateway indicator uses the last manual connection test and its time.

On macOS, choose 50, 60, 70, 85 or 100 percent opacity and optionally snap,
expand on hover or auto-hide at a screen edge. Point at the remaining handle
to reveal the window. Positions are remembered per display.
Menu bar speeds, chart, TCP latency, quality bars and VPN traffic can be
switched independently on macOS. A dash in the VPN position means no VPN
traffic was observed. The menu keeps app rows in place while open.

### Search

Just type, or press `Cmd+F` (`Ctrl+F` on Windows and Linux). Several words
narrow the result, and accents do not matter. You can search for:

- an app or what started it: `npm`, `terminal`
- a site: `github.com`
- a network by name or number: `cloudflare`, `AS13335`
- a country by name or code: `germany`, `de`
- an address or port: `192.168`, `443`
- the way to the network: `vpn`, `wi-fi`, `cable`

In Apps and Connections you can combine field filters. For example:

- `app:Chrome country:US`
- `protocol:udp upload:>1MB`
- `asn:13335 route:vpn port:443`
- `status:unknown`, `status:known`, `status:local` or `status:active`

All peer conditions must match the same connection. Upload and download
compare per-connection byte totals using decimal units. The app overview
still shows the app's own totals. On the live traffic map, conditions apply
to each sample. A mixed row without peer addresses cannot match a UDP-only
query. Use `status:unknown` to inspect its UDP share.

To save a search, open **Traffic insights** with a query active and choose
**Save**. Up to 12 queries are stored locally in plain text in settings.
They may contain IP addresses or app names. Use **Saved filters** in the
same report to restore or delete them.

### Countries and networks

![A world map of the countries traffic goes to, and the list of countries with their share (sample data)](docs/countries.png)

Click **Countries** or **Networks** above the list to see where the traffic of all apps
went since Bytewatch started. In **Countries**, the Chart / Map switch at the top of the
chart opens a world map: countries with traffic are shaded, and a circle at each one
shows its share. The chart is shown first, and the switch keeps its choice while Bytewatch
runs.

- Choose **↓** for downloads, **↑** for uploads or **All** for both. Circles and
  shares on the map follow that choice. The list keeps both directions.
- Double-click a country to zoom in on it. The **+** and **−** buttons and keys
  zoom between 1× and 8×. Scrolling on the map or pinching on a Mac trackpad
  zooms around the pointer. Drag to pan. Click the zoom level or press **0** to
  see the whole world again. While typing in search, the keys enter text.
- Point at a country with traffic to see its download and upload totals. The
  line below the map shows the share and total for the selected direction.
  Click a country, circle, label or row to see the apps behind it.

To see just one program, open its connections in **Traffic** and choose
**Map** above the chart. This map sums the connections still retained for
that program. Pick a country to see just its connections, or choose **Chart**
to restore your previous search. Clicking a country or network filters by
its identity. Typing in the search box switches back to word matching.

Your local network has a row of its own. Known public IPs with missing
country or ASN data have separate rows in Countries and Networks.
**Unknown address** is reserved for missing peer information.

In an app's connections, **Unknown address** groups bytes for which the system
did not report a usable peer. If only the port is missing, macOS still shows
the IP. Open the unknown row to see how much of the
total macOS identified as UDP. A UDP socket can exchange data with several
addresses without a fixed peer. Bytewatch keeps those bytes in the app total
without guessing a destination. It can reuse a TCP peer reported earlier for
the same socket. This requires no packet capture or administrator access.

### Traffic map and route checks

In **Countries → Map** and **Traffic map**, destination circles show the
share of traffic attributed to each country. When the origin is unknown,
only the destinations appear. There are two ways to draw lines from a
single origin.

- Choose **Pick origin**, zoom in and click the map. The pin marks your
  chosen starting point. It stays in memory on this device for this session
  and takes precedence over IP estimates. **Remove pin** restores the IP
  estimate if one is available. Privacy mode and screen sharing clear the pin.
- Choose **Check my IP** to use the [My IP](#my-ip) service with your consent.
  The marker represents the estimated exit country, which may belong to a
  VPN or proxy. The lookup provides no city coordinates. Stale or conflicting
  country estimates leave the origin blank.

Use **Paths** on the country map to toggle the lines. Their width reflects
the selected direction's share. The destination percentages describe the
remote endpoints regardless of the chosen origin.

Switching tabs keeps each view’s search, ordering and position for this session.
Buttons and rows activate when you release the mouse on the original target.
Move off the control before releasing to cancel. Dragging still starts on press.
A brief fade softens screen changes. It stops when the new screen is in place
and skips the small window, privacy mode, screen sharing and very large windows.
Bytewatch respects reduced motion on macOS and Windows.
Select a country on the map, then an app. Use the back button or Esc to return
one level at a time, including the map’s zoom and traffic direction.

Open **Traffic map** from the map or the commands menu. A new log starts
when you open it by default. Enable **Keep the last minute in memory**
under Traffic insights to include up to 400 recent samples while the map
is closed. This optional buffer holds IPs and app names in memory only.
Clear, privacy mode and screen sharing discard it. On macOS the fullscreen
button toggles native fullscreen. Each row shows transferred bytes, a time,
app, interface type and peer where available. Search the log, click a country
to filter, or press Space to pause. Scrolling down freezes the list.
The live view keeps up to 400 rows from the last 60 seconds in memory.
A plus sign indicates limited coverage. Pausing or inspecting a peer freezes
that snapshot. Hiding the window discards the visible log. Reopening
restores the map with the optional buffer or an empty log.
**Done** closes the map. Privacy mode, screen sharing
and remote windows disable the log.

The footer shows the time range of retained, matching samples. Switch
between samples, apps and networks with the left footer control. Expand
the map with the right control. Blue dots travel toward the origin for
downloads and orange dots travel outward for uploads. They indicate
activity at the last sample, not individual packets. Animation needs a
known or manually chosen origin and stops when paused or idle. It respects
reduced motion and battery saver and skips surfaces over 3 million pixels.
Turn it off under **Traffic insights**.

Selecting a country groups the retained samples by app. Expand an app to
see traffic per IP, combining repeated samples and different ports for the
same address. The totals cover only the current filters and retained log.
Clear the country filter to return to individual samples.

Select a public IP to review its network, ports, first and last sample times
and byte counts in a card. On wide windows it opens beside the map so you
can switch peers without closing it. This uses local data. Repeating a trace
compares responding hops and ASNs for the same IP. The map remembers up
to 16 targets until cleared or closed. Choose **Trace route** to
send up to 24 ICMP echo requests, one per hop
limit, with a 900 ms reply timeout each. Cancel or leave the page to stop
after the current request. Bytewatch uses datagram sockets on macOS and Linux
and IP Helper on Windows. No external command, DNS lookup, additional
package or privilege prompt is involved. OS policy may block ICMP.

The blue ring marks the estimated destination. Orange segments connect
consecutive responses with known countries. The ASN summary lists networks
associated with responding hops and combines consecutive repeats. An
ellipsis marks missing replies or an unknown ASN. This is a sample of
observed routers and cannot establish a complete BGP path.
Times measure a round trip from this computer. One missing reply cannot
establish packet loss. VPNs, load balancing and anycast can change the
path or the apparent country. The app's existing connection may use a
different route.

**Subsea cables** adds a separate turquoise reference layer from
[EMODnet Human Activities](https://emodnet.ec.europa.eu/geonetwork/srv/api/records/39ebe289-410b-4a5d-88a4-51bfcde538de).
Coverage is regional. A trace cannot establish which physical cable carried
traffic. For additional coverage, put a local WGS84 GeoJSON FeatureCollection
named `fiber.geojson` in the Bytewatch settings directory and toggle the
layer on. Use LineString or MultiLineString coordinates in longitude,
latitude order, at most 2 MiB and 60,000 segments. The app reads no remote
URLs. A warning beside the filename indicates a rejected file.

### Network Inspector

Click a connection under an app or select it with the arrow keys and press
`Enter`. Right-click still offers the copy menu. The inspector follows the
selected address, port and protocol as rows move. It combines traffic to that
endpoint within the selected app or startup path. Speeds are for the last
sample. Totals cover the time Bytewatch has retained the connection.

If the open connection is evicted, the inspector keeps its last measured
totals until you leave the page. It marks the record as no longer tracked
and hides its rates. First and last seen are the times this window received samples with traffic,
including when watching another computer. They do not indicate when a socket
opened or closed. Resetting totals or dropping an idle entry clears its times.

Network, AS number and country are estimates from the bundled IP database.
The route is the last one reported for this endpoint. A missing route says
nothing about VPN use. Site names come from information already available to
Bytewatch. Opening the inspector sends no requests. Privacy mode hides endpoint
details.

### Site names

An address says little, so Bytewatch shows the name of the site above it when it
knows one:

- On **Windows** and **Linux** it sees the answers of the DNS server that your
  apps receive anyway. This needs the rights described below. Names that an app
  looked up earlier, or over an encrypted connection of its own, are missing.
- **macOS** does not offer this. There, and for the missing names, you can turn on
  **Look up site names**. Bytewatch then asks your DNS server which name belongs
  to an address. That tells the server which addresses you are connected to, so it
  is off by default. A name only counts if it leads back to the same address.

Many sites share the servers of a large provider, so a name can be that of the
provider.

### Who made a program

Click an app to read who made it, next to its name:

- **macOS and Windows**: who signed it, such as *Signed by Mozilla Corporation*. Bytewatch
  asks the system to check the signature, without using the network.
- **Linux**: the package it is from, such as *From the package curl*. This works with dpkg,
  RPM, pacman, apk, Snap and Nix.

An app gets a gray **?** on its icon when it is not signed or not from a package, and a red **!**
when it was changed after it was signed. Neither means that the app is dangerous: your own
programs and most tools from Homebrew are not signed either. It means that nobody confirms
where the program comes from. Point at the row to read the reason at the bottom. When Bytewatch cannot find out, it shows nothing.

### Connections without encryption

**Likely unencrypted** marks external TCP connections to ports 23, 80
and 1883. Search for that phrase to find matching apps. This is an estimate
based on the port. Bytewatch does not inspect payloads or verify encryption.

### VPN, Wi-Fi or cable

Click an app to see which way each of its connections takes. While a VPN is in
use, the list of apps shows it too:

![Labels behind the apps: Safari uses the VPN and Wi-Fi, all others only Wi-Fi (sample data)](docs/vpn.png)

An app with a **VPN** label sends its traffic through the VPN. **Wi-Fi**, **Cable** or
**Mobile data** means that it reaches the internet directly, around the VPN. That can
be intended: many company VPNs only carry the traffic to the company. An app that
does both has two labels. Your local network never counts as going around the VPN.

When the way is not clear, Bytewatch shows none instead of guessing. This happens with
bridges, virtual machines and some connections that are dialed, and on Windows with
VPN programs whose network adapter does not say what it is.

### Open ports

Where the operating system supplies a process ID, you can see it beside
the app and search for it in the Ports view.

![The Ports view: each program with its port and who can reach it (sample data)](docs/ports.png)

A program that waits for connections keeps a port open. **Your network** means that it
accepts connections from other devices, **This computer** that only programs on this
computer can connect. Click a program to see its traffic.

Bytewatch reads this from the system and does not try the ports. A firewall may still
block one that is listed as open to your network. The list covers TCP. macOS does not
show the ports of most system services, such as printing or file sharing, to other
programs, so they are missing there.

### Data limit

The forecast uses live samples from the current period. It needs an hour
of observations for a daily limit, or 24 hours for other periods. Editing
the balance or changing which networks count restarts the estimate. Long
gaps still count toward usage but are excluded from the observed rate.

Turn on **Watch a data limit** in the settings, for example for a mobile
connection. Enter the limit, the day on which it starts again, and what you have
used so far. The window then shows how much is used and by which app. At 80% and
100% the bar changes its color. The macOS menu bar then shows the percentage, and
Windows shows a message.

The limit counts everything except your local network. What was used while
Bytewatch was closed is added when it starts again, from the counters of the
operating system. Those do not tell apps apart, and after a restart of the
computer they begin at zero, so let Bytewatch open at login for exact numbers.

**Count on: Metered only** pauses the limit on networks where data costs nothing, for
example at home. Your system decides which networks are metered:

- **macOS**: the hotspot of an iPhone or iPad, and every network with **Low Data Mode**
  turned on in the Wi-Fi settings
- **Windows**: mobile data, and every network marked as a **metered connection**
- **Linux**: what NetworkManager says. It recognizes the hotspots of many phones, and you
  can set it for each network

What was used while Bytewatch was closed does not count then, because nobody knows on
which network that was.

### Alerts

**Traffic spikes and outages** is off by default. It reports an upload
spike with an identifiable leading increase, with a ten-minute cooldown.
On macOS it also reports 100 MB of estimated background uploads by an app.
With outage monitoring enabled, three possible outages within an hour or
observed direct traffic after leaving a VPN route can trigger an alert.
These use existing measurements and never start extra probes.

Right-click an app and choose **Transfer alert** to watch downloads, uploads
or both over a rolling window of 1–60 minutes. For example, set uploads to
100 MB in 5 minutes. The alert fires when usage rises above the threshold,
at most once per window. Edit or disable the rule under **Settings → Alerts**.
Each app has one saved rule. Its rolling counters restart with the app monitor
or when the rule changes.

Right-click an app to mute its alerts. Optional quiet hours run from
22:00 to 07:00 local time. You can also silence alerts during detected
calls. Repeated messages for the same app and rule share a notification
for one minute. The timeline keeps the individual events.

All alerts are off until you turn them on in the settings. Bytewatch can tell you
when

- **a new app uses the internet.** For a day it learns app names and fingerprints
  of available executable paths. Later a new path can also trigger an alert.
  A replacement at the same path can go unnoticed.
- **an app behaves unusually.** It learns typical upload volumes, active hours
  and destination networks. It also notices a previously restricted port
  listening on all interfaces. See [thresholds and local data](docs/behavior.md).
- **an app uploads for 10 minutes**, at least 3 MB each minute. Calls do not count,
  because they receive about as much as they send.
- **an app uses a lot within an hour**: 500 MB, 1, 2 or 5 GB.
- **an app opens a port to your network.** What is open when you turn this on counts as
  known. After that, each app and port is reported once. Ports from 32768 count as one,
  because systems hand them out by chance.
- **a call may stutter**, and because of what: *Your call in Teams may stutter. Photos fills
  your upload.* It says so after 5 seconds of trouble, and again after 10 minutes at the
  earliest.
- **an app reaches a new country.** On the first three days that you use an app, Bytewatch
  only learns its countries. After that, it reports each new one that gets at least 10 KB.
  Apps that talk to eight countries or more, such as browsers, do not count.
- **an app goes around your VPN.** While a VPN is in use, click the app in the list, then
  **Alert outside the VPN**. Bytewatch also tells you when the VPN breaks down and the app
  goes on without it. It only warns: the first data has already left by then. Your local
  network never counts.
- **an app reaches its daily limit.** Click the app in the list, then **Set a daily
  limit**. The limit only warns; nothing is blocked.

Alerts appear in the window and as a notification of the system. macOS asks for
your permission first. Your local network never counts. The names of the known apps,
their ports and countries, path fingerprints, optional behavior profiles
and daily usage for apps with a limit stay in a local file while alerts need them.

### Settings

Press Cmd+F or Ctrl+F in Settings to search labels and descriptions.
Enter opens the first match. Escape clears the search.
Use the sidebar to jump to a section. Report shortcuts stay visible while
you scroll. Shortening or disabling history asks for confirmation before
discarding records. If a setting cannot be saved, retry from the warning.

Press **Cmd+P** (**Ctrl+P** on Windows and Linux) to cover the focused
Bytewatch window during screen sharing. It shows aggregate rates and hides
app names in the status menu. The same shortcut restores the view. Use it
on each window you share. New notifications from that window are silenced.
Measurement, saved preferences and enabled recording continue.

Under **Measurement**, enable **Use 5 s updates on battery** to temporarily
use five-second measurements on battery power. The selected interval
returns on external power. Power status is checked about every 30 seconds.

Privacy mode hides addresses and network details on screen and in new
notifications. It leaves measurement and previously saved data intact.
With privacy mode off, the commands menu also opens the
[process tree](docs/processes.md), [SSH hosts](docs/fleet.md)
and, on Linux, [container and Kubernetes traffic](docs/workloads.md).

On macOS, open the [menu bar panel](docs/menu-bar.md) for a one-minute traffic graph,
connection quality and the busiest apps. While the menu is open, rates
update in place. Reopen it to refresh the app ranking. Choose the sections to display
in Settings. The IP shortcut copies only recent results. Opening the
menu does not start an IP lookup. See [performance measurements](docs/performance.md).

![The settings, with the list of languages open (sample data)](docs/settings.png)

- **Language**: English, Chinese, Hindi, Spanish, Arabic, French, Bengali,
  Portuguese, Russian, Indonesian, Urdu, German, Japanese, Marathi, Vietnamese and
  Turkish. Bytewatch starts in the language of your system.
- **Appearance** and **text size**
- **Open at login** starts Bytewatch in the background when you sign in.
  **Start in the background** also hides the window on a normal launch.
  Use the Bytewatch menu bar or tray icon to open it. **When the window is closed**
  controls whether monitoring continues after you close the window.
- **Update every** 0.5, 1, 2 or 5 seconds. Longer intervals use less power.
- **Chart shows** 1, 2, 5 or 10 minutes
- **Speed** in bytes (MB/s) or bits (Mbps) per second
- **AI assistants**: whether they may [ask the app](#ai-assistants)

The translations have not been checked by native speakers yet. Corrections are
welcome: each language is one file in [`src/i18n`](src/i18n).

Settings, the use of the data limit and what the alerts remember are text files in
`~/Library/Application Support/Bytewatch`, `%APPDATA%\Bytewatch` or
`~/.config/bytewatch`.

### New versions

Open **About Bytewatch → Check for new versions** for a one-time check.
It leaves your preferences alone. **Settings → General → Tell me about new
versions** enables daily checks. A new stable release shows an in-app
notice. Click it for details, or dismiss it for that version. The About
panel remains available. Checks contact GitHub, which sees your IP address.
They send no usage history or app names. Remote windows never check.

On supported Homebrew installations, choose **Update with Homebrew** for
a manual upgrade. If you also want unattended updates, turn on **Install
updates automatically** under the daily check setting. Both settings start
off. Enabling notifications alone does not authorize installation. Automatic
installation requires a fresh release check on an unmetered connection.
A cached announcement cannot trigger an automatic installation.

Bytewatch refreshes Homebrew metadata, checks the official tap, stable
version, package location and pin status, then asks Homebrew to upgrade
only `bariiss/bytewatch/bytewatch`. Homebrew verifies the package against
the formula checksum. Bytewatch checks the active package after installation.
You choose when to quit and reopen the app. If the tap has not caught up
or an upgrade fails, retry manually in About. Other installations offer a
download link or a command to copy. Bytewatch never runs a command taken
from a release description.

### Connection quality

Run `bytewatch health 10` for a ten-second check in the terminal. The command
observes existing traffic for 1–60 seconds. It reports volume, traffic-weighted
TCP latency and variation, retransmissions when enough data was sent, and
the current diagnosis. Without measurable internet TCP traffic the result
is inconclusive. The check sends no probes.

![The Quality view: a rating, latency over time and the numbers of each app (sample data)](docs/quality.png)

The line above the chart says in one sentence why your connection is slow, or that it
is not:

> Photos fills your upload. Latency rose from 27 ms to 196 ms.

For this, Bytewatch compares each connection with its own best latency, because a
far server is slow without anything being wrong. When the latency rises while this
computer moves a lot of data, the line names the app that moves most of it. When it
rises without that, the cause is somewhere else, such as Wi-Fi or another device. A
dot next to **Quality** tells you about a problem while you look at another view.

During a call, the line is about the call: *Your call in FaceTime may stutter. Photos fills
your upload.* Bytewatch recognizes calls by their steady traffic to the
ports that Teams, Zoom, Meet, FaceTime, Webex, Slack, WhatsApp and others use for sound and
picture. It does not listen, and a call that goes another way, such as through some company
proxies, is not noticed.

The **Quality** view shows how well the connections of your apps work. The
numbers are what TCP already measures for its own use, so Bytewatch sends no
pings and adds no traffic.

| Rating | Latency | Lost and sent again |
| --- | --- | --- |
| Good | up to 100 ms | up to 1% |
| Fair | up to 300 ms | up to 5% |
| Poor | more | more |

The worse of the two decides. The loss appears after 1 MB was sent, because
a few lost packets out of a hundred can be chance. The rating leaves out your local network,
which would hide a slow internet connection. UDP, and with it HTTP/3 (QUIC), does
not report its quality. On Linux and Windows, connections that last less
than a second can be missing. Windows only measures the latency when an app sends
something, so it can be missing for a single download.

### AI assistants

Connect your AI assistant, and ask it in your own words:

> What is using my internet right now?\
> Why is my connection slow?\
> Who does this app talk to?\
> Which programs can others in my network reach?

`bytewatch mcp --setup` shows what to copy for Claude, Codex, Cursor, VS Code and others.
**Show steps** in the settings opens the same text. For Claude Code, it is one line:

```sh
claude mcp add --scope user bytewatch -- bytewatch mcp
```

The assistant starts `bytewatch mcp` itself and talks to it through the
[Model Context Protocol](https://modelcontextprotocol.io). There are six tools:

| Tool | Answers |
| --- | --- |
| `network_overview` | Speed, busiest apps, why the connection or a call is slow, data limit |
| `list_apps` | Apps with speed, totals, latency, countries and the way to the network |
| `list_app_connections` | Sites, addresses and networks that one app is connected to, and who made it |
| `list_destinations` | Countries or networks, with their share |
| `list_open_ports` | Programs that wait for connections, and who can reach them |
| `measure_usage` | What is used in the next seconds, up to a minute |

Normally, measuring begins with the first question, and needs the same
[rights](#what-each-system-allows) as the window. Turn on **Answer the questions of
assistants** in the settings, and the open Bytewatch app answers instead: with everything
since it was opened, with your data limit, and without asking for more rights.

Before you connect one, you should know:

- **What the assistant reads goes to the company behind it**, unless its model runs on your
  own computer: the names of your apps, where their programs are, the sites and addresses
  they are connected to, and open ports. Your user name is left out of the paths of programs.
- The tools only read. None of them can block, change or start anything.
- Names of apps, sites and networks come from outside, so someone could choose a name that
  reads like an order. Bytewatch tells the assistant to treat all names as data. Still, be
  careful with assistants that may run commands without asking you.
- Nothing listens on the network. The app and `bytewatch mcp` use a channel that only your
  own user can open, and only while the setting is on. The setting is off at first. It does
  not disconnect an assistant: for that, remove `bytewatch` from its list of servers.

### Measure one command

```sh
bytewatch run -- npm install
```

The command runs as usual. When it ends, Bytewatch prints what the command and
everything it started used, by program and by network, and exits with the same
exit code. The report goes to standard error, so pipes keep working. On Linux
and Windows this needs the rights described below.

Set a limit to notice when a build or a test suddenly downloads more, and write
the numbers to a file for other programs:

```sh
bytewatch run --max-download 200MB --max-upload 10MB --json usage.json -- npm ci
```

| Exit code | Meaning |
| --- | --- |
| That of the command | The command failed, or everything is fine (0) |
| 3 | The command worked, but used more than the limit |
| 4 | The command worked, but the system did not show all traffic, so the limit could not be checked |

The command always runs to its end; Bytewatch does not cut the connection. In a
container, add `--cap-add NET_RAW --cap-add SYS_PTRACE`.

To see what changed since an earlier run, give Bytewatch the JSON file of that run:

```sh
bytewatch run --compare usage.json -- npm ci
```

```text
Compared with usage.json
  Download  210 MB instead of 40.0 MB: +170 MB, 5.2 times as much
  Upload    312 KB instead of 298 KB: about the same
  New       binaries.example.com: 168 MB
```

`--markdown FILE` writes all of this as a report in Markdown.

With a complete baseline, add `--max-download-increase 10%` or
`--max-upload-increase 20%` to enforce a relative limit. Add
`--new-destinations` for newly observed site names and providers.
See [CI budgets and report fields](docs/ci.md) and the
[GitLab CI example](examples/gitlab-ci.yml). These options require Bytewatch
0.11 or newer.

### In pull requests

This repository is also a GitHub Action. It measures a command, and comments on a pull
request how that differs from the main branch:

```yaml
on:
  push:
    branches: [main]
  pull_request:

permissions:
  contents: read
  pull-requests: write # For the comment.

jobs:
  build:
    runs-on: ubuntu-latest
    steps:
      - uses: actions/checkout@v7
      - uses: bariiss/bytewatch@v0.11.0
        with:
          command: npm ci
          max-download: 200MB # Optional: fail above this.
```

It compares with the last run on the main branch, so it needs to run there once first.
Give each measurement a `name` when there are several in one repository. Pull requests from
forks may not write comments; for them, the report is only on the page of the run.
[`action.yml`](action.yml) lists all options. The action works on Linux, macOS and Windows,
and saves the numbers in the cache of your repository. Nothing is sent anywhere else.

## What each system allows

| System | Source of per-app numbers | Rights needed |
| --- | --- | --- |
| macOS 12+ | NetworkStatistics, also used by `nettop` | None, but most system services are missing |
| Windows 10+ | Kernel network events (ETW) | Administrator; Bytewatch offers to restart |
| Linux | Packet headers | `CAP_NET_RAW`, see below |
| Linux, no rights | TCP socket statistics | None, but limited |

Without the rights, and for the system services of macOS, the total speed is still
correct. On Linux, traffic that
cannot be matched to an app is listed as **Unattributed** instead of being
hidden.

To give Bytewatch full access on Linux without running it as root:

```sh
sudo setcap cap_net_raw,cap_dac_read_search,cap_sys_ptrace+ep "$(readlink -f "$(command -v bytewatch)")"
```

`cap_net_raw` reads packet headers; the other two find out which app owns a
connection when it belongs to another user. Only the measuring threads use these
rights; the window runs without them. On a shared computer, keep in mind that
everyone who can run this file can then see which apps use the network. Repeat
the command after each update.

## Good to know

- The big numbers and the "All apps" chart count everything on Ethernet, Wi-Fi
  and cellular interfaces, including protocol overhead. App numbers on macOS
  and Windows count the data itself, so they add up to slightly less.
- The country is where the network says an address is used. For large services
  that answer from many places, this can differ from the real location.
- With a VPN, the same data can appear twice in the list: once for the app and
  once for the VPN program that carries it. The total counts it once.
- Traffic between programs on the same computer is not counted.
- NetworkStatistics is not a public macOS interface. If Apple removes it,
  Bytewatch falls back to showing the total only.
- On Linux, links and folders open through `xdg-open`, and what you copied is gone when
  Bytewatch quits, unless your desktop keeps it.
- Looking for new versions uses the `curl` of your system, on Linux also `wget`.
- Linux needs X11 or XWayland and a TrueType font. For Arabic, Bengali, Chinese,
  Hindi, Japanese, Marathi and Urdu it also needs Pango, which every desktop has,
  and the build for `linux-gnu`, which Homebrew installs. The `linux-musl` build
  runs everywhere, but only shows the other languages. Set `BYTEWATCH_THEME` to
  `light` or `dark` to choose the theme.

## Development

```sh
cargo run --release                        # open the window
cargo test                                 # unit tests
cargo clippy --all-targets                 # lints
cargo run --example preview -- out.png     # draw the window to a file
cargo run --example icon -- out.png        # draw the logo
./packaging/macos/bundle.sh                # build dist/Bytewatch.app
./packaging/linux/package.sh FOLDER OUT    # make a .deb and a .rpm
./data/update.sh                           # download this month's IP data
```

```text
src/
  collect/    counters: one module per operating system
  model.rs    rates, history, sorting
  geo/        country, network and flag of an address
  quota.rs    the data limit
  alerts.rs   when to tell the user about an app
  calls.rs    which app has a call right now
  origin.rs   who made a program
  diagnosis.rs why the connection is slow
  settings.rs what the user chose
  i18n/       the texts in each language
  run/        the "run" command
  top.rs      the live screen in the terminal
  mcp/        answers for AI assistants
  remote/     the numbers of another computer, over SSH
  newest.rs   whether there is a new version
  json.rs     reads and writes JSON
  gfx/        shapes, TrueType text, PNG
  ui/         layout, input and drawing, independent of the system
  platform/   native windows: AppKit, Win32, X11; terminals, and a private channel
```

All `unsafe` code is in `collect/` and `platform/`, and every block states why
it is sound.

## License

The code is under the [MIT](LICENSE) license. The app also contains:

- [IP Geolocation by DB-IP](https://db-ip.com): the free country and ASN
  databases, under [CC BY 4.0](https://creativecommons.org/licenses/by/4.0/),
  converted to a compact format
- Flags from Wikimedia Commons through
  [country-flags](https://github.com/hampusborgos/country-flags), public domain
- Country names from the [Unicode CLDR](https://cldr.unicode.org), under the
  [Unicode License](THIRD-PARTY.txt)
- World map shapes and label points from [Natural Earth](https://www.naturalearthdata.com),
  public domain
- Subsea cable geometry from EMODnet Human Activities, [CC BY 4.0](THIRD-PARTY.txt).
  To rebuild the overlay, download the pinned archive listed in
  [the converter](data/pack-fiber.py) and run `python3 data/pack-fiber.py archive.zip`.
  The converter checks the archive's SHA-256 before reading it.
