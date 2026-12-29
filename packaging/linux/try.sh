#!/bin/bash
# Installs, starts and removes the packages in a folder on real distributions.
#
#   packaging/linux/try.sh FOLDER
set -euo pipefail

folder=$(realpath "$1")
check='bytewatch --version && test -f /usr/share/applications/bytewatch.desktop'
docker run --rm -v "$folder:/packages:ro" ubuntu:22.04 bash -ec "
  apt-get update -qq
  apt-get install -y -qq --no-install-recommends /packages/bytewatch_*.deb > /dev/null
  $check
  apt-get remove -y -qq bytewatch > /dev/null
  test ! -e /usr/bin/bytewatch"
docker run --rm -v "$folder:/packages:ro" almalinux:8 bash -ec "
  dnf install -y -q --setopt=install_weak_deps=False /packages/bytewatch.*.rpm > /dev/null
  $check
  dnf remove -y -q bytewatch > /dev/null
  test ! -e /usr/bin/bytewatch"
echo "the packages work"
