#!/usr/bin/env python3
"""Asks `bytewatch mcp` the questions of an assistant: first on its own, and then while
the app runs and may answer. Usage: tests/mcp.py PATH_TO_BYTEWATCH"""

import json
import os
import pathlib
import queue
import subprocess
import sys
import tempfile
import threading
import time

PROGRAM = os.path.abspath(sys.argv[1])
SIZE = 3_000_000
DOWNLOAD = ["curl", "-s", "-f", "--limit-rate", "1M", "-o", os.devnull]
DOWNLOAD += [f"https://speed.cloudflare.com/__down?bytes={SIZE}"]
META = {
    "io.modelcontextprotocol/protocolVersion": "2026-07-28",
    "io.modelcontextprotocol/clientCapabilities": {},
}


class Assistant:
    """Starts the server, as assistants do."""

    def __init__(self, environment):
        pipe = subprocess.PIPE
        self.server = subprocess.Popen([PROGRAM, "mcp"], stdin=pipe, stdout=pipe, env=environment)
        self.messages = queue.Queue()
        self.sent = 0
        threading.Thread(target=self.read, daemon=True).start()

    def read(self):
        # Anything but messages in the output is a mistake, and fails here.
        for line in self.server.stdout:
            self.messages.put(json.loads(line))

    def send(self, method, params):
        self.sent += 1
        message = {"jsonrpc": "2.0", "id": self.sent, "method": method, "params": params}
        self.server.stdin.write(json.dumps(message).encode() + b"\n")
        self.server.stdin.flush()
        reply = self.messages.get(timeout=40)
        assert reply["id"] == self.sent and "result" in reply, reply
        return reply["result"]

    def tool(self, name, **arguments):
        result = self.send("tools/call", {"name": name, "arguments": arguments, "_meta": META})
        assert not result["isError"], result
        assert json.loads(result["content"][0]["text"]) == result["structuredContent"]
        return result["structuredContent"]

    def leave(self):
        self.server.stdin.close()
        assert self.server.wait(10) == 0


def ask_everything(assistant, source):
    overview = assistant.tool("network_overview")
    assert overview["measurement"]["source"] == source, overview["measurement"]
    download = subprocess.Popen(DOWNLOAD)
    used = assistant.tool("measure_usage", seconds=5, limit=50)["apps"]
    assert any(app["app"].startswith("curl") for app in used), used
    assert download.wait(60) == 0
    time.sleep(4)  # The last bytes are reported with a delay.
    apps = assistant.tool("list_apps", sort_by="total", name_contains="curl")["apps"]
    assert apps and 0.95 * SIZE < apps[0]["downloaded_bytes"] < 1.15 * SIZE, apps
    connections = assistant.tool("list_app_connections", app=apps[0]["app"])["connections"]
    assert any("Cloudflare" in (row["network"] or "") for row in connections), connections
    assert assistant.tool("list_destinations", group_by="networks")["destinations"]
    assistant.tool("list_open_ports")
    print(f"{source}: {apps[0]['app']} used {apps[0]['downloaded_bytes'] / 1e6:.1f} MB")


def main():
    # The path of a socket must be short, and that of the temporary folder of macOS is long.
    place = None if sys.platform == "win32" else "/tmp"
    with tempfile.TemporaryDirectory(prefix="bw", dir=place, ignore_cleanup_errors=True) as home:
        environment = {**os.environ, "HOME": home, "APPDATA": home, "XDG_CONFIG_HOME": home}
        assistant = Assistant(environment)
        tools = assistant.send("tools/list", {"_meta": META})["tools"]
        assert len(tools) == 6 and all(tool["annotations"]["readOnlyHint"] for tool in tools)
        ask_everything(assistant, "this_server")

        folder = {"darwin": "Library/Application Support/Bytewatch", "win32": "Bytewatch"}
        folder = pathlib.Path(home, folder.get(sys.platform, "bytewatch"))
        folder.mkdir(parents=True, exist_ok=True)
        (folder / "settings.txt").write_text("answer_assistants = yes\n")
        app = subprocess.Popen([PROGRAM, "--hidden"], env=environment)
        try:
            for _ in range(20):
                time.sleep(1)
                assert app.poll() is None, "the app has ended"
                if assistant.tool("network_overview")["measurement"]["source"] == "bytewatch_app":
                    break
            ask_everything(assistant, "bytewatch_app")
        finally:
            app.kill()
            app.wait()
        # The assistant goes on without the app.
        assert assistant.tool("network_overview")["measurement"]["source"] == "this_server"
        assistant.leave()


main()
