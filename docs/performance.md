# Measuring Bytewatch

## Local 0.12 and 0.13 comparison

On an Apple silicon Mac, both offline builds used the same example,
`CARGO_PROFILE_RELEASE_LTO=false` and `CARGO_PROFILE_RELEASE_CODEGEN_UNITS=16`.
Each cell gives the median of three runs of 500 samples per build, alternating
versions for each mode. CPU is user time for the process, RSS is peak resident
memory in MiB. These numbers cover the synthetic workload below.

| Mode | CPU seconds 0.12 → 0.13 | Peak MiB 0.12 → 0.13 |
| --- | ---: | ---: |
| Idle | 0.03 → 0.04 | 14.41 → 14.44 |
| Hidden | 0.18 → 0.17 | 28.14 → 28.19 |
| Menu | 0.25 → 0.20 | 28.30 → 28.34 |
| Window | 3.25 → 2.55 | 40.66 → 42.77 |
| Compact | 0.99 → 0.80 | 40.77 → 40.45 |

Elapsed time varied considerably with other work on this machine. Differences
of a hundredth of a CPU second are within the timing resolution. The menu
case exercises the shared top-app formatter. The native macOS panel and its
system compositor need a separate interactive measurement.

The [offline example](../examples/performance.rs) feeds synthetic one-second readings
to the application. It uses the system font, in-memory settings and
stub host callbacks. It never opens the collector, connects to another computer or
launches a window. The results cover the model and software rendering. Native UI
composition, operating system collectors and battery use require separate measurements.

## Short comparison

Build once per revision. On macOS run the following from the checkout.

```sh
cargo build --release --example performance
for mode in idle hidden menu window compact; do
    /usr/bin/time -l target/release/examples/performance "$mode" 500
done
```

On Linux replace `/usr/bin/time -l` with GNU `/usr/bin/time -v`. To compare with
0.12, copy the same example into its `examples/` folder before building. Use the
same machine, release profile, compiler, font and power mode. Repeat each run at
least three times, alternate revisions and compare medians.

Each step updates the model and draws a 2× status image. Active modes use 128
programs with two launchers each. The workload stays fixed so revisions are
comparable.

| Mode | Work per step |
| --- | --- |
| `idle` | Empty reading, status only |
| `hidden` | Active reading, status only |
| `menu` | Active reading plus ranking and formatting five app lines with the cross-platform menu API |
| `window` | Active reading plus an 860 × 640 window at 1× |
| `compact` | Active reading plus the default small window at 1× |

`mean_work_us` measures elapsed work per sample after one warm-up, excluding
intentional sleeps. For CPU time, add the user and system seconds from
`time`. For peak RSS in MiB, divide the maximum resident set size by 1,048,576
on macOS or 1,024 on Linux. Both process measurements include startup and warm-up.
The fast run processes samples back to back, so its CPU percentage does not
predict normal background usage.

## Optional 24-hour run

Use a dedicated machine and a paced run to track memory after the 600-second
chart fills. The following records only elapsed time, CPU percentage and RSS
(KiB) for the example process once a minute. Press Ctrl-C to stop early.

```sh
log=$(mktemp)
echo "$log"
target/release/examples/performance hidden 86400 --paced &
pid=$!
trap 'kill "$pid" 2>/dev/null || true' INT TERM
while ps -p "$pid" -o etime=,%cpu=,rss=; do sleep 60; done > "$log"
wait "$pid"
trap - INT TERM
```

The loop does not inhibit system sleep. Long pauses extend the run. Compare
RSS in the first full hour after warm-up with the last hour, and inspect any
continuing growth. Memory for new names and connections needs a separate
workload with changing inputs. A fixed-input run cannot establish a global
memory bound.

## Checks on a Mac

With the desktop app already running, compare Activity Monitor's CPU, memory
and energy readings in the full window, compact window, menu only and with
the menu open. Keep the sample interval and enabled features the same.
Close the window with **Keep running** enabled, then reopen it. Check that
the displayed rates update immediately. Let the Mac sleep and wake it, then
check for a burst of refreshes or repeated notifications. Record the power
source, display scale, interval, macOS version and duration with each result.

The collector uses elapsed time for rates. If processing finishes over 400 ms
late it schedules the next interval from that point. Closing the Mac window
releases its drawing buffer and keeps the status display, alerts and sampling
active. The sampling interval remains the user's choice, including on battery.
