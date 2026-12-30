# Traffic budgets in CI

Measure the same step twice with the same operating system, runner type and
dependency cache state. A cold install can download much more than a warm one.
Use a successful, complete default-branch run for the baseline.

```sh
bytewatch run --json baseline.json -- npm ci
bytewatch run --compare baseline.json --max-download 200MB \
  --max-download-increase 10% --max-upload-increase 20% --new-destinations \
  --json usage.json --markdown network.md -- npm ci
```

For a 100 MB download baseline, 110 MB passes and one byte more fails. The
percentage is a nonnegative whole number followed by `%`. A zero baseline
allows zero bytes, even at 100%. Use an absolute cap alone in that direction
if some new traffic is acceptable. Limits apply to exact byte counts even
when the summary rounds a small change to “about the same”.

| Exit code | Meaning for a successful command |
| --- | --- |
| 0 | No limit failed and all requested limits were checked |
| 3 | At least one limit was exceeded, even if other checks were inconclusive |
| 4 | A limit could not be checked and no known limit was exceeded |

Bytewatch waits for the command and preserves its failure code. Invalid
options, missing `--compare` for a relative check, or an unreadable baseline
stop the run before the command starts with code 2. If the baseline is
incomplete, absolute limits still apply. If the current measurement is
incomplete, the bytes already seen can prove a violation.

With percentage limits, JSON includes `baseline_download_bytes`,
`baseline_upload_bytes`, `max_download_increase_percent`,
`max_upload_increase_percent` and `limits_checked`. The `exceeded` array
identifies absolute limits as `download` and `upload`, and percentage limits
as `download_increase` and `upload_increase`. The JSON `exit_code` belongs
to the measured command.

## Newly observed destinations

By default `--compare` highlights up to five new sites or networks with
at least 100 KB of traffic. Add `--new-destinations` to compare observed
site names and provider AS numbers separately, including small transfers.
The terminal and Markdown show the busiest 20. JSON includes every addition
in `new_destinations` with `kind` (`site` or `network`), `name`,
`download_bytes` and `upload_bytes`. An empty list means no additions were
observed. A null value means one measurement was incomplete. This report
does not change the exit status.

One transfer may appear under both a site and its provider. Avoid summing
the rows. DNS names can be absent, shared or newly visible. Networks can
change as a CDN routes traffic. A newly observed name alone cannot prove
that a service was contacted for the first time.

Bytewatch uses names and provider information already available to the
measurement. The destination comparison omits IP addresses and does no
extra DNS lookups. The normal reports, logs and cached JSON can include
program names, site names and network providers even without this flag.
Review them before sharing. Disable PR comments with `comment: false` if
those details should stay in the CI job. Limit access to logs and artifacts.

## GitHub Actions

Use a revision of the action and binary that includes these options. For a
checkout of Bytewatch itself, build the binary first and use a local action.

```yaml
- run: cargo build --release --locked
- uses: ./
  with:
    program: target/release/bytewatch
    command: cargo test --locked
    name: tests
    max-download: 200MB
    max-download-increase: "10%"
    max-upload-increase: "20%"
    new-destinations: "true"
    comment: "false"
```

For other repositories, use a matching released action in place of `./`
and omit `program`. Run the same measurement on the default branch and on
pull requests. Give unrelated commands distinct names. The action restores
the latest available successful default-branch measurement for that name,
OS and architecture. On a cache miss, a complete default-branch run can
seed the cache. Elsewhere a missing baseline with a requested percentage
limit yields code 4 after a successful command. Absolute limits still apply.

## GitLab CI

Copy [the example](../examples/gitlab-ci.yml) into your project and include
it from `.gitlab-ci.yml`.

```yaml
include:
  - local: /examples/gitlab-ci.yml
```

The example assumes a shell runner with npm and Bytewatch on PATH. Follow
the [platform requirements](../README.md#what-each-system-allows). Change
`npm ci` and the budgets for your build. Run the default branch once.
Review the successful job's `usage.json` artifact and save a complete
measurement as `ci/bytewatch-baseline.json`. Review subsequent changes to
that file as budget changes. The job keeps JSON and Markdown for seven
days, including when a budget fails. If the baseline contains private
names, provision the file from a trusted CI store instead of committing it.
