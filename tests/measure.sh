#!/usr/bin/env bash
# Downloads a known amount of data in a few short connections and checks that
# Bytewatch attributes it to curl. Usage: tests/measure.sh PATH_TO_BYTEWATCH
set -euo pipefail

bytewatch=$1
downloads=3
megabytes=30
output=$(mktemp)

run=()
if [ "$(uname -s)" = Linux ]; then
	run=(sudo) # Packet capture needs CAP_NET_RAW.
fi

${run[@]+"${run[@]}"} "$bytewatch" --text > "$output" 2>&1 &
sleep 4
for _ in $(seq "$downloads"); do
	curl --silent --show-error --fail --output /dev/null --write-out '%{size_download} bytes in %{time_total} s\n' \
		"https://speed.cloudflare.com/__down?bytes=${megabytes}000000"
done
sleep 4
grep '^Note:' "$output" || true
tail -n 14 "$output"
kill %1 2> /dev/null || true

# The last line for curl looks like: "curl   0 B/s   0 B/s   91.2 MB".
measured=$(awk '$1 ~ /^curl/ && $NF == "MB" { value = $(NF - 1) } END { print int(value) }' "$output")
expected=$((downloads * megabytes))
if [ "$measured" -lt $((expected * 95 / 100)) ] || [ "$measured" -gt $((expected * 110 / 100)) ]; then
	echo "expected about $expected MB for curl, measured $measured MB" >&2
	exit 1
fi
echo "measured $measured MB, expected about $expected MB"

# One command, measured by "bytewatch run". Slow enough to measure the latency.
${run[@]+"${run[@]}"} "$bytewatch" run -- curl --silent --fail --limit-rate 10M --output /dev/null \
	"https://speed.cloudflare.com/__down?bytes=${megabytes}000000" 2> "$output"
cat "$output"
grep -Eq '^  curl +(29|3[0-3])[.0-9]* MB down' "$output"
grep -q '^Latency ' "$output"
grep -q '^  Cloudflare' "$output"
