# Watch several computers in a terminal

```sh
bytewatch fleet web-1 web-2 me@10.0.0.7
```

Give the names you use with `ssh`, including aliases from your SSH configuration.
The list keeps their order and combines identical names. Each row uses its own
SSH connection to run `bytewatch --stream` on a Linux or macOS computer with
Bytewatch 0.10 or newer. No listening service is required.

Set up SSH access first. Fleet uses batch mode, so it cannot ask you to approve
a host key or enter a password. If a host keeps retrying, check that
`ssh -o BatchMode=yes web-1 true` works and that Bytewatch is installed there.
Use `bytewatch --host web-1` separately to see login errors or respond to prompts.

| Key | Action |
| --- | --- |
| ↑ / ↓ or `k` / `j` | Select a computer |
| Page Up / Page Down | Move by a screen |
| Enter | Start a separate `bytewatch --host` window for this computer |
| `r` | Reconnect the selected computer immediately |
| `q` or Ctrl-C | Close the dashboard and its SSH connections |

The dashboard only needs a terminal. Opening a window requires a local desktop
and another SSH connection using the same batch credentials. A window has its
own session and can stay open after you leave the dashboard.

## Read a row

Download and upload use the remote computer’s interface totals over the last
measurement interval, in bytes per second. **Latency** is the traffic-weighted
round-trip time of that computer’s active internet TCP connections. It excludes
local network traffic. Fleet sends no pings. A dash means no measurement was
available. **Age** counts seconds since this terminal received the last sample.
Use a terminal at least 62 columns wide to see every column.

A row starts as **Connecting**. **Live** means the host is reporting. **Limited**
means it is reporting with incomplete visibility, for example when the remote
collector cannot identify all apps. Select the row to see the reason.

After five seconds of silence the row becomes **Stale** and its rates and latency
disappear. After 30 seconds without a sample, or when the stream ends, the row
switches to **Retrying**. Delays start at two seconds and double up to 30 seconds.
Receiving a sample resets the delay. Other rows keep updating independently.
Fleet keeps no history of these readings.

## Desktop

In a local window with privacy mode off, press Ctrl+K (Command+K on macOS)
and choose **SSH fleet**. Type one SSH alias, hostname or `user@host`, then
click **Connect**. Repeat for up to 12 hosts. Use 1–40 ASCII letters, digits,
dots, hyphens, underscores or @, with no leading hyphen. For custom ports
or IPv6 addresses, use an SSH configuration alias.

Each row shows current rates and internet TCP latency. The same batch-mode
SSH and automatic retries apply. Close a row to disconnect it. Leaving the
report or closing the window stops the remaining sessions and discards the
active list. For a full remote window, use `bytewatch --host` or the terminal dashboard.

### Favorite SSH aliases

Type a bare SSH alias such as `web-1` and click **Save alias** to keep it in
the local `settings.txt` file in plain text. You can save up to 12 aliases.
Set the user, port and authentication details in your SSH configuration.
Bytewatch excludes `user@host` from favorites and never asks for a password
in this report.

Click a favorite to fill the field, then click **Connect** to start SSH.
Opening the report or selecting an alias makes no connection. Click **×**
beside a favorite to forget it. This leaves any open connection running.
Privacy mode hides the report and favorites. Remote windows and the terminal
dashboard do not use this list.
