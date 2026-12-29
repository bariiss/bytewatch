#!/usr/bin/env bash
# Writes the files that describe a release to winget, the package manager of
# Windows. They belong into a pull request to github.com/microsoft/winget-pkgs, at
# manifests/b/bariiss/Bytewatch/VERSION.
#
#   packaging/windows/winget.sh VERSION SHA256SUMS FOLDER
set -euo pipefail

version=$1 sums=$2 folder=$3
id=bariiss.Bytewatch
schema=1.10.0
website=https://github.com/bariiss/bytewatch

checksum() {
	local line
	line=$(grep "bytewatch-$1.zip\$" "$sums") || { echo "no checksum for $1" >&2 && exit 1; }
	echo "${line%% *}" | tr '[:lower:]' '[:upper:]'
}
x64=$(checksum x86_64-pc-windows-msvc)
arm64=$(checksum aarch64-pc-windows-msvc)
mkdir -p "$folder"

cat > "$folder/$id.yaml" <<END
# yaml-language-server: \$schema=https://aka.ms/winget-manifest.version.$schema.schema.json

PackageIdentifier: $id
PackageVersion: $version
DefaultLocale: en-US
ManifestType: version
ManifestVersion: $schema
END

# With the folder in the path, a terminal finds bytewatch.com before bytewatch.exe,
# and waits for it.
cat > "$folder/$id.installer.yaml" <<END
# yaml-language-server: \$schema=https://aka.ms/winget-manifest.installer.$schema.schema.json

PackageIdentifier: $id
PackageVersion: $version
MinimumOSVersion: 10.0.17763.0
InstallerType: zip
NestedInstallerType: portable
NestedInstallerFiles:
- RelativeFilePath: bytewatch.exe
  PortableCommandAlias: bytewatch
ArchiveBinariesDependOnPath: true
UpgradeBehavior: install
Commands:
- bytewatch
Installers:
- Architecture: x64
  InstallerUrl: $website/releases/download/v$version/bytewatch-x86_64-pc-windows-msvc.zip
  InstallerSha256: $x64
- Architecture: arm64
  InstallerUrl: $website/releases/download/v$version/bytewatch-aarch64-pc-windows-msvc.zip
  InstallerSha256: $arm64
ManifestType: installer
ManifestVersion: $schema
END

cat > "$folder/$id.locale.en-US.yaml" <<END
# yaml-language-server: \$schema=https://aka.ms/winget-manifest.defaultLocale.$schema.schema.json

PackageIdentifier: $id
PackageVersion: $version
PackageLocale: en-US
Publisher: Baris Dogu
PublisherUrl: https://github.com/bariiss
PublisherSupportUrl: $website/issues
Author: Baris Dogu
PackageName: Bytewatch
PackageUrl: $website
License: MIT
LicenseUrl: $website/blob/main/LICENSE
ShortDescription: See which apps are using your network, live
Description: |-
  Bytewatch shows the speed of your network, the apps that use it, and the sites,
  countries and networks they talk to. It warns about unusual traffic. The app
  itself sends nothing anywhere.
Moniker: bytewatch
Tags:
- bandwidth
- monitor
- network
- network-monitor
- traffic
ReleaseNotesUrl: $website/releases/tag/v$version
ManifestType: defaultLocale
ManifestVersion: $schema
END
