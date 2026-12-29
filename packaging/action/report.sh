#!/usr/bin/env bash
# Shows FOLDER/report.md on the page of the run and, with COMMENT, in the pull request
# PULL_REQUEST. An earlier comment with the same NAME is replaced.
set -euo pipefail

[ -f "$FOLDER/report.md" ] || exit 0
export MARKER="<!-- bytewatch: $NAME -->"
report=$FOLDER/comment.md
{
	echo "$MARKER"
	echo "### Network use: $NAME ($RUNNER_OS)"
	echo
	cat "$FOLDER/report.md"
	if [ ! -f "$FOLDER/before.json" ]; then
		echo
		echo "There is no earlier measurement of the main branch to compare with."
	fi
	echo
	echo "<sub>Measured by <a href=\"https://github.com/bariiss/bytewatch\">Bytewatch</a></sub>"
} > "$report"
cat "$report" >> "$GITHUB_STEP_SUMMARY"

[ "$COMMENT" = true ] && [ -n "$PULL_REQUEST" ] || exit 0
comments=repos/$GITHUB_REPOSITORY/issues/$PULL_REQUEST/comments
if ! old=$(gh api --paginate "$comments" \
	--jq '.[] | select(.user.type == "Bot" and (.body | startswith(env.MARKER))) | .id'); then
	echo "::warning::Bytewatch could not read the comments of the pull request."
	exit 0
fi
old=${old%%$'\n'*}
if [ -n "$old" ]; then
	gh api --silent -X PATCH "repos/$GITHUB_REPOSITORY/issues/comments/$old" -F "body=@$report"
else
	gh api --silent "$comments" -F "body=@$report"
fi || echo "::warning::Bytewatch could not comment. It needs the permission \"pull-requests: write\", which pull requests from forks do not get. The report is on the page of this run."
