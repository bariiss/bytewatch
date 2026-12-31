# Process tree

With privacy mode off, press Ctrl+K (Command+K on macOS) in a local
Bytewatch window and choose **Process tree**. The next regular interval
shows up to 32 processes with the most traffic. Press Space or click
**Pause** to inspect a short-lived process. Press Space again for live
updates. The rest of Bytewatch keeps measuring while this page is paused.

Read a PID chain from the oldest visible ancestor to the process itself.
For example, `PID 24 → 36 → 51` means that process 36 started process 51.
Parents with their own traffic appear before their descendants. A parent
with no measured traffic can still appear in the chain. The two rates
belong to the displayed PID alone and combine its connections.

Starter names can include a script, editor or Linux container. Bytewatch
omits some wrappers, so names do not map one-to-one to PIDs. The page
also shows observed listening ports and the executable path when
available. Long labels and paths may be shortened to fit. Working
directories are unavailable. The page never requests command lines or
environment variables. Executable paths can include private folder names.

This view uses the existing collector. It skips traffic without a known
PID, and permissions or rapid exits can limit attribution. A PID can be
reused. Closing the report discards its process snapshot. It is unavailable
in remote windows and privacy mode.

On Linux, **Workloads** opens the [container traffic report](workloads.md).
Choose a grouping there to start its separate capture.
