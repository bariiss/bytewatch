#!/usr/bin/env bash
# Checks what a window on another computer would receive, and that the program ends when
# nobody reads any more. Usage: tests/stream.sh PATH_TO_BYTEWATCH
set -euo pipefail

bytewatch=$1
output=$(mktemp)

"$bytewatch" --stream | head -n 4 > "$output" &
for _ in $(seq 20); do
	sleep 1
	kill -0 $! 2> /dev/null || break
done
cut -c 1-300 "$output"
if kill -0 $! 2> /dev/null; then
	echo "Bytewatch did not end after the reader was gone"
	exit 1
fi
head -n 1 "$output" | grep -q '^{"bytewatch":"[0-9.]*","format":1,'
test "$(tail -n 3 "$output" | grep -c '^{"seconds":[0-9.]*,"total":\[')" -eq 3
