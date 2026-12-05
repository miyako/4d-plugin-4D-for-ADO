#!/usr/bin/env bash
# Build the plugin layer against the mock 4D runtime and run it against a
# local gateway with the SQLite ODBC driver. Linux/macOS developer check.
set -euo pipefail
here="$(cd "$(dirname "$0")" && pwd)"
root="$(cd "$here/../.." && pwd)"
out="${TMPDIR:-/tmp}/dbgw-harness"
mkdir -p "$out"
cargo build --manifest-path "$root/Cargo.toml" -p dbgw-client -p dbgateway
sdk="$root/4D-Plugin-SDK/4D Plugin API"
# The SDK headers only know Windows and macOS; the mock runtime uses the macOS layout.
c++ -std=c++20 -Wall -Wextra -D__APPLE__ -I"$sdk" -I"$root/plugin/src" -I"$here" \
    "$root/plugin/src/DBGateway-4dplugin.cpp" "$here/mock_4d.cpp" "$here/harness.cpp" \
    "$root/target/debug/libdbgw_client.a" -lpthread -ldl -lm -o "$out/harness"
port=$((20000 + RANDOM % 20000))
cfg="$out/gw.toml"
printf '[server]\nlisten=["127.0.0.1:%s"]\n[log]\nlevel="warn"\n' "$port" > "$cfg"
"$root/target/debug/dbgateway" serve --config "$cfg" &
gw=$!
trap 'kill $gw 2>/dev/null || true' EXIT
sleep 1
db="$out/harness.db"
rm -f "$db"
"$out/harness" "127.0.0.1:$port" "Driver=SQLite3;Database=$db"
if [ -n "${DBGW_TEST_PG:-}" ]; then
    "$out/harness" "127.0.0.1:$port" "$DBGW_TEST_PG" unicode
fi
