# WiFi recovery API

Version **0.4.1**. See the [matched v2 releases, examples and upgrade procedure](docs/v2-release.md).

A Rust/Axum service for explicit wordlist, mask, append and prepend recovery. It accepts PCAPNG, PCAP or HC22000 plus bounded mask/kernel artifacts, runs a durable recovery FIFO, and manages immutable server wordlists through the existing helper. One library change runs only while recovery is idle.

This source implements clean v2. Use a matched v2 engine/client. Existing v2 data stays in place; a first upgrade from v1 requires a **fresh data directory**. V1 data stays separate; there are no v1 aliases or migrations. The product remains one executable. The engine, capture converter, helper, helper catalog and GPU runtime are separate prerequisites.

```sh
wifi-recovery-api --listen 127.0.0.1:8080 --data-dir ./data-v2 \
  --converter /path/to/wifi-cap2hashcat --engine /path/to/wifi-gpu --wordlists /path/to/wifi-wordlists \
  --wordlists-config /path/to/catalog.toml --backend cpu --cpu-threads 2
```

For GPU execution select `--backend hip`, `opencl` or `vulkan`, with `--device-index`. Startup settings include `--batch-size`, `--workgroup-size`, `--pbkdf2-chunk-size` and `--progress-interval`; jobs may override applicable settings. Effective settings are saved per attempt. `--gpu-pci` selects AMD resource reporting. The service has no authentication; the default listener is loopback.

```sh
curl --fail http://127.0.0.1:8080/v2/jobs \
  -H "Idempotency-Key: $(uuidgen)" \
  -F 'metadata={"search":{"mode":"mask","masks":[{"kind":"mask","value":"Home?d?d?d?d"}],"time_limit_seconds":"3600"}}' \
  -F 'file=@input.hc22000'
```

See the [v2 contract and complete option mapping](docs/contract.md) for all routes, uploads, library operations, stop/resume, errors and counters. Wordlists live at `data-dir/wordlists`; custom manual imports require API/workers stopped. Large lists are scanned without copying them into each job. Status/results and task cancellation stay responsive during library operations.

## Build and check

```sh
cargo +1.93.0 fmt --all -- --check
cargo +1.93.0 clippy --locked --all-targets --all-features -- -D warnings
cargo +1.93.0 test --locked --all-targets --all-features
cargo +1.93.0 build --release --locked
WIFI_TEST_CONVERTER=/path/to/wifi-cap2hashcat WIFI_TEST_ENGINE=/path/to/wifi-gpu WIFI_TEST_WORDLISTS=/path/to/wifi-wordlists \
  WIFI_TEST_CATALOG=/path/to/catalog.toml WIFI_TEST_API="$PWD/target/release/wifi-recovery-api" \
  cargo +1.93.0 test --locked --test engine_integration --test increment --test library_integration --test capture_integration -- --ignored --test-threads=1
```

Real-engine tests are intentionally separate from ordinary Rust tests and must run with matched local v2 binaries. Engine protocols are checked rather than release numbers. The helper retains its own versioned formats. All fixtures are synthetic.

The download/unpack progress regression also requires the client. It checks real
helper events through the API in normal, detailed, watch and JSON client output,
and verifies that progress survives an API restart:

```sh
WIFI_TEST_CONVERTER=/path/to/wifi-cap2hashcat WIFI_TEST_ENGINE=/path/to/wifi-gpu \
  WIFI_TEST_WORDLISTS=/path/to/wifi-wordlists WIFI_TEST_CLIENT=/path/to/wifi-recovery-client \
  WIFI_TEST_API="$PWD/target/release/wifi-recovery-api" \
  cargo +1.93.0 test --locked --test library_progress -- --ignored
```

The separate hardware performance gate runs two 67,108,864-candidate searches through the API and requires at least 650 kH/s sustained: `WIFI_TEST_HIP=1 WIFI_TEST_CONVERTER=/path/to/wifi-cap2hashcat WIFI_TEST_ENGINE=/path/to/wifi-gpu WIFI_TEST_WORDLISTS=/path/to/wifi-wordlists WIFI_TEST_CATALOG=/path/to/catalog.toml WIFI_TEST_API=/path/to/wifi-recovery-api cargo +1.93.0 test --locked --release --test performance -- --ignored --nocapture`. It uses one exact-nonce WPA2 record and a ten-byte uppercase hexadecimal pattern. See [v2 validation](docs/v2-release.md) and [historical v1 validation](docs/validation.md); performance depends on the input, runtime and hardware.

[Quality requirements](docs/quality.md) describe local security, license and complexity checks. [Dependency notices](THIRD_PARTY_NOTICES.md) are embedded in the executable. Code is licensed under Apache-2.0.

The [three-round review report](docs/review-20261124.md) records the fixes included in v0.1.1, regressions, packaged-executable tests and fresh Radeon measurements separately from the original release validation. See the [changelog](CHANGELOG.md) for release changes.

## Releases

Release publication requires an explicit user request. The manual release workflow requires an existing matching version tag, runs the checks, validates the executable version, and publishes only the executable and its SHA-256 checksum. The first release, v0.1.0, uses the locally built executable covered by the Radeon validation report; subsequent CI builds may have different binary hashes. Release notes identify the source revision and the published asset checksum.
