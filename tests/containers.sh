#!/usr/bin/env bash
# Downloads and serves a known amount of data in Docker containers and checks that
# Bytewatch names them. Linux only. Usage: tests/containers.sh PATH_TO_BYTEWATCH
set -euo pipefail

bytewatch=$1
output=$(mktemp)
image=curlimages/curl:latest # Also has nc.
cleanup() { docker rm -f bytewatch-loader bytewatch-server bytewatch-inside > /dev/null 2>&1 || true; }
trap cleanup EXIT
cleanup
docker pull -q "$image" > /dev/null

${SUDO-sudo} "$bytewatch" --text > "$output" 2>&1 &
sleep 3
download="https://speed.cloudflare.com/__down?bytes=30000000"
docker run --rm --name bytewatch-loader "$image" -sf --limit-rate 10M -o /dev/null "$download"
# Traffic between containers stays on this computer, so it must not appear.
docker run -d --rm --name bytewatch-server --entrypoint sh "$image" -c \
	'head -c 20000000 /dev/zero > /tmp/data; while true; do nc -l -p 8000 < /tmp/data; done' > /dev/null
sleep 1
address=$(docker inspect -f '{{range .NetworkSettings.Networks}}{{.IPAddress}}{{end}}' bytewatch-server)
docker run --rm --name bytewatch-inside --entrypoint sh "$image" -c "nc -w 3 $address 8000 | wc -c"
sleep 3
kill %1 2> /dev/null || true

grep '^Note:' "$output" || true
tail -n 14 "$output"
measured=$(awk '/^curl via bytewatch-loader container/ && $NF == "MB" { value = $(NF - 1) } END { print int(value) }' "$output")
if [ "$measured" -lt 28 ] || [ "$measured" -gt 34 ]; then
	echo "expected about 30 MB for the container, measured $measured MB" >&2
	exit 1
fi
total=$(awk '/^All apps/ && $NF == "MB" { value = $(NF - 1) } END { print int(value) }' "$output")
if grep -Eq '^nc via .*MB$' "$output" || [ "$total" -gt 45 ]; then
	echo "traffic between containers was counted" >&2
	exit 1
fi
echo "measured $measured MB for the container, expected about 30 MB"
