#!/usr/bin/env bash
set -euo pipefail
export LC_ALL=C

# Audits a Linux musl release binary to confirm static linkage (zero dynamic
# glibc or shared-library dependencies) and expected ELF 64-bit architecture.
#
# Usage: scripts/check-linux-static.sh <binary_path> <x86_64|aarch64>

if [ "$#" -ne 2 ]; then
  echo "Usage: $0 <binary_path> <x86_64|aarch64>" >&2
  exit 2
fi

binary_path="$1"
expected_arch="$2"

if [ ! -f "$binary_path" ]; then
  echo "[musl-audit] FAIL: binary not found: $binary_path" >&2
  exit 1
fi

case "$expected_arch" in
  x86_64)
    expected_file_arch="x86-64"
    expected_machine="Advanced Micro Devices X86-64"
    ;;
  aarch64)
    expected_file_arch="ARM aarch64"
    expected_machine="AArch64"
    ;;
  *)
    echo "[musl-audit] FAIL: unsupported expected architecture '$expected_arch' (expected x86_64 or aarch64)" >&2
    exit 2
    ;;
esac

file_out="$(file -b "$binary_path")"
echo "[musl-audit] file: $file_out"

case "$file_out" in
  *"ELF 64-bit"*"$expected_file_arch"*) ;;
  *)
    echo "[musl-audit] FAIL: expected ELF 64-bit $expected_file_arch binary, got: $file_out" >&2
    exit 1
    ;;
esac

case "$file_out" in
  *"statically linked"* | *"static-pie linked"*) ;;
  *)
    echo "[musl-audit] FAIL: binary is not statically linked: $file_out" >&2
    exit 1
    ;;
esac

case "$file_out" in
  *"dynamically linked"* | *"interpreter"*)
    echo "[musl-audit] FAIL: binary references a dynamic linker/interpreter: $file_out" >&2
    exit 1
    ;;
esac

if ! command -v readelf >/dev/null 2>&1; then
  echo "[musl-audit] FAIL: readelf is required to audit ELF headers and segments" >&2
  exit 1
fi

elf_header="$(readelf -h "$binary_path")"
if ! printf '%s\n' "$elf_header" | grep -Fq "$expected_machine"; then
  echo "[musl-audit] FAIL: ELF machine mismatch; expected '$expected_machine'" >&2
  printf '%s\n' "$elf_header" >&2
  exit 1
fi

prog_headers="$(readelf -l "$binary_path")"
if printf '%s\n' "$prog_headers" | grep -Eq '^[[:space:]]*INTERP[[:space:]]'; then
  echo "[musl-audit] FAIL: ELF binary contains a PT_INTERP dynamic loader segment" >&2
  printf '%s\n' "$prog_headers" >&2
  exit 1
fi

dyn_section="$(readelf -d "$binary_path")"
if printf '%s\n' "$dyn_section" | grep -Fq "(NEEDED)"; then
  echo "[musl-audit] FAIL: ELF binary has DT_NEEDED shared library dependencies:" >&2
  printf '%s\n' "$dyn_section" | grep -F "(NEEDED)" >&2
  exit 1
fi

# When running on the same architecture, verify ldd explicitly reports static linkage.
host_arch="$(uname -m)"
if [ "$host_arch" = "$expected_arch" ] && command -v ldd >/dev/null 2>&1; then
  set +e
  ldd_out="$(ldd "$binary_path" 2>&1)"
  ldd_rc=$?
  set -e
  echo "[musl-audit] ldd (exit $ldd_rc): $ldd_out"
  if printf '%s\n' "$ldd_out" | grep -Eq '\.so(\.[0-9]+)?([[:space:]]|=>|$)'; then
    echo "[musl-audit] FAIL: ldd reported dynamic shared libraries:" >&2
    printf '%s\n' "$ldd_out" >&2
    exit 1
  fi
  case "$ldd_out" in
    *"statically linked"* | *"not a dynamic executable"* | *"not a valid dynamic program"* | *"Not a valid dynamic program"*) ;;
    *)
      echo "[musl-audit] FAIL: ldd returned unexpected output (exit $ldd_rc): $ldd_out" >&2
      exit 1
      ;;
  esac
fi

size_bytes="$(wc -c < "$binary_path" | tr -d '[:space:]')"
echo "[musl-audit] PASS: $binary_path ($size_bytes bytes, ELF 64-bit $expected_arch, statically linked, zero DT_NEEDED/PT_INTERP)"
