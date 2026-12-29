#!/usr/bin/env bash
# Downloads the Bytewatch that belongs to this version of the action.
# Reads NAME and PROGRAM, writes the outputs "folder", "key" and "program".
set -euo pipefail

if ! [[ $NAME =~ ^[A-Za-z0-9][A-Za-z0-9\ ._-]{0,49}$ ]]; then
	echo "::error::The name may have up to 50 letters, digits, spaces, dots, dashes and underscores."
	exit 1
fi
folder=$RUNNER_TEMP/bytewatch/$NAME
mkdir -p "$folder"

if [ -z "$PROGRAM" ]; then
	version=$(sed -n 's/^version = "\(.*\)"/\1/p' "$GITHUB_ACTION_PATH/Cargo.toml")
	case $RUNNER_ARCH in
	X64) arch=x86_64 ;;
	ARM64) arch=aarch64 ;;
	*) echo "::error::There is no Bytewatch for $RUNNER_ARCH."; exit 1 ;;
	esac
	case $RUNNER_OS in
	Linux) package=$arch-unknown-linux-musl.tar.gz program=bytewatch/bytewatch ;;
	macOS) package=$arch-apple-darwin.tar.gz program=Bytewatch.app/Contents/MacOS/bytewatch ;;
	Windows) package=$arch-pc-windows-msvc.zip program=bytewatch.com ;;
	esac
	package=bytewatch-$package
	program=$RUNNER_TEMP/bytewatch/$version/$program
	if [ ! -e "$program" ]; then
		mkdir -p "$RUNNER_TEMP/bytewatch/$version"
		cd "$RUNNER_TEMP/bytewatch/$version"
		for file in "$package" SHA256SUMS; do
			curl -fsSLO --retry 3 "https://github.com/bariiss/bytewatch/releases/download/v$version/$file"
		done
		if command -v sha256sum > /dev/null; then sum=(sha256sum); else sum=(shasum -a 256); fi
		grep " [ *]$package\$" SHA256SUMS | "${sum[@]}" -c -
		case $package in
		*.zip) 7z x -y "$package" > /dev/null ;;
		*) tar -xzf "$package" ;;
		esac
	fi
else
	program=$(cd "$(dirname "$PROGRAM")" && pwd)/$(basename "$PROGRAM")
fi

if [ "$RUNNER_OS" = Linux ]; then
	# Without these rights, short connections and UDP are missing.
	sudo=()
	[ "$(id -u)" = 0 ] || sudo=(sudo -n)
	${sudo[@]+"${sudo[@]}"} setcap cap_net_raw,cap_dac_read_search,cap_sys_ptrace+ep "$program" ||
		echo "::warning::Bytewatch could not get the rights to see all traffic."
	# In a container that may not have these rights, the program does not start with them.
	if ! "$program" --version > /dev/null 2>&1; then
		${sudo[@]+"${sudo[@]}"} setcap -r "$program"
		echo "::warning::This container does not let Bytewatch see all traffic. Start it with the options --cap-add NET_RAW --cap-add SYS_PTRACE --cap-add DAC_READ_SEARCH."
	fi
fi
"$program" --version

{
	echo "folder=$folder"
	# A slash cannot be part of a name, so no name is the start of another one.
	echo "key=bytewatch/$NAME/$RUNNER_OS-$RUNNER_ARCH/"
	echo "program=$program"
} >> "$GITHUB_OUTPUT"
