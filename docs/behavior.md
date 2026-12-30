# Unusual activity

Turn on **Unusual activity** in the alert settings to learn what each app
usually does on this computer. The switch starts off. It works independently
of the new app, long upload, new country and open port alerts.

The first three **active days** of an app teach Bytewatch its traffic patterns.
An active day is a date on your local clock when Bytewatch sees the app
exchange data with an address outside your local network. The dates can be
weeks apart. Traffic with no known app or remote address is skipped.

| Alert | What changed |
| --- | --- |
| Unusual upload | The app sent at least 10 MB in a minute, at least five times its usual amount and at least twice as much as it received. Bytewatch compares with the middle value of up to 15 previous active minutes. It needs at least five samples and waits an hour before warning again. |
| Unusual hour | The app exchanged at least 10 KB during a local hour outside its usual hours. Bytewatch allows an hour on either side, including across midnight. |
| New network | The app exchanged at least 10 KB in a day with a new destination network. Bytewatch uses the autonomous system number (ASN) from its built-in database. Multiple addresses can belong to one network. |
| Wider port | A port previously bound to a specific address now listens on all interfaces. Bytewatch learns the first observation of each port immediately, independently of the three days for traffic. It ignores ports from 32768 upward. |

Bytewatch learns new hours and networks as they occur and reports each kind
at most once per app per day. It stops checking destinations for apps that
reach 16 networks. It reports a wider port once per app and port. If the
regular open port alert already reported that change, you get one notification.

An update, a new work schedule, a backup or a service changing providers
can explain a change. A listening socket alone cannot tell you whether a
firewall lets other computers connect. Bytewatch only reports observations.
It never blocks a connection.

## What stays on disk

The local `alerts.txt` file holds up to 5,000 behavior profiles. Each uses a
fingerprint of the app name and includes its active day count, last active
date, hours, recent upload amounts, ASNs, up to 100 port numbers with their
binding scope, and reminders of recent warnings. Partial counts stay in
memory. These profiles contain no IP addresses, domain names or executable
paths. Turn off **Unusual activity** to clear its profiles. Other enabled
alerts retain their own data.

The separate **new app** alert still learns for one day. It remembers up
to 5,000 names and, when available, fingerprints of up to 16 executable paths
per name. A familiar name running from another path can trigger this alert.
Older name-only entries learn the first available path silently. A program
update that moves the executable can trigger an alert, while a replacement
at the same path can go unnoticed. The fingerprints are stable local
identifiers. They can collide, and someone with a likely name or path can
check a guess against the file.
