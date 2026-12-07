#!/usr/bin/env bash
set -euo pipefail
api="$(realpath "${1:?Pass the API executable to test}")"
chmod +x "$api"
# Local development uses explicit matched binaries. Hosted checks require reviewed
# archive pins; an older public release must never silently stand in for v2.
download() {
  local file="$1" url="$2" checksum="$3"
  [[ "$url" == https://* && "$checksum" =~ ^[0-9a-f]{64}$ ]] || {
    printf '%s\n' "Set matched v2 URL and SHA256 for $file, or use local WIFI_TEST_* paths." >&2
    return 1
  }
  mkdir -p "$(dirname "$file")"
  if ! printf '%s  %s\n' "$checksum" "$file" | sha256sum --check --status 2>/dev/null; then
    curl --fail --location --silent --show-error "$url" --output "$file"
  fi
  printf '%s  %s\n' "$checksum" "$file" | sha256sum --check
}
fetch() {
  local name="$1" url="$2" checksum="$3"
  mkdir -p ".tools/$name"
  local archive=".tools/$name-$checksum.tar.gz"
  download "$archive" "$url" "$checksum"
  tar --no-same-owner -xzf "$archive" -C ".tools/$name"
}
if [[ -z "${WIFI_TEST_ENGINE:-}" ]]; then
  fetch engine "${WIFI_GPU_ARCHIVE_URL:-}" "${WIFI_GPU_ARCHIVE_SHA256:-}"
  export WIFI_TEST_ENGINE="$PWD/.tools/engine/bin/wifi-gpu"
fi
if [[ -z "${WIFI_TEST_WORDLISTS:-}" ]]; then
  fetch wordlists "${WIFI_WORDLISTS_ARCHIVE_URL:-}" "${WIFI_WORDLISTS_ARCHIVE_SHA256:-}"
  export WIFI_TEST_WORDLISTS="$PWD/.tools/wordlists/bin/wifi-wordlists"
  export WIFI_TEST_CATALOG="$PWD/.tools/wordlists/share/wifi-wordlists/catalog.toml"
fi
if [[ -z "${WIFI_TEST_CONVERTER:-}" ]]; then
  fetch converter "${WIFI_CONVERTER_ARCHIVE_URL:-}" "${WIFI_CONVERTER_ARCHIVE_SHA256:-}"
  export WIFI_TEST_CONVERTER="$PWD/.tools/converter/bin/wifi-cap2hashcat"
fi
if [[ -z "${WIFI_TEST_CLIENT:-}" ]]; then
  export WIFI_TEST_CLIENT="$PWD/.tools/client/wifi-recovery-client"
  download "$WIFI_TEST_CLIENT" "${WIFI_CLIENT_URL:-}" "${WIFI_CLIENT_SHA256:-}"
  chmod +x "$WIFI_TEST_CLIENT"
fi
: "${WIFI_TEST_CATALOG:?Set WIFI_TEST_CATALOG for the local helper}"
env -u WIFI_TEST_HIP WIFI_TEST_API="$api" \
  cargo +1.93.0 test --locked --test engine_integration --test increment --test library_integration --test library_progress --test capture_integration -- --ignored --test-threads=1
python3 tests/capture_faults.py --api "$api" --engine "$WIFI_TEST_ENGINE" \
  --wordlists "$WIFI_TEST_WORDLISTS" --converter "$WIFI_TEST_CONVERTER" --catalog "$WIFI_TEST_CATALOG"
