#!/usr/bin/env bash
# Builds the TIR-TXT-1 dump tool against a Tether compiler checkout.
# Usage: ./bridge/build.sh [tether-checkout] [output-binary]
set -euo pipefail
ROOT="$(cd "$(dirname "$0")/.." && pwd)"
TETHER="${1:-$ROOT/../tether-compiler}"
OUT="${2:-$ROOT/target/tir-dump}"
CXX="${CXX:-g++}"
mkdir -p "$(dirname "$OUT")"
exec "$CXX" -std=c++26 -O2 -I "$TETHER/include" "$ROOT/bridge/tir_dump.cpp" \
  "$TETHER"/hot/lexer/*.cpp "$TETHER"/hot/parser/*.cpp "$TETHER"/cold/core/*.cpp \
  "$TETHER"/cold/sema/*.cpp "$TETHER"/cold/ir/*.cpp -o "$OUT"
