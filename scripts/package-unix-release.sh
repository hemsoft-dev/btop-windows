#!/usr/bin/env bash
set -euo pipefail
export LC_ALL=C

# Audits, smoke-tests, packages, and hashes a Unix btop-fleet release binary.
#
# Usage:
#   scripts/package-unix-release.sh <target> <archive_suffix> <release_tag> <linux|macos>

if [ "$#" -ne 4 ]; then
  echo "Usage: $0 <target> <archive_suffix> <release_tag> <linux|macos>" >&2
  exit 2
fi

target="$1"
archive_suffix="$2"
release_tag="$3"
os_kind="$4"

case "$release_tag" in
  *$'\n'* | *$'\r'*)
    echo "[package-unix] FAIL: release tag cannot contain newlines" >&2
    exit 2
    ;;
esac
if [[ ! "$release_tag" =~ ^v[0-9A-Za-z._-]+$ ]]; then
  echo "[package-unix] FAIL: invalid release tag '$release_tag'" >&2
  exit 2
fi

binary="target/${target}/release/btop-fleet"
if [ ! -f "$binary" ]; then
  echo "[package-unix] FAIL: built binary not found: $binary" >&2
  exit 1
fi

case "$os_kind" in
  linux)
    case "$target" in
      x86_64-unknown-linux-musl) expected_arch="x86_64" ;;
      aarch64-unknown-linux-musl) expected_arch="aarch64" ;;
      *)
        echo "[package-unix] FAIL: unsupported Linux target '$target'" >&2
        exit 2
        ;;
    esac
    bash scripts/check-linux-static.sh "$binary" "$expected_arch"
    ;;
  macos)
    file_out="$(file -b "$binary")"
    echo "[macos-audit] file: $file_out"
    case "$file_out" in
      *"Mach-O 64-bit executable arm64"*) ;;
      *)
        echo "[macos-audit] FAIL: expected Mach-O 64-bit arm64 executable, got: $file_out" >&2
        exit 1
        ;;
    esac
    otool_out="$(otool -L "$binary")"
    echo "[macos-audit] otool -L:"
    printf '%s\n' "$otool_out"
    non_system="$(printf '%s\n' "$otool_out" | tail -n +2 | awk '{print $1}' | grep -Ev '^(/usr/lib/|/System/Library/Frameworks/)' || true)"
    if [ -n "$non_system" ]; then
      echo "[macos-audit] FAIL: non-system dynamic libraries linked:" >&2
      printf '%s\n' "$non_system" >&2
      exit 1
    fi
    echo "[macos-audit] PASS: arm64 Mach-O links only Apple system libraries"
    ;;
  *)
    echo "[package-unix] FAIL: unsupported OS kind '$os_kind' (expected linux or macos)" >&2
    exit 2
    ;;
esac

echo "[smoke] Running $binary --version"
"$binary" --version
echo "[smoke] Running $binary --schema fleet"
"$binary" --schema fleet | grep -Fq '"schema_version"'
echo "[smoke] Running $binary --replay fixture --json --diagnose"
"$binary" --replay fixtures/win11-16core-dual-gpu-desktop.jsonl --json --diagnose | grep -Fq '"schema_version"'

archive_name="btop-fleet-${release_tag}-${archive_suffix}.tar.gz"
rm -rf dist/stage dist/verify
mkdir -p dist/stage/themes dist/verify

install -m 0755 "$binary" dist/stage/btop-fleet
cp LICENSE NOTICE README.md dist/stage/
cp themes/*.theme dist/stage/themes/

COPYFILE_DISABLE=1 tar -C dist/stage -czf "dist/${archive_name}" btop-fleet LICENSE NOTICE README.md themes
echo "[package-unix] Packaged archive: dist/${archive_name}"

tar -C dist/verify -xzf "dist/${archive_name}"
for item in btop-fleet LICENSE NOTICE README.md; do
  if [ ! -f "dist/verify/${item}" ]; then
    echo "[package-unix] FAIL: missing required release file in archive: ${item}" >&2
    exit 1
  fi
done
theme_count="$(find dist/verify/themes -maxdepth 1 -type f -name '*.theme' | wc -l | tr -d '[:space:]')"
if [ "$theme_count" -lt 1 ]; then
  echo "[package-unix] FAIL: bundled themes/ directory is empty inside release archive" >&2
  exit 1
fi
echo "[package-unix] Verified extracted archive (${theme_count} themes); running extracted --version:"
./dist/verify/btop-fleet --version

if [ "$os_kind" = "macos" ]; then
  archive_sha256="$(shasum -a 256 "dist/${archive_name}" | awk '{print $1}')"
else
  archive_sha256="$(sha256sum "dist/${archive_name}" | awk '{print $1}')"
fi

if [[ ! "$archive_sha256" =~ ^[0-9a-f]{64}$ ]]; then
  echo "[package-unix] FAIL: invalid SHA-256 digest '$archive_sha256'" >&2
  exit 1
fi
echo "[package-unix] SHA-256 (${archive_name}): ${archive_sha256}"

if [ -n "${GITHUB_OUTPUT:-}" ]; then
  printf 'sha256=%s\n' "$archive_sha256" >> "$GITHUB_OUTPUT"
fi
