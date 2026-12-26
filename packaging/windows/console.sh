#!/usr/bin/env bash
# Copies bytewatch.exe to bytewatch.com, marked as a console program. A terminal
# waits for a console program, which `bytewatch run` needs, and Windows prefers
# ".com" when someone types "bytewatch". Usage: console.sh IN.exe OUT.com
set -euo pipefail

cp "$1" "$2"
header=$(od -An -tu4 -j 60 -N 4 "$2" | tr -d ' \r')
subsystem=$((header + 92))
if [ "$(od -An -tu2 -j $subsystem -N 2 "$2" | tr -d ' \r')" != 2 ]; then
	echo "$1 is not a windowed program" >&2
	exit 1
fi
printf '\003' | dd of="$2" bs=1 seek=$subsystem conv=notrunc status=none
