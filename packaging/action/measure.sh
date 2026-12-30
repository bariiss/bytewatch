#!/usr/bin/env bash
# Runs COMMAND with BYTEWATCH and writes the results to FOLDER. The exit code becomes
# the output "code", so that the report is written first.
set -euo pipefail

before=()
missing=false
if [ "${NEW_DESTINATIONS:-false}" != true ] && [ "${NEW_DESTINATIONS:-false}" != false ]; then
	echo "::error::new-destinations must be true or false."
	exit 2
fi
for limit in "${MAX_DOWNLOAD_INCREASE:-}" "${MAX_UPLOAD_INCREASE:-}"; do
	[ -n "$limit" ] || continue
	if ! [[ $limit =~ ^0*([0-9]{1,10})%$ ]] || (( 10#${BASH_REMATCH[1]} > 4294967295 )); then
		echo "::error::An increase must be a whole percentage such as 10%."
		exit 2
	fi
done
rm -f "$FOLDER/before.json"
if [ -f "$FOLDER/usage.json" ]; then
	mv -f "$FOLDER/usage.json" "$FOLDER/before.json"
	before=(--compare "$FOLDER/before.json")
	[ -z "${MAX_DOWNLOAD_INCREASE:-}" ] || before+=(--max-download-increase "$MAX_DOWNLOAD_INCREASE")
	[ -z "${MAX_UPLOAD_INCREASE:-}" ] || before+=(--max-upload-increase "$MAX_UPLOAD_INCREASE")
	[ "${NEW_DESTINATIONS:-false}" != true ] || before+=(--new-destinations)
elif [ -n "${MAX_DOWNLOAD_INCREASE:-}${MAX_UPLOAD_INCREASE:-}" ]; then
	missing=true
	echo "::warning::No default-branch measurement. Percentage limits cannot be checked."
fi
rm -f "$FOLDER/report.md"
limits=()
[ -z "$MAX_DOWNLOAD" ] || limits+=(--max-download "$MAX_DOWNLOAD")
[ -z "$MAX_UPLOAD" ] || limits+=(--max-upload "$MAX_UPLOAD")
printf '%s\n' "$COMMAND" > "$FOLDER/command.sh"

code=0
env -u COMMAND -u BYTEWATCH -u FOLDER -u MAX_DOWNLOAD -u MAX_UPLOAD \
	-u MAX_DOWNLOAD_INCREASE -u MAX_UPLOAD_INCREASE -u NEW_DESTINATIONS -u SEED_BASELINE \
	"$BYTEWATCH" run --json "$FOLDER/usage.json" --markdown "$FOLDER/report.md" \
	${before[@]+"${before[@]}"} ${limits[@]+"${limits[@]}"} \
	-- bash --noprofile --norc -eo pipefail "$FOLDER/command.sh" || code=$?

complete=false
if [ -f "$FOLDER/usage.json" ] && grep -q '^  "complete": true,' "$FOLDER/usage.json"; then
	complete=true
fi
if [ "$missing" = true ] && [ "$code" = 0 ]; then
	if [ "${SEED_BASELINE:-false}" = true ] && [ "$complete" = true ]; then
		echo "Saving the first baseline. Percentage limits apply from the next run." >> "$FOLDER/report.md"
	else
		echo "Percentage limits could not be checked. Run a complete measurement on the default branch first." >> "$FOLDER/report.md"
		code=4
	fi
fi

{
	echo "code=$code"
	echo "complete=$complete"
	echo "json=$FOLDER/usage.json"
	if [ -f "$FOLDER/usage.json" ]; then
		sed -n 's/^  "\(download\|upload\)_bytes": \([0-9]*\),$/\1-bytes=\2/p' "$FOLDER/usage.json"
	fi
} >> "$GITHUB_OUTPUT"
