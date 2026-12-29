#!/usr/bin/env bash
# Runs COMMAND with BYTEWATCH and writes the results to FOLDER. The exit code becomes
# the output "code", so that the report is written first.
set -euo pipefail

before=()
if [ -f "$FOLDER/usage.json" ]; then
	mv -f "$FOLDER/usage.json" "$FOLDER/before.json"
	before=(--compare "$FOLDER/before.json")
fi
rm -f "$FOLDER/report.md"
limits=()
[ -z "$MAX_DOWNLOAD" ] || limits+=(--max-download "$MAX_DOWNLOAD")
[ -z "$MAX_UPLOAD" ] || limits+=(--max-upload "$MAX_UPLOAD")
printf '%s\n' "$COMMAND" > "$FOLDER/command.sh"

code=0
env -u COMMAND -u BYTEWATCH -u FOLDER -u MAX_DOWNLOAD -u MAX_UPLOAD \
	"$BYTEWATCH" run --json "$FOLDER/usage.json" --markdown "$FOLDER/report.md" \
	${before[@]+"${before[@]}"} ${limits[@]+"${limits[@]}"} \
	-- bash --noprofile --norc -eo pipefail "$FOLDER/command.sh" || code=$?

{
	echo "code=$code"
	echo "json=$FOLDER/usage.json"
	if [ -f "$FOLDER/usage.json" ]; then
		sed -n 's/^  "\(download\|upload\)_bytes": \([0-9]*\),$/\1-bytes=\2/p' "$FOLDER/usage.json"
	fi
} >> "$GITHUB_OUTPUT"
