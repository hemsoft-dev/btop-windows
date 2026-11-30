#!/usr/bin/env sh
set -eu

# Installs or uninstalls btop-fleet (Linux x64/ARM64 static musl, macOS ARM64)
# from GitHub Releases with mandatory SHA-256 verification.
#
# Examples:
#   curl -fsSL https://raw.githubusercontent.com/hemsoft-dev/btop-windows/main/install.sh | sh
#   curl -fsSL https://raw.githubusercontent.com/hemsoft-dev/btop-windows/main/install.sh | sh -s -- --version v0.3.0
#   curl -fsSL https://raw.githubusercontent.com/hemsoft-dev/btop-windows/main/install.sh | sh -s -- --uninstall

REPO="hemsoft-dev/btop-windows"
BIN_NAME="btop-fleet"
VERSION=""
INSTALL_DIR=""
UNINSTALL=0
LOCAL_ARCHIVE=""
CHECKSUM_FILE=""
TMP_DIR=""
STAGE_BIN=""

usage() {
  cat <<'EOF'
Usage: install.sh [OPTIONS]

Install or uninstall btop-fleet with mandatory SHA-256 verification.

Options:
  --version <tag>          Install a specific release tag (e.g. v0.3.0)
  --install-dir <dir>      Target binary directory (default: ~/.local/bin)
  --local-archive <path>   Install from a local .tar.gz archive (requires --checksum-file)
  --checksum-file <path>   Path to local SHA256SUMS.txt (requires --local-archive)
  --uninstall              Remove installed btop-fleet binary and bundled data (preserves config)
  -h, --help               Show this help message
EOF
}

die() {
  printf 'install.sh: error: %s\n' "$1" >&2
  exit 1
}

die_usage() {
  printf 'install.sh: error: %s\n' "$1" >&2
  usage >&2
  exit 2
}

cleanup() {
  if [ -n "${STAGE_BIN}" ] && [ -e "${STAGE_BIN}" ]; then
    rm -f -- "${STAGE_BIN}"
  fi
  if [ -n "${TMP_DIR}" ] && [ -d "${TMP_DIR}" ]; then
    rm -rf -- "${TMP_DIR}"
  fi
}

trap cleanup EXIT INT TERM

while [ "$#" -gt 0 ]; do
  case "$1" in
    --version)
      [ "$#" -ge 2 ] || die_usage "--version requires a value"
      VERSION="$2"
      shift 2
      ;;
    --install-dir)
      [ "$#" -ge 2 ] || die_usage "--install-dir requires a value"
      INSTALL_DIR="$2"
      shift 2
      ;;
    --local-archive)
      [ "$#" -ge 2 ] || die_usage "--local-archive requires a value"
      LOCAL_ARCHIVE="$2"
      shift 2
      ;;
    --checksum-file)
      [ "$#" -ge 2 ] || die_usage "--checksum-file requires a value"
      CHECKSUM_FILE="$2"
      shift 2
      ;;
    --uninstall)
      UNINSTALL=1
      shift
      ;;
    -h|--help)
      usage
      exit 0
      ;;
    *)
      die_usage "unknown option: $1"
      ;;
  esac
done

[ -n "${HOME:-}" ] || die "HOME is not set"

if [ -z "${INSTALL_DIR}" ]; then
  INSTALL_DIR="${HOME}/.local/bin"
fi

normalize_dir() {
  d="$1"
  while [ "${#d}" -gt 1 ] && [ "${d%/}" != "${d}" ]; do
    d="${d%/}"
  done
  printf '%s' "${d}"
}

resolve_physical_path() {
  p="$(normalize_dir "$1")"
  suffix=""
  while [ ! -d "${p}" ]; do
    base="$(basename -- "${p}")"
    parent="$(dirname -- "${p}")"
    if [ "${parent}" = "${p}" ]; then
      break
    fi
    if [ -n "${suffix}" ]; then
      suffix="${base}/${suffix}"
    else
      suffix="${base}"
    fi
    p="${parent}"
  done
  if [ -d "${p}" ]; then
    phys="$(cd -P -- "${p}" && pwd -P)"
    if [ -n "${suffix}" ]; then
      printf '%s/%s' "${phys%/}" "${suffix}"
    else
      printf '%s' "${phys}"
    fi
  else
    printf '%s' "$1"
  fi
}

case "${XDG_DATA_HOME:-}" in
  /*) DATA_DIR="$(normalize_dir "${XDG_DATA_HOME}")/${BIN_NAME}" ;;
  *)  DATA_DIR="$(normalize_dir "${HOME}")/.local/share/${BIN_NAME}" ;;
esac

case "${XDG_CONFIG_HOME:-}" in
  /*) CONFIG_DIR="$(normalize_dir "${XDG_CONFIG_HOME}")/${BIN_NAME}" ;;
  *)  CONFIG_DIR="$(normalize_dir "${HOME}")/.config/${BIN_NAME}" ;;
esac

DATA_DIR="$(normalize_dir "${DATA_DIR}")"
CONFIG_DIR="$(normalize_dir "${CONFIG_DIR}")"
PHYS_DATA_DIR="$(resolve_physical_path "${DATA_DIR}")"
PHYS_CONFIG_DIR="$(resolve_physical_path "${CONFIG_DIR}")"
PHYS_DATA_THEMES="$(resolve_physical_path "${DATA_DIR}/themes")"
PHYS_CONFIG_THEMES="$(resolve_physical_path "${CONFIG_DIR}/themes")"

if [ "${UNINSTALL}" -eq 1 ]; then
  if [ -n "${VERSION}" ] || [ -n "${LOCAL_ARCHIVE}" ] || [ -n "${CHECKSUM_FILE}" ]; then
    die_usage "--uninstall cannot be combined with --version, --local-archive, or --checksum-file"
  fi

  removed=0
  bin_path="${INSTALL_DIR}/${BIN_NAME}"
  if [ -f "${bin_path}" ] || [ -L "${bin_path}" ]; then
    rm -f -- "${bin_path}"
    printf 'Removed %s\n' "${bin_path}"
    removed=1
  fi

  if [ -d "${DATA_DIR}" ]; then
    # Remove only installer-owned files so user config and custom themes are preserved
    # even if XDG_DATA_HOME and XDG_CONFIG_HOME resolve to the same directory.
    for doc in LICENSE NOTICE README.md; do
      if [ -f "${DATA_DIR}/${doc}" ] && [ ! -L "${DATA_DIR}/${doc}" ]; then
        rm -f -- "${DATA_DIR}/${doc}"
        removed=1
      fi
    done

    if [ "${PHYS_DATA_DIR}" != "${PHYS_CONFIG_DIR}" ] \
      && [ "${PHYS_DATA_THEMES}" != "${PHYS_CONFIG_THEMES}" ] \
      && [ -d "${DATA_DIR}/themes" ] \
      && [ ! -L "${DATA_DIR}/themes" ]; then
      for bundled in \
        adwaita-dark.theme \
        dracula.theme \
        everforest-dark-medium.theme \
        gruvbox_dark_v2.theme \
        kanagawa-wave.theme \
        monokai.theme \
        nord.theme \
        onedark.theme \
        solarized_dark.theme \
        tokyo-night.theme; do
        if [ -f "${DATA_DIR}/themes/${bundled}" ] && [ ! -L "${DATA_DIR}/themes/${bundled}" ]; then
          rm -f -- "${DATA_DIR}/themes/${bundled}"
          removed=1
        fi
      done
      rmdir -- "${DATA_DIR}/themes" 2>/dev/null || true
    fi

    if [ "${PHYS_DATA_DIR}" != "${PHYS_CONFIG_DIR}" ]; then
      if rmdir -- "${DATA_DIR}" 2>/dev/null; then
        printf 'Removed %s\n' "${DATA_DIR}"
      fi
    fi
  fi

  if [ "${removed}" -eq 0 ]; then
    printf 'btop-fleet was not installed in %s or %s.\n' "${INSTALL_DIR}" "${DATA_DIR}"
  else
    printf 'btop-fleet uninstalled. User config (if any) was preserved at %s\n' "${CONFIG_DIR}"
  fi
  exit 0
fi

if [ -n "${LOCAL_ARCHIVE}" ] && [ -z "${CHECKSUM_FILE}" ]; then
  die_usage "--local-archive requires --checksum-file (unverified installs are refused)"
fi
if [ -z "${LOCAL_ARCHIVE}" ] && [ -n "${CHECKSUM_FILE}" ]; then
  die_usage "--checksum-file requires --local-archive"
fi

detect_target_suffix() {
  os="$(uname -s)"
  arch="$(uname -m)"

  case "${os}" in
    Linux)
      case "${arch}" in
        x86_64|amd64)  printf '%s' "x86_64-linux-musl" ;;
        aarch64|arm64) printf '%s' "aarch64-linux-musl" ;;
        *)
          die "unsupported Linux architecture '${arch}' (supported: x86_64, aarch64)"
          ;;
      esac
      ;;
    Darwin)
      case "${arch}" in
        arm64|aarch64) printf '%s' "aarch64-macos" ;;
        *)
          die "unsupported macOS architecture '${arch}' (btop-fleet supports Apple Silicon arm64 only)"
          ;;
      esac
      ;;
    *)
      die "unsupported operating system '${os}' (use install.ps1 on Windows 11 x64)"
      ;;
  esac
}

validate_release_tag() {
  tag="$1"
  case "${tag}" in
    ""|*"$NL"*|*"$CR"*|*/*|*..*)
      die "invalid release tag '${tag}'"
      ;;
  esac
  if ! printf '%s\n' "${tag}" | grep -Eq '^v[0-9A-Za-z._-]+$'; then
    die "invalid release tag '${tag}' (expected pattern ^v[0-9A-Za-z._-]+$)"
  fi
}

require_cmd() {
  command -v "$1" >/dev/null 2>&1 || die "required command '$1' is not installed"
}

download_file() {
  url="$1"
  dest="$2"
  case "${url}" in
    https://github.com/"${REPO}"/releases/download/*) ;;
    *)
      die "refusing download from untrusted URL: ${url}"
      ;;
  esac

  if command -v curl >/dev/null 2>&1; then
    curl -fsSL --proto '=https' --tlsv1.2 --retry 3 --connect-timeout 15 -o "${dest}" "${url}"
  elif command -v wget >/dev/null 2>&1; then
    wget --https-only --secure-protocol=TLSv1_2 --tries=3 --timeout=15 -qO "${dest}" "${url}"
  else
    die "neither curl nor wget is installed"
  fi
}

resolve_latest_tag() {
  latest_url="https://github.com/${REPO}/releases/latest"
  if command -v curl >/dev/null 2>&1; then
    final_url="$(curl -fsSL --proto '=https' --tlsv1.2 --retry 3 --connect-timeout 15 -o /dev/null -w '%{url_effective}' "${latest_url}")"
  elif command -v wget >/dev/null 2>&1; then
    final_url="$(wget --https-only --secure-protocol=TLSv1_2 --max-redirect=5 --spider -S "${latest_url}" 2>&1 | awk 'tolower($1)=="location:"{loc=$2} END{gsub(/\r/,"",loc); print loc}')"
  else
    die "neither curl nor wget is installed"
  fi

  prefix="https://github.com/${REPO}/releases/tag/"
  case "${final_url}" in
    "${prefix}"*)
      tag="${final_url#${prefix}}"
      tag="${tag%%\?*}"
      tag="${tag%%#*}"
      ;;
    *)
      die "could not resolve latest release tag from ${latest_url} (got '${final_url}')"
      ;;
  esac
  validate_release_tag "${tag}"
  printf '%s' "${tag}"
}

compute_sha256() {
  file="$1"
  if command -v sha256sum >/dev/null 2>&1; then
    sha256sum "${file}" | awk '{print tolower($1)}'
  elif command -v shasum >/dev/null 2>&1; then
    shasum -a 256 "${file}" | awk '{print tolower($1)}'
  elif command -v openssl >/dev/null 2>&1; then
    openssl dgst -sha256 "${file}" | awk '{print tolower($NF)}'
  else
    die "no SHA-256 tool found (expected sha256sum, shasum, or openssl)"
  fi
}

lookup_expected_sha256() {
  sums_path="$1"
  target_name="$2"

  matched_hash="$(awk -v target="${target_name}" '
    {
      sub(/\r$/, "")
      if ($0 ~ /^[[:space:]]*$/ || $0 ~ /^[[:space:]]*#/) next
      hash = tolower($1)
      rest = $0
      sub(/^[[:space:]]*[^[:space:]]+[[:space:]]+/, "", rest)
      sub(/^\*/, "", rest)
      sub(/^\.\//, "", rest)
      if (rest == target) {
        if (length(hash) != 64 || hash !~ /^[0-9a-f]+$/) {
          err = "MALFORMED"
          exit 0
        }
        if (found != "" && found != hash) {
          err = "CONFLICT"
          exit 0
        }
        found = hash
      }
    }
    END {
      if (err != "") print err
      else print found
    }
  ' "${sums_path}")"

  case "${matched_hash}" in
    "")
      die "no SHA-256 entry found for '${target_name}' in ${sums_path}"
      ;;
    MALFORMED)
      die "malformed SHA-256 entry for '${target_name}' in ${sums_path}"
      ;;
    CONFLICT)
      die "conflicting SHA-256 entries for '${target_name}' in ${sums_path}"
      ;;
  esac
  printf '%s' "${matched_hash}"
}

path_contains_dir() {
  target_dir="${1%/}"
  old_ifs="${IFS}"
  IFS=':'
  for entry in ${PATH:-}; do
    if [ "${entry%/}" = "${target_dir}" ]; then
      IFS="${old_ifs}"
      return 0
    fi
  done
  IFS="${old_ifs}"
  return 1
}

NL="$(printf '\n_')"
NL="${NL%_}"
CR="$(printf '\r')"

require_cmd tar
require_cmd awk
require_cmd grep

TARGET_SUFFIX="$(detect_target_suffix)"
TMP_DIR="$(mktemp -d "${TMPDIR:-/tmp}/btop-fleet-install.XXXXXX")"
chmod 0700 "${TMP_DIR}"

if [ -n "${LOCAL_ARCHIVE}" ]; then
  [ -f "${LOCAL_ARCHIVE}" ] || die "local archive not found: ${LOCAL_ARCHIVE}"
  [ -f "${CHECKSUM_FILE}" ] || die "checksum file not found: ${CHECKSUM_FILE}"
  ARCHIVE_NAME="$(basename -- "${LOCAL_ARCHIVE}")"
  ARCHIVE_PATH="${TMP_DIR}/${ARCHIVE_NAME}"
  SUMS_PATH="${TMP_DIR}/SHA256SUMS.txt"
  # Copy caller-supplied files into the private 0700 temp directory before hashing so
  # another writer cannot mutate the archive between SHA-256 verification and extraction.
  cp -- "${LOCAL_ARCHIVE}" "${ARCHIVE_PATH}"
  cp -- "${CHECKSUM_FILE}" "${SUMS_PATH}"
  printf 'Using local archive %s (%s)\n' "${ARCHIVE_NAME}" "${TARGET_SUFFIX}"
else
  if [ -n "${VERSION}" ]; then
    validate_release_tag "${VERSION}"
    TAG="${VERSION}"
  else
    printf 'Resolving latest release for %s...\n' "${REPO}"
    TAG="$(resolve_latest_tag)"
  fi

  ARCHIVE_NAME="${BIN_NAME}-${TAG}-${TARGET_SUFFIX}.tar.gz"
  BASE_URL="https://github.com/${REPO}/releases/download/${TAG}"
  ARCHIVE_PATH="${TMP_DIR}/${ARCHIVE_NAME}"
  SUMS_PATH="${TMP_DIR}/SHA256SUMS.txt"

  printf 'Downloading %s (%s)...\n' "${ARCHIVE_NAME}" "${TAG}"
  if ! download_file "${BASE_URL}/${ARCHIVE_NAME}" "${ARCHIVE_PATH}"; then
    die "failed to download ${ARCHIVE_NAME} for release ${TAG} (prebuilt Unix btop-fleet archives start at v0.3.0; build from source with 'cargo build --release -p btop-fleet-cli --bin btop-fleet' until v0.3.0 is tagged)"
  fi
  download_file "${BASE_URL}/SHA256SUMS.txt" "${SUMS_PATH}"
fi

EXPECTED_SHA="$(lookup_expected_sha256 "${SUMS_PATH}" "${ARCHIVE_NAME}")"
ACTUAL_SHA="$(compute_sha256 "${ARCHIVE_PATH}")"

if [ "${ACTUAL_SHA}" != "${EXPECTED_SHA}" ]; then
  die "SHA-256 mismatch for ${ARCHIVE_NAME}: expected ${EXPECTED_SHA}, got ${ACTUAL_SHA}"
fi
printf 'Verified SHA-256: %s\n' "${ACTUAL_SHA}"

# Audit archive member paths before extraction to prevent path traversal.
tar_list="${TMP_DIR}/tar-list.txt"
tar -tzf "${ARCHIVE_PATH}" > "${tar_list}"
while IFS= read -r member; do
  case "${member}" in
    /*|..|../*|*/../*|*/..)
      die "refusing unsafe archive entry path: ${member}"
      ;;
  esac
done < "${tar_list}"

EXTRACT_DIR="${TMP_DIR}/extract"
mkdir -p -- "${EXTRACT_DIR}"
tar -C "${EXTRACT_DIR}" -xzf "${ARCHIVE_PATH}"

EXTRACTED_BIN="${EXTRACT_DIR}/${BIN_NAME}"
if [ ! -f "${EXTRACTED_BIN}" ] || [ -L "${EXTRACTED_BIN}" ]; then
  die "archive did not contain expected regular file '${BIN_NAME}'"
fi

# Verify the extracted binary inside the private 0700 temp directory before writing to INSTALL_DIR.
chmod 0755 "${EXTRACTED_BIN}"
if ! VERSION_OUT="$("${EXTRACTED_BIN}" --version)"; then
  die "extracted binary failed '--version' verification; existing installation was not modified"
fi

INSTALLED_BIN="${INSTALL_DIR}/${BIN_NAME}"
if [ -d "${INSTALLED_BIN}" ]; then
  die "refusing to overwrite directory at ${INSTALLED_BIN}"
fi
if [ -e "${DATA_DIR}" ] && [ ! -d "${DATA_DIR}" ]; then
  die "refusing to overwrite non-directory at ${DATA_DIR}"
fi

mkdir -p -- "${INSTALL_DIR}"
STAGE_BIN="$(mktemp "${INSTALL_DIR}/.${BIN_NAME}.tmp.XXXXXX")"
cp -- "${EXTRACTED_BIN}" "${STAGE_BIN}"
chmod 0755 "${STAGE_BIN}"

# Populate bundled data before atomically swapping the binary so a data-dir failure
# leaves any existing working installation untouched.
mkdir -p -- "${DATA_DIR}"
for doc in LICENSE NOTICE README.md; do
  if [ -f "${EXTRACT_DIR}/${doc}" ] && [ ! -L "${EXTRACT_DIR}/${doc}" ]; then
    cp -- "${EXTRACT_DIR}/${doc}" "${DATA_DIR}/${doc}"
  fi
done
if [ "${PHYS_DATA_DIR}" != "${PHYS_CONFIG_DIR}" ] \
  && [ "${PHYS_DATA_THEMES}" != "${PHYS_CONFIG_THEMES}" ] \
  && [ -d "${EXTRACT_DIR}/themes" ] \
  && [ ! -L "${EXTRACT_DIR}/themes" ] \
  && [ ! -L "${DATA_DIR}/themes" ]; then
  mkdir -p -- "${DATA_DIR}/themes"
  for theme_file in "${EXTRACT_DIR}/themes/"*.theme; do
    if [ -f "${theme_file}" ] && [ ! -L "${theme_file}" ]; then
      cp -- "${theme_file}" "${DATA_DIR}/themes/"
    fi
  done
fi

mv -f -- "${STAGE_BIN}" "${INSTALLED_BIN}"
STAGE_BIN=""

printf 'Installed %s -> %s\n' "${VERSION_OUT}" "${INSTALLED_BIN}"
printf 'Bundled license/docs/themes -> %s\n' "${DATA_DIR}"

if ! path_contains_dir "${INSTALL_DIR}"; then
  printf '\nNote: %s is not currently in your PATH. Add it to your shell profile:\n' "${INSTALL_DIR}"
  printf '  export PATH="%s:$PATH"\n' "${INSTALL_DIR}"
fi
