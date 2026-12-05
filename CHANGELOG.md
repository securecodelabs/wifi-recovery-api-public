# Changelog

## 0.4.1 — 2026-12-05

- Reject duplicate case choices and a zero maximum word size before creating a preparation task, preserving the previous task.
- Verify entry-progress forwarding and persistence without a protocol or storage change.

## 0.4.0 — 2026-12-04

- Prepare dictionaries with an explicit `leet` preset or custom `substitutions`, retaining originals and one combined variant through the matched helper.
- Reject conflicting/invalid mappings before starting a task; preserve saved v2 operations without the new fields.

## 0.3.1 — 2026-12-04

- Treat invalid generated HC22000 as a converter/service failure and hide temporary server paths. Keep invalid search masks and direct HC22000 as caller errors.
- Add malformed-converter-output and sanitized validation regressions.

## 0.3.0 — 2026-12-04

- Accept raw PCAPNG/PCAP captures with explicit BSSID/SSID conversion options and compact conversion summaries.
- Keep source identity separate from retained HC22000, preserve explicit retries and existing v2 jobs.
- Add capture recovery, malformed-input, lifecycle and presentation regression coverage.

## 0.2.1 — 2026-12-03

- Accept verified results for all 100,000 records supported by engine admission.
- Allow result documents up to 128 MiB while retaining the 32 MiB checkpoint bound.
- Test 10,000/10,001/100,000-record completion and reject 100,001 records before queueing.

## 0.2.0 — 2026-12-03

- Move to clean HTTP contract v2 with no v1 routes, aliases or storage migration.
- Support explicit wordlist, mask, append and prepend modes, ordered mask files,
  custom character sets, bounded repetition, offsets and complete recovery tuning.
- Add immutable server wordlist versions, Lithuanian preparation and one library
  mutation at a time while recovery is idle; no dictionary uploads.
- Use exact decimal-string counters, validate resume checkpoints and retain
  immutable inputs across attempts. Keep compact status/watch/results and details/JSON.
- Validate the matched stack on Windows, Linux and RX 9060 XT with real recovery.

See [matched versions, breaking changes and validation](docs/v2-release.md).

## 0.1.1 — 2026-11-24

- Reject runtime limits above the engine's supported 86400 seconds before accepting a job; zero remains unlimited.
- Return structured JSON errors for unsupported HTTP methods and malformed UUID/UTF-8 job paths.
- Exercise the exact packaged executable with the real CPU engine before release publication.
- Add admission/error regressions and document three review rounds, CPU/HIP integration and Radeon throughput checks.

The HTTP contract remains v1. Native WiFi GPU 0.17.2 is still required. Releases contain one Linux amd64 executable and its SHA-256 checksum.

## 0.1.0 — 2026-11-24

Initial public release: HC22000 pattern searches, persistent jobs, queue/stop/resume, progress/timing, verified results and Linux/AMD resource monitoring.
