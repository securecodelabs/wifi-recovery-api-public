# Coordinated v2 release — 2026-12-04

Use this matched set for the v2 service and CLI:

| Project | Version |
| --- | --- |
| [wifi-gpu-public](https://github.com/securecodelabs/wifi-gpu-public/releases/tag/v0.18.0) | 0.18.0 |
| [wifi-wordlists-public](https://github.com/securecodelabs/wifi-wordlists-public/releases/tag/v0.10.0) | 0.10.0 |
| [wifi-cap2hashcat-public](https://github.com/securecodelabs/wifi-cap2hashcat-public/releases/tag/v0.4.0) | 0.4.0 |
| [wifi-recovery-api-public](https://github.com/securecodelabs/wifi-recovery-api-public/releases/tag/v0.4.1) | 0.4.1 |
| [wifi-recovery-client-public](https://github.com/securecodelabs/wifi-recovery-client-public/releases/tag/v0.6.0) | 0.6.0 |
| [wifi-recovery-deploy-public](https://github.com/securecodelabs/wifi-recovery-deploy-public/releases/tag/v0.3.1) | 0.3.1 |

The engine, API and client use protocol/checkpoint v2. The helper's catalog,
library and preparation formats have their own versions. Old command aliases,
v1 HTTP routes, v1 checkpoints and v1 job storage are not supported. For a first upgrade from v1, start the
API with fresh storage and keep v1 data separately. Existing v2 data remains usable.

API 0.3.1 sanitizes validation errors and treats malformed converter output as a service failure; deployment 0.2.1 pins that correction.

## Preparation progress

Helper 0.10.0, client 0.6.0 and API 0.4.1 provide compact preparation reports:
completed-entry percentage, form counts, elapsed time, separate saving progress
and a final manifest summary. Options and task identity appear once during watch;
`--details` and `--json` retain diagnostic and machine output. The client catalog
filter is now `--catalog-id`; `wordlists catalog --id` is rejected. Duplicate case
choices and zero maximum word bytes fail before creating an API task.
Generated word bytes, immutable IDs and stored v2 data are unchanged.

## Dictionary substitutions

Helper 0.9.0, API 0.4.0 and client 0.5.0 add explicit `--leet` or repeated
`--substitute FROM=TO` preparation options. Originals are retained alongside
one combined substituted variant; mappings are simultaneous and case-sensitive.
The preset maps A/a=4, E/e=3, I/i=1, O/o=0, S/s=5 and T/t=7. It cannot be
combined with custom mappings. Prepared versions record the resolved mappings.
Preparation without substitutions preserves existing wordlist IDs. Existing
v2 storage is retained; no data migration or re-preparation is required.
Use the matched helper/API/client versions above for this feature.

## Direct capture upload

API 0.3.0 and client 0.4.0 accept PCAPNG, PCAP and HC22000 through the same
submit/preview commands. Deployment 0.2.0 installs the checksum-pinned converter
0.4.0 and validates a synthetic capture before activation. Existing v2 job data
remains usable; no storage migration is needed. The client preview flag is now
`--input FILE`; the former `--hashes` flag has no alias. The standalone engine
continues using `--hashes`.

```powershell
& $client preview --input '.\capture.pcapng' --mode append --wordlist-id $wordlistId --mask '?d{0,4}'
$requestId = [guid]::NewGuid().ToString()
$job = & $client --json submit '.\capture.pcapng' --request-id $requestId --mode append --wordlist-id $wordlistId --mask '?d{0,4}' | ConvertFrom-Json
& $client watch $job.id
& $client result $job.id
```

Optional `--bssid MAC` selects an AP. `--ssid TEXT` or `--ssid-hex HEX` overrides
that AP's SSID; either requires BSSID and 1–32 bytes. Text is UTF-8. These options
require capture input. No filter converts all eligible records. Conversion
supports the converter's RSN-PSK EAPOL subset; direct HC22000 retains the engine's
broader PMKID/EAPOL/FT support.

Captures default to 64 MiB (operator ceiling 256 MiB); direct/generated HC22000
remains capped at 8 MiB and 100,000 unique records. Lower operator limits apply.
Upload and conversion each have a separate 60-second deadline. Recovery budgets
start later and do not limit conversion. Preview shows candidates and a compact
conversion summary; `--details`/`--json` preserve complete normalized metadata.

Only generated HC22000 is retained for recovery/resume. Original upload checksum,
size and display filename remain job metadata; raw captures/reports are temporary.
Keep the local capture. Repeat an uncertain submission with the same request ID,
bytes and options; submissions are not automatically retried. Captures that yield
the same hashes still have distinct upload identity.

## Record-limit and deployment preflight patch

API 0.2.1 and client 0.3.1 accept results for up to 100,000 records, matching
engine admission. Result documents have a separate 128 MiB bound; ordinary
client responses and checkpoints retain their 32 MiB bounds. Deployment 0.1.2
verifies actual staged-helper preparation, casing and Lithuanian transliteration
in isolated temporary storage before activation. Existing v2 data stays in place.

## Explicit searches

Choose `--mode wordlist`, `mask`, `append` or `prepend`. The API/client forward
ordered sources, custom character sets, offsets, candidate/time budgets, nonce
correction and applicable CPU/GPU tuning. Wordlists are immutable server versions,
selected with `--wordlist-id`; dictionary contents are never uploaded per job.

`?H{10}` means ten uppercase hexadecimal positions. `?d{0,4}` means zero
through four digits, including leading zeros and the unchanged base word. These
bounded repetitions are a wifi-gpu extension, **not Hashcat syntax**. Use explicit
`--increment --increment-min 0 --increment-max 4` with `?d?d?d?d` when that
notation is preferred; do not combine increment and repetition. Passwords are
filtered after combination to 8–63 bytes. Raw positions and tested candidates
are reported separately.

```powershell
$client = '.\wifi-recovery-client.exe'
$env:WIFI_RECOVERY_URL = 'http://127.0.0.1:8080'
& $client preview --mode mask --mask '?H{10}'
& $client submit '.\synthetic.hc22000' --mode mask --mask 'ABCD?H{4}'
& $client wordlists catalog
& $client wordlists download --catalog-id libreoffice-lt
& $client wordlists task --watch
& $client wordlists prepare --catalog-id libreoffice-lt --case original,capitalize --transliteration both
& $client wordlists task --watch
& $client wordlists list
# Set $wordlistId to the prepared version ID returned above.
& $client preview --mode append --wordlist-id $wordlistId --mask '?d{0,4}'
```

Only one library mutation can run, and recovery must be idle. There is no import
queue or wordlist-upload endpoint. Catalog download, unpack, registration and
Lithuanian preparation run on the server. Custom manual imports require the API
and its workers stopped. Job references prevent deletion of a list still in use.
Large lists need room for downloads, extraction, staging and the immutable copy.

Status/watch show a compact report with the latest batch candidate. Results show
readable recovered values. `--details` adds diagnostics; `--json` retains the wire
format, including decimal-string u64 counters. Ctrl+C detaches a watch; use `stop`
to stop recovery. Resume retains inputs and accepts explicit execution/budget overrides.

## Validation and deployment

The pre-release source passed native Windows and Linux builds, formatting,
Clippy/complexity, security checks, sanitizer tests and matched executable tests.
Synthetic PCAP/PCAPNG, UTF-8 passwords, all four search modes, library lifecycle,
crash recovery, stop/resume and corrupt-checkpoint rejection were exercised.
On an RX 9060 XT / HIP 7.2, two 67,108,864-candidate exact-nonce WPA2 tests
averaged 662.834 and 660.161 kH/s; both sustained measurements also exceeded
650 kH/s. These are pre-release source measurements for that workload, not a
guarantee for every capture. Published-artifact and deployment results belong in
the release notes after those checks finish.

Deploy only checksum-pinned assets from the matched releases. Confirm recovery
and library work are idle, preserve the old service configuration and stopped
data, and activate v2 with fresh `data-v2`. Verify actual recovery, restart
persistence and unchanged redeployment. The deployment role retains immutable
application/runtime directories and restores the previous unit/link if activation
fails; data backups remain the operator's responsibility.

## Linux CPU compatibility correction

The 0.8.0 published Linux helper could execute AVX during preparation on a CPU
without AVX, causing SIGILL. Version 0.8.1 pins the Rust and native C build
baseline and tests preparation without AVX in CI and release packaging. Use
deployment 0.1.1 for the corrected immutable helper pins. Other executable
versions and library formats are unchanged.
