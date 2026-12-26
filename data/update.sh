#!/usr/bin/env bash
# Rebuilds the data files that ship inside Bytewatch. Run it before a release.
#
# networks.bin  Countries and networks (ASN) of IP addresses, from the free
#               DB-IP Lite databases: https://db-ip.com (CC BY 4.0)
# flags.bin     Country names and flags, from Wikimedia Commons through
#               https://github.com/hampusborgos/country-flags (public domain)
# countries.bin Country names in the languages of the window, from the Unicode
#               CLDR: https://github.com/unicode-org/cldr-json (Unicode license)
#
# Usage: data/update.sh [networks|flags|countries]   Flags also need rsvg-convert and magick.
set -euo pipefail
cd "$(dirname "$0")/.."

what=${1:-networks}
work=$(mktemp -d)
trap 'rm -rf "$work"' EXIT

case "$what" in
networks)
	edition=$(date -u +%Y-%m)
	for kind in country asn; do
		curl --silent --show-error --fail --proto '=https' \
			"https://download.db-ip.com/free/dbip-$kind-lite-$edition.csv.gz" | gunzip > "$work/$kind.csv"
	done
	cargo run --quiet --release --example pack -- networks "$edition" "$work" data/networks.bin
	;;
flags)
	curl --silent --show-error --fail --location --proto '=https' \
		https://github.com/hampusborgos/country-flags/archive/refs/heads/main.tar.gz |
		tar xz -C "$work" --strip-components 1
	mkdir "$work/raw"
	for svg in "$work"/svg/??.svg; do
		code=$(basename "$svg" .svg)
		rsvg-convert --width 44 --height 28 --keep-aspect-ratio "$svg" |
			magick png:- -background none -gravity center -extent 44x28 -depth 8 "rgba:$work/raw/$code"
	done
	cargo run --quiet --release --example pack -- flags "$work" data/flags.bin
	;;
countries)
	for language in zh hi es ar fr bn pt ru id ur de ja mr vi tr; do
		curl --silent --show-error --fail --location --proto '=https' --output "$work/$language.json" \
			"https://raw.githubusercontent.com/unicode-org/cldr-json/main/cldr-json/cldr-localenames-full/main/$language/territories.json"
	done
	touch data/countries.bin
	cargo run --quiet --release --example pack -- countries "$work" data/countries.bin
	;;
*)
	echo "usage: data/update.sh [networks|flags|countries]" >&2
	exit 2
	;;
esac
