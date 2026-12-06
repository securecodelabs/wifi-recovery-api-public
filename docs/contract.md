# HTTP contract v2

V2 requires matched engine/client protocols. A first upgrade from v1 requires fresh storage; existing v2 data remains usable. There are no v1 routes, aliases, readers or migrations. Preserve old data separately. `/healthz` and `/readyz` remain operational probes.

## Recovery request

`POST /v2/previews` and `/v2/jobs` accept multipart requests with a JSON `metadata` field:

```json
{"search":{"mode":"append","wordlist_ids":["<64 lowercase hex characters>"],"masks":[{"kind":"mask","value":"?d?d?d?d"}],"increment":true,"increment_min":0,"increment_max":4,"candidate_offset":"0","candidate_limit":"0","time_limit_seconds":"172800"},"execution":{"backend":"cpu","cpu_threads":2,"batch_size":16}}
```

Search/execution/conversion objects reject unknown fields. `mode` is required: wordlist, mask, append or prepend. Sources must agree with the mode. There is no implicit case conversion, transliteration or digit suffix.

| Engine/client option | Request field or remote equivalent |
| --- | --- |
| `--mode` | `search.mode` |
| Engine `--wordlist`, client `--wordlist-id` | Ordered `search.wordlist_ids`; immutable server versions, no upload |
| `--wordlist-format` | `search.wordlist_format`: text/hex, inferred when omitted; mixed formats rejected |
| `--mask` | Ordered `search.masks`: `{"kind":"mask","value":"..."}` |
| `--mask-file` | Ordered `{"kind":"file","name":"name.txt"}`, multipart `mask:name.txt` |
| `--charset1` through `--charset4` | `search.charsets`: four optional strings |
| `--increment`, `--increment-min`, `--increment-max` | Same snake_case search fields |
| `--candidate-offset`, `--candidate-limit`, `--time-limit` | `candidate_offset`, `candidate_limit`, `time_limit_seconds`, decimal strings |
| `--nonce-error-corrections` | `search.nonce_error_corrections`, 0–1024 |
| `--backend`, `--device-index`, `--cpu-threads` | Same snake_case execution fields |
| `--batch-size`, `--workgroup-size`, `--pbkdf2-chunk-size` | Same snake_case execution fields |
| `--kernel-file` | `execution.kernel_file`: logical name, multipart `kernel:name` |
| `--allow-software-vulkan` | `execution.allow_software_vulkan` |
| `--progress-interval` | `execution.progress_interval_seconds` |
| Client `submit FILE`, preview `--input FILE` | Multipart `file`: PCAPNG, PCAP or HC22000; required for submission, optional for preview |
| `--bssid`, `--ssid`, `--ssid-hex` | Optional `conversion`: canonical `bssid` and `ssid_hex` (UTF-8 text is encoded by the client) |
| `--checkpoint-file`, `--resume-from` | Server-managed checkpoint; client `resume JOB_ID` |
| `--results-file` | Server-managed result; client `result JOB_ID --results-file PATH` exports it locally |
| `--progress-json` | Server consumes events; client `watch JOB_ID --json` polls snapshots |
| Engine `--overwrite` | Unneeded remotely: every job gets private new files |
| Engine `--preview-count` | Remote preview uses the bounded engine default sample count |

Standalone device enumeration, selftest and benchmark controls are not remote recovery operations. Client `--poll-interval` controls local polling only. `GET /v2/system/capabilities` reports backends, engine limits, server defaults and upload limits. Startup defaults are validated; actual resolved settings are frozen on acceptance. HIP defaults to batch 262144 for a single exact-nonce WPA2 record with the bundled kernel, and 4096 otherwise, preserving responsive work boundaries for mixed inputs. Explicit batch settings are preserved. Preview with hashes reports this same workload-dependent default. Inapplicable CPU/GPU settings fail validation. Device/kernel execution failures remain job failures, not readiness claims.

Increment lengths count **mask bytes**, including literals. Defaults: minimum 8 in mask mode, 1 in hybrids, maximum each supplied mask's length. An explicit maximum caps each mask separately. Minimum 0 includes the base word. Invalid ranges fail; `mask_ranges` stores resolved ranges in previews/jobs. The 8–63-byte password rule applies after combining words and masks. Zero-to-four digits give 11,111 raw positions per word. UTF-8 literals may be split by byte-oriented masks.

Order is supplied wordlists, each word, ordered mask sources, ascending lengths, rightmost position fastest. Duplicate sources retain duplicate positions. Raw offsets/budgets include invalid-length positions; tested counts count actual work. Checkpoints retain initial offset, next cursor and tested work separately. Overflow fails. V2 u64 sizes, timestamps, offsets and counters are canonical decimal strings; fractional seconds/rates and bounded parameters/record counts remain numbers. Nested helper documents retain their independently versioned representation (schema_version 2, preparation format 3).

Compact repetition is accepted unchanged in direct masks and mask files: `?H{10}`
means ten uppercase hexadecimal bytes; `?d{0,4}` means zero through four digits.
No additional request fields are needed. Repetition applies only to charset
tokens (including custom sets), with ordered inclusive bounds in 0–63. Literal
braces can be escaped as `?{` and `?}`. It cannot be combined with increment.
Each source expands shortest total length first, then left-to-right repetition
counts for equal lengths, then rightmost position fastest. Limits are 63 mask
bytes, 10,000 expanded masks and a combined 64-bit keyspace. Invalid masks fail
preview/admission with HTTP 400. Raw syntax and artifacts survive restart/resume;
checkpoints identify the compiled sequence. Startup requires engine capability
`mask_repetition: true` so an older engine cannot silently treat braces as
literals. This notation is a wifi-gpu extension, unsupported by Hashcat.

## Uploads and persistence

HC22000 admission and result validation support up to **100,000 unique records**,
matching the engine. Excess records fail preview/submission before a job is queued.
The independent upload byte limit still applies. Results are bounded at **128 MiB**
in the API and client to accommodate verified matches and escaped byte displays;
checkpoints and ordinary client responses retain their 32 MiB bounds.

Metadata: 256 KiB. Defaults: capture 64 MiB (operator maximum 256 MiB), HC22000 8 MiB, each mask/kernel 1 MiB; maximum 32 mask files and one kernel. Logical names contain ASCII letters, digits, dot, underscore or hyphen, never paths. Missing, duplicate and unreferenced parts fail. Original filenames are display metadata. Wordlists are never uploaded. Upload deadline is 60 seconds with four receiving slots. Library-dependent validation is serialized; guarded scans have a one-hour deadline. Client preview/submission/resume permits two hours. Large-list loading/restoration during recovery reports stages and can be stopped.

Optional UUID `Idempotency-Key` binds normalized search, frozen execution, normalized conversion options and original uploaded artifact names/hashes/sizes. An identical accepted retry returns HTTP 200 and the original job even while busy; new work returns 201 with Location. Changed content or a deleted binding returns 409. Tombstones survive deletion/restart; there are no automatic submission retries.

The API exclusively owns its data directory and `data-dir/wordlists`. Manual helper imports require API/workers stopped. Admission durably retains versions before queue commit. Deletion removes the inactive database job while preserving its request tombstone, then cleans references/artifacts. Cleanup failures block new library-dependent work and make readiness fail until restart reconciles storage; existing status/results remain accessible. Startup reconciles API-owned `api-job-UUID` references, preserving operator references, and removes orphan artifacts. Completed jobs retain versions until explicit deletion. Retained HC22000/mask/kernel files are rehashed before execution/resume.

### Capture conversion

The API detects capture magic after bounded streaming receipt; filenames do not
select the format. Noncapture input uses the existing HC22000 parser, including
BOM, comments and whitespace. `conversion` is optional, rejects unknown fields
and normalizes empty options away. BSSID must be a nonzero unicast MAC; an SSID
override is 1–32 bytes and requires BSSID. Conversion options with HC22000 or
input-free preview return 400. The fixed pairing window is 5,000 ms.

Previews and jobs add the same optional `conversion` summary:

```json
{"format":"pcapng","converter_version":"0.4.0","pairing_window_ms":"5000","options":{"bssid":"021122334455"},"exported_records":"1","warnings":{"skipped_packets":"0","skipped_m2":"0","duplicate_exports":"0"}}
```

Counts describe records/packets, not passwords or networks. Structural eligibility
is not proof of recovery. The summary contains no raw report, provenance or paths.
Preview retains the engine `input` inspection and normalized nested `request`.
Capabilities advertise `input_formats`, conversion version/pairing window and
`upload_limits.capture_bytes`; readiness also identifies the converter version.

`filename`, `input_sha256`, and `input_bytes` identify the original upload.
`artifacts.file` identifies retained `input.hc22000`, which differs for captures.
Raw captures/reports are removed before publication; only generated hashes and
mask/kernel artifacts persist. Existing v2 jobs without a summary still load.
Resume verifies saved hashes and never invokes the converter. Different captures
with equal derived hashes conflict under one request ID. Filename-only changes
replay the original accepted metadata. Preserve the local capture and request ID.

One converter runs under the existing admission guard while normal recovery may
continue. Upload/conversion each have a 60-second deadline; output drains are
bounded, reports are read within 32 MiB, and helpers are reaped before cleanup.
Insufficient admission disk space returns 507. No eligible handshake or malformed
capture returns 400; inconsistent/missing helper output returns 500 without raw
diagnostics. A lost HTTP response may follow durable acceptance: explicitly retry
with the original ID. Shutdown cannot publish a new job after its admission cutoff.

## Jobs

| Route | Methods |
| --- | --- |
| `/v2/system`, `/v2/system/capabilities` | GET |
| `/v2/previews` | POST |
| `/v2/jobs` | GET (limit 1–100, offset), POST |
| `/v2/jobs/{id}` | GET, DELETE |
| `/v2/jobs/{id}/stop`, `/resume` | POST |
| `/v2/jobs/{id}/result` | GET |

States: queued, running, stopping, stopped, interrupted, limit_reached, recovered, exhausted, failed. One worker consumes the FIFO. Stop is idempotent. Resume accepts JSON `{}` or optional `execution`, `candidate_limit`, `time_limit_seconds` overrides; only stopped/interrupted/limited jobs can resume. Sources/order, initial offset, masks, charsets, nonce policy and kernel content remain immutable. A backend change clears inapplicable previous tuning; each attempt records resolved settings and budgets. Never-executed work starts at its accepted offset; executed work requires a valid checkpoint. No automatic restart from zero or resume after death.

Zero budgets mean unlimited. API time limits are whole seconds through 100 years; CLI also accepts s/m/h. The time budget covers the search phase, checked at work boundaries. Resume grants a fresh attempt budget. Search ETA describes exhaustion independently of budgets.

Progress includes stage/freshness, tested/total counts, fraction, recovered records, latest batch candidate text/hex, candidate throughput, PBKDF2 kH/s, elapsed time and estimates. Inactive/stale jobs suppress live estimates. Linux CPU/RAM and AMD samples are cached; unavailable values are null. Results are `{contract:2,job_id,state,engine_result}`, with engine schema 2; partial verified matches remain available for inactive work. Job UUID and engine content identity differ. Attempts preserve timing, outcome and bounded error cause. Guardians hold worker locks and watch parent pipes; cancellation precedes bounded forced termination. Restart resolves worker ownership first.

Resume availability checks checkpoint format, checksum, input identity and counter
consistency. `next` must be at least `initial`, and `tested` cannot exceed their
difference. Inconsistent checkpoints are rejected before another attempt is
queued; the engine independently verifies saved password matches.

## Library

| Route | Meaning |
| --- | --- |
| GET `/v2/library/catalog` | Operator catalog |
| GET `/v2/library/catalog/{id}` | Catalog entry |
| GET `/v2/library/catalog/{id}/files` | Ready relative filenames |
| GET `/v2/library/wordlists` | Immutable versions |
| GET `/v2/library/wordlists/{id}` | Version and retained references |
| POST `/v2/library/tasks` | Start operation |
| GET `/v2/library/task` | Current/latest task, or null |
| POST `/v2/library/tasks/{id}/cancel` | Request cancellation |

Operations are tagged by `action`: download/unpack with `catalog_id`; register with `catalog_id`, relative listed `file`, `format`; prepare with `catalog_id`, explicit `case` array, `transliteration` (original/ascii/both), optional `max_word_bytes`; delete with `wordlist_id`. Preparation returns an already registered version. Catalog URLs, archive limits, checksums and licenses are controlled on the server. `--max-wordlist-bytes` bounds each registered/prepared version. Catalog download/extraction limits and a free-disk reserve also apply.

Preparation case choices must be unique and retain their supplied order.
`max_word_bytes`, when present, must be positive and caps transformed UTF-8 word
bytes; omission adds no preparation length cap. Duplicate cases and zero maximum
receive HTTP 400 before creating a task, preserving the previous library task.

The latest task's `progress` retains helper schema-2 JSON unchanged. All phases
use `phase`, numeric `done`, nullable numeric `total`, and `unit` (`bytes` or
`forms`). Download/extraction events also retain rate, timing, file and resume
metadata; `total_estimated` marks an estimated extraction total. Events include
optional `entries: {done,total}` during dictionary preparation. These are numeric
completed/declared source-entry counts; the existing `done` counts expanded forms.
Entries include casing, transliteration and substitutions and vary in processing
cost. Registration uses `unit: "bytes"`. Totals can be unknown, brief phases
can be missed, and finalization can continue after a counter reaches its total.
Only task `state` establishes completion; final unique counts come from the
prepared manifest. Task timestamps remain decimal strings; nested helper counters
remain numbers. No progress history or storage migration is introduced.

preparation options: `leet` is a boolean (default false) and
`substitutions` is an array of strings (default empty). `leet: true` cannot be
combined with a nonempty array. Null/wrong types and unknown fields are rejected.
The preset maps `a/A=4`, `e/E=3`, `i/I=1`, `o/O=0`, `s/S=5`, `t/T=7`.
Custom mappings are case-sensitive, exactly one ASCII letter, `=`, and one
printable ASCII character, including space. There are at most 52 unique source
letters; identity/malformed/duplicate mappings fail before a task starts.

The matched helper applies substitutions after casing/transliteration, keeps
original words and adds one combined variant. Replacements are simultaneous;
no per-position or mapping-subset expansion occurs. Resolved sorted mappings
are retained in `result.manifest.provenance.options.substitutions`. Preset and
equivalent custom mappings share an ID; absent mappings preserve existing IDs.
These are preparation options, not recovery search fields. Existing wordlist
IDs and normal wordlist/append/prepend requests remain unchanged. An older
helper cannot perform these options; use the tested matched helper build.

One library change is allowed only with recovery idle and worker ownership resolved. It rejects new admissions/resumes, previews, library reads and deletions releasing references as busy. Status/results and task status/cancel remain responsive. No library queue, task history or automatic retries. Latest task states: running, completed, cancelled, failed, interrupted. Restart marks unfinished tasks interrupted. Completed versions/resumable downloads survive; incomplete preparation/import/extraction staging is removed under the helper lock. Ctrl+C on client watch only detaches.

Errors: `{"error":{"code":HTTP_STATUS,"message":"..."}}`. Validation 400; absent resources 404; busy/state/idempotency conflicts 409; upload timeout 408; capacity limits 429; unexpected failures 500. The service has no authentication; bind only where access is controlled.
