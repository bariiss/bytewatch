<p align="center">
  <img src="docs/icon.png" alt="Bytewatch logo: an eye made of eight bars" width="128">
</p>

<h1 align="center">Bytewatch</h1>

<p align="center">See which apps are using your network, live.</p>

![The Bytewatch window: total speed, a two-minute chart and a list of apps (sample data)](docs/screenshot.png)

- Download and upload speed right now, with a two-minute chart
- Every app sorted by download, upload or session total
- What started it: not just `curl`, but `curl via install.sh, Terminal`
- Click an app to see where it is connected: country, network (ASN) and address
- **Quality** view: latency, how much it varies and how much data was lost
- Search by app, network, country, address or port
- The current speed in the macOS menu bar or the Windows notification area
- `bytewatch run` tells you how much of the network one command used
- Runs on macOS, Linux and Windows
- **No dependencies.** The window, the text, the drawing and the measuring are
  all in this repository and talk directly to the operating system.

![The connections of one app, with flag, network and address (sample data)](docs/connections.png)

Bytewatch only counts bytes. It does not read, store or send what your apps
transfer. It makes no network connections itself: countries and networks come
from a database inside the app, so no address leaves your computer.

## Install

**macOS and Linux**, with [Homebrew](https://brew.sh):

```sh
brew install bariiss/bytewatch/bytewatch
```

Then run `bytewatch`.

**Windows**: download the `.zip` from the
[latest release](https://github.com/bariiss/bytewatch/releases/latest), unpack
it and open `bytewatch.exe`. Keep `bytewatch.com` next to it: it is the same
program for the terminal.

**From source**, with Rust 1.88 or newer:

```sh
cargo install --git https://github.com/bariiss/bytewatch
```

## Use

| Action | Result |
| --- | --- |
| Click an app | Show its chart and connections; press `Esc` to go back |
| Click a column title | Sort by it; click again to reverse |
| `Tab` | Switch between **Traffic** and **Quality** |
| Start typing | Search; `Enter` opens the first result, `Esc` clears |
| Point at the chart | Read the values for that second |
| `Space` | Pause the display (measuring continues) |
| Click **i** | Show the version and a link to this page |

On macOS and Windows, closing the window keeps the speed in the menu bar or the
notification area. Choose **Quit** there to stop Bytewatch.

`bytewatch --text` prints the same numbers to the terminal.

### Search

Just type, or press `Cmd+F` (`Ctrl+F` on Windows and Linux). Several words
narrow the result, and accents do not matter. You can search for:

- an app or what started it: `npm`, `terminal`
- a network by name or number: `cloudflare`, `AS13335`
- a country by name or code: `germany`, `de`
- an address or port: `192.168`, `443`

### Connection quality

![The Quality view: a rating, latency over time and the numbers of each app (sample data)](docs/quality.png)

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
than a second can be missing.

### Measure one command

```sh
bytewatch run -- npm install
```

The command runs as usual. When it ends, Bytewatch prints what the command and
everything it started used, by program and by network, and exits with the same
exit code. The report goes to standard error, so pipes keep working. On Linux
and Windows this needs the rights described below.

## What each system allows

| System | Source of per-app numbers | Rights needed |
| --- | --- | --- |
| macOS 12+ | NetworkStatistics, also used by `nettop` | None |
| Windows 10+ | Kernel network events (ETW) | Administrator; Bytewatch offers to restart |
| Linux | Packet headers | `CAP_NET_RAW`, see below |
| Linux, no rights | TCP socket statistics | None, but limited |

Without the rights, the total speed is still correct. On Linux, traffic that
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
- On Linux, Bytewatch has no tray icon, the search field cannot paste, and the
  link in the **i** card opens through `xdg-open`.
- Linux needs X11 or XWayland and a TrueType font. Set `BYTEWATCH_THEME` to
  `light` or `dark` to choose the theme.

## Development

```sh
cargo run --release                        # open the window
cargo test                                 # unit tests
cargo clippy --all-targets                 # lints
cargo run --example preview -- out.png     # draw the window to a file
cargo run --example icon -- out.png        # draw the logo
./packaging/macos/bundle.sh                # build dist/Bytewatch.app
./data/update.sh                           # download this month's IP data
```

```text
src/
  collect/    counters: one module per operating system
  model.rs    rates, history, sorting
  geo/        country, network and flag of an address
  run.rs      the "run" command
  gfx/        shapes, TrueType text, PNG
  ui/         layout, input and drawing, independent of the system
  platform/   native windows: AppKit, Win32, X11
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
