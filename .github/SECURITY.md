# Security policy

## Supported versions

Only the [latest release](https://github.com/bariiss/bytewatch/releases/latest)
gets security fixes.

## Report a vulnerability

Please do not open a public issue. Use
[Report a vulnerability](https://github.com/bariiss/bytewatch/security/advisories/new)
instead. Only the maintainer can read it.

Helpful details are the version (`bytewatch --version`), the operating system,
what an attacker can do, and how to reproduce it.

## What matters most here

- Bytewatch runs with extra rights on Windows (administrator) and, if you choose
  so, on Linux (`cap_net_raw` and others). Ways to misuse these rights are the
  most serious problems.
- It reads data that others control: packet headers, answers from DNS servers,
  names of programs, and icons.
- It should make no network connections of its own, except to look up site names
  after you turned that on.
