# Local usage history

In the local window, open **Settings → Measurement → History (days)** and
choose **1**, **7** or **30**. History starts off. Bytewatch asks for
confirmation before removing records. **Off** clears all history in memory
and on disk. Shortening retention discards older measurements. Increasing
it later cannot recover them.

Open **Settings → History** for interface totals, a daily breakdown and the
busiest apps. The 24 cells beside each date run from midnight through 23:00
in local time. Brighter cells indicate higher usage relative to the busiest
hour on the page. Select a measured hour to see its interface total and the
apps recorded in that hour. Choose **Upload** to sort by bytes sent.
Choose **History** beside an app for its chart over the selected report
period, or open History while viewing one app. A one-day chart shows hours,
and longer charts show days, with the latest measurement period on the right.
Names grouped into **Other apps** have no individual breakdown.

Comparisons use combined download and upload bytes for matching local hours.
At 14:35, for example, the cutoff for today and yesterday is 14:00. An hour
counts only if both dates have readings for it. The report and exports still
include the current hour. Reports of at least seven days also compare the
latest seven days with the preceding seven when retained. The same cutoff
applies to the last day of each week. Earlier days pair with the same weekday
one week before. Bytewatch shows a comparison once every pair of dates has
at least one matching elapsed hour. Gaps within an hour can affect totals.
A zero baseline has no percentage change.

When recording is enabled, the day selector on the report changes only
the period shown. Change retention under **Settings → Measurement**.
A day follows the local calendar. For example, a seven-day report on
March 3 includes today and the preceding six dates. The time of each reading
determines its day, hour and minute. A repeated local hour during a clock change
counts toward the same hour.

Only the running local window records measurements, including while it is
hidden and still measuring. Gaps while Bytewatch is closed stay empty. Remote
windows and terminal commands do not record history. Traffic history includes
local network transfers, so it can differ from usage counted against an
internet plan.

## Terminal and exports

**Copy CSV** and **Copy JSON** put the selected period on the system clipboard.
**Save CSV…** and **Save JSON…** open a file chooser with a generic filename.
Choose a new name. Bytewatch leaves existing files untouched, even if the
dialog offers to replace one. The report shows the result without displaying
the path. Saved files use the measurements available when you clicked Save.
On Unix, Bytewatch creates the file with owner-only permissions. A failed
write can leave an incomplete file at the chosen destination.

On Linux, the dialog requires Zenity or KDialog in `/usr/bin`. Only the
suggested filename goes to the dialog. Keep the report and selection open
until you choose a destination. If neither dialog is available, use Copy or
the terminal commands below.

An app report includes only that app's totals. Select **Show all apps** to
export the full report, including apps beyond the current ranking page.
Clipboard managers or device sync may retain a copy after you delete history.

~~~sh
bytewatch history
bytewatch history 1
bytewatch history 7 --csv > week.csv
bytewatch history 30 --json > month.json
~~~

The default span is the configured retention period. A longer request uses
the available retention period. The command reads the most recent saved
snapshot without starting a collector or changing the file. While the app is
running, the snapshot can lag the live view by up to a minute.

CSV has four columns, `scope`, `label`, `download_bytes` and `upload_bytes`.
Each row reports a `total`, `day`, `hour` or `app`. App names that begin with
a spreadsheet formula marker receive a leading apostrophe in CSV. JSON has
`days`, `total`, `daily`, `hourly` and `apps` fields. Both formats use integer
byte counts. The 24 hourly entries combine each local hour across the report
period. Daily entries cover dates with measurements.

The interface total comes directly from the physical interfaces. App totals
come from the operating system's process and connection measurements. They
can differ, for instance with VPNs. When the system reports incomplete app
coverage, **Unattributed** includes the positive gap in each direction. Adding
the totals, dates, hours and apps together would count the same traffic
multiple times.

Exit code 1 means history is disabled or a file or output operation failed.
Exit code 2 indicates invalid arguments.

## What the file contains

Bytewatch keeps hourly summaries for the chosen days and minute summaries
for the latest 60 local minutes within that period. Each summary includes
download and upload bytes for interfaces and apps. Daily totals come from
the hours. App names are grouped across launchers. The file excludes
connection details, DNS lookups, addresses, ports, process IDs, executable
paths and launcher names.

Each hour and minute keeps up to 64 distinct app names. Additional names,
names longer than 96 UTF-8 bytes, and names that resemble addresses, paths
or hostnames go into **Other apps**. This can include dotted script names.
App names can still reveal what you use. Treat exported reports as private.
Turning off history leaves exported files where you saved them.

The plain-text file sits beside Bytewatch's settings.

| System | File |
| --- | --- |
| macOS | `~/Library/Application Support/Bytewatch/history.txt` |
| Linux | `$XDG_CONFIG_HOME/bytewatch/history.txt` or `~/.config/bytewatch/history.txt` |
| Windows | `%APPDATA%\Bytewatch\history.txt` |

Bytewatch expires old entries on opening the local window with history
enabled, on measurement and when shortening retention. Files remain on disk
while Bytewatch is closed. The first reading, the first reading of each new
minute and a normal quit save pending data. A save writes `history.txt.new`
and renames it into place. On Unix the new file is private to the user.
If a crash leaves the temporary file behind, quit Bytewatch and move that
temporary file aside before restarting. An unreadable or unrecognized history
file is left untouched until you explicitly turn history off.
