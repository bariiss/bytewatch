#!/usr/bin/env bash
# Downloads a known amount of data in a few short connections and checks that
# Bytewatch attributes it to curl. Usage: tests/measure.sh PATH_TO_BYTEWATCH [--offline]
set -euo pipefail

bytewatch=$1
downloads=3
megabytes=30
output=$(mktemp)

run=()
if [ "$(uname -s)" = Linux ]; then
	run=(sudo) # Packet capture needs CAP_NET_RAW.
fi

# A local command gives us an empty baseline. No cache, external request or
# GitHub credentials are needed to check the action's first and second runs.
folder=$(mktemp -d)
measure_action() {
	BYTEWATCH="$bytewatch" FOLDER="$folder" COMMAND="echo local" GITHUB_OUTPUT="$folder/outputs" \
		MAX_DOWNLOAD='' MAX_UPLOAD='' MAX_DOWNLOAD_INCREASE=10% MAX_UPLOAD_INCREASE=20% \
		NEW_DESTINATIONS=true SEED_BASELINE="$1" bash packaging/action/measure.sh
}
measure_without_baseline() {
	# Only the two empty-cache fixtures expect this workflow annotation.
	# Forward every other line to the runner, including unexpected warnings.
	local expected='::warning::No default-branch measurement. Percentage limits cannot be checked.'
	measure_action "$1" | awk -v expected="$expected" '
		$0 == expected { seen++; next }
		{ print }
		END { if (seen != 1) { print "Expected exactly one missing baseline warning"; exit 1 } }
	'
}
if [ "$(uname -s)" != Linux ]; then
	# On Linux the CI job gives the binary capabilities after this test.
	measure_without_baseline false
	grep -qx 'code=4' "$folder/outputs"
	mv "$folder/usage.json" "$folder/first.json"
	: > "$folder/outputs"
	measure_without_baseline true
	grep -qx 'code=0' "$folder/outputs"
	grep -qx 'complete=true' "$folder/outputs"
	grep -q 'Saving the first baseline' "$folder/report.md"
	: > "$folder/outputs"
	measure_action false
	grep -qx 'code=0' "$folder/outputs"
	grep -q '"max_download_increase_percent": 10' "$folder/usage.json"
	grep -q '"max_upload_increase_percent": 20' "$folder/usage.json"
	grep -q '"new_destinations": \[\]' "$folder/usage.json"
fi
${run[@]+"${run[@]}"} "$bytewatch" run --json "$folder/empty.json" -- curl --version > /dev/null
grep -q '"download_bytes": 0' "$folder/empty.json"
status=0
${run[@]+"${run[@]}"} "$bytewatch" run --compare "$folder/empty.json" --max-download-increase 0% \
	--new-destinations -- bash -c 'exit 17' || status=$?
test "$status" -eq 17
if [ "${2:-}" = --offline ]; then
	exit 0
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

# One command, measured by "bytewatch run". Several requests over one connection,
# because Windows only measures the latency when a program sends something.
part="https://speed.cloudflare.com/__down?bytes=$((megabytes / downloads))000000"
# It can still miss it, so there are several attempts. What curl itself counted tells whether
# a wrong number comes from Bytewatch or from the download.
for _ in 1 2 3 4 5 6 7 8; do
	${run[@]+"${run[@]}"} "$bytewatch" run -- curl --silent --show-error --fail \
		--limit-rate 10M --write-out 'curl: status %{http_code}, %{size_download} bytes in %{time_total} s\n' \
		--output /dev/null "$part" --output /dev/null "$part" --output /dev/null "$part" 2> "$output"
	cat "$output"
	! grep -q '^Latency ' "$output" || break
done
grep -Eq '^  curl +(29|3[0-3])[.0-9]* MB down' "$output"
grep -q '^Latency ' "$output"
grep -q '^  Cloudflare' "$output"

# The same with a limit that it exceeds, and the numbers as JSON.
status=0
json=$folder/download.json
${run[@]+"${run[@]}"} "$bytewatch" run --max-download 1MB --json "$json" --compare "$folder/empty.json" \
	--max-download-increase 10% --new-destinations -- curl --silent --fail --output /dev/null \
	"https://speed.cloudflare.com/__down?bytes=${megabytes}000000" 2> "$output" || status=$?
cat "$json"
if [ "$status" -ne 3 ]; then
	echo "expected exit code 3 for an exceeded limit, got $status" >&2
	exit 1
fi
grep -q '"exceeded": \["download", "download_increase"\]' "$json"
grep -q '"new_destinations": \[' "$json"
grep -q '"name": "speed.cloudflare.com"' "$json" || echo "note: the name of the site was not seen"
