#!/usr/bin/env bash
# SPDX-License-Identifier: GPL-3.0-or-later
#
# build.sh - Reproducible TinyAlpine kernel builder (Domain A / kernel).
#
# Downloads a pinned stable Linux kernel from kernel.org, verifies its
# SHA-256 against a pinned digest, generates .config from defconfig (or
# tinyconfig) plus kernel/configs/tinyalpine.config, builds bzImage and
# modules, measures sizes and packages a relocatable kernel tarball.
#
# Design goals (AGENTS.md):
#   * x86_64 only, no glibc/systemd/GTK/Qt/Electron in the produced system.
#   * ZRAM(zstd), SquashFS, loop, overlayfs, tmpfs and IKCONFIG always on.
#   * Everything large lives under a scratch directory (default /tmp/...).
#     Nothing is written into the repository.
#
# Usage:
#   ./kernel/build.sh [options]
#
#   -h, --help            Show this help.
#   -c, --check           Static readiness report (no network, no build).
#       --config-only     Download + generate .config, do not compile.
#       --download-only   Download + verify + extract, then stop.
#       --clean           Remove the scratch source/build/out trees.
#   -j, --jobs N          Parallel make jobs (default: nproc).
#       --version X.Y.Z   Kernel version (default: 6.18.67).
#       --sha256 HEX      Expected tarball SHA-256 (overrides pin/auto).
#       --base NAME       Base config: defconfig (default) or tinyconfig.
#       --mirror URL      kernel.org mirror base URL.
#       --initramfs FILE  Optional cpio initramfs to package and boot-test.
#       --qemu            Boot the result under QEMU (-m 512) if available.
#
# Environment:
#   TINYALPINE_SCRATCH        Scratch dir (default /tmp/opencode/sprint1-kernel)
#   TINYALPINE_SOURCE_DATE_EPOCH  Reproducible build timestamp (default 1735689600)
#   TINYALPINE_QEMU_TIMEOUT   QEMU boot timeout seconds (default 60)
#
# Exit codes: 0 ok, 1 runtime error, 2 usage error, 3 missing toolchain.

set -euo pipefail

# ---------------------------------------------------------------------------
# Pinned, audited stable release. 6.18.x is the series Tiny Core 17.1 ships
# (REPORT-001), so it is the coherent target for TinyAlpine.
# SHA-256 taken from https://cdn.kernel.org/pub/linux/kernel/v6.x/sha256sums.asc
# ---------------------------------------------------------------------------
DEFAULT_VERSION="6.18.67"
PINNED_SHA256_6_18_67="5101aecb9198c8153f6915b5f5186333b8e5f01b7f19ae465f39c14dc3a0a54c"

SCRIPT_DIR="$(cd "$(dirname "${BASH_SOURCE[0]}")" && pwd -P)"
FRAGMENT="$SCRIPT_DIR/configs/tinyalpine.config"

SCRATCH="${TINYALPINE_SCRATCH:-/tmp/opencode/sprint1-kernel}"
MIRROR="${TINYALPINE_MIRROR:-https://cdn.kernel.org/pub/linux/kernel}"
VERSION="$DEFAULT_VERSION"
SHA256=""
BASE_CONFIG="defconfig"
JOBS="$(nproc 2>/dev/null || echo 2)"
INITRAMFS=""
DO_QEMU=0
CHECK_ONLY=0
CONFIG_ONLY=0
DOWNLOAD_ONLY=0
DO_CLEAN=0
SOURCE_DATE_EPOCH="${TINYALPINE_SOURCE_DATE_EPOCH:-1735689600}"
ARCH="x86_64"

log()  { printf '[build] %s\n' "$*"; }
warn() { printf '[build] WARN: %s\n' "$*" >&2; }
die()  { printf '[build] ERROR: %s\n' "$*" >&2; exit 1; }

usage() {
  awk 'NR == 1 {next} /^#/ {sub(/^# ?/, ""); print; next} {exit}' "${BASH_SOURCE[0]}"
}

# ---------------------------------------------------------------------------
# Argument parsing
# ---------------------------------------------------------------------------
while [ $# -gt 0 ]; do
  case "$1" in
    -h|--help)        usage; exit 0 ;;
    -c|--check)       CHECK_ONLY=1 ;;
    --config-only)    CONFIG_ONLY=1 ;;
    --download-only)  DOWNLOAD_ONLY=1 ;;
    --clean)          DO_CLEAN=1 ;;
    -j|--jobs)        [ $# -ge 2 ] || die "--jobs needs a value"; JOBS="$2"; shift ;;
    --version)        [ $# -ge 2 ] || die "--version needs a value"; VERSION="$2"; shift ;;
    --sha256)         [ $# -ge 2 ] || die "--sha256 needs a value"; SHA256="$2"; shift ;;
    --base)           [ $# -ge 2 ] || die "--base needs a value"; BASE_CONFIG="$2"; shift ;;
    --mirror)         [ $# -ge 2 ] || die "--mirror needs a value"; MIRROR="$2"; shift ;;
    --initramfs)      [ $# -ge 2 ] || die "--initramfs needs a value"; INITRAMFS="$2"; shift ;;
    --qemu)           DO_QEMU=1 ;;
    *) die "unknown argument: $1 (try --help)" ;;
  esac
  shift
done

# Normalize derived paths.
SERIES="$(printf '%s' "$VERSION" | cut -d. -f1).x"
TARBALL="linux-${VERSION}.tar.xz"
URL="${MIRROR}/v${SERIES}/${TARBALL}"
SUMS_URL="${MIRROR}/v${SERIES}/sha256sums.asc"
SRC_DIR="$SCRATCH/src"
DL_DIR="$SCRATCH/downloads"
BUILD_DIR="$SCRATCH/build/linux-${VERSION}-tinyalpine"
OUT_DIR="$SCRATCH/out"
KDIR="$SRC_DIR/linux-${VERSION}"
STAGE="$OUT_DIR/stage"
BZIMAGE="$BUILD_DIR/arch/x86/boot/bzImage"
VMLINUX="$BUILD_DIR/vmlinux"

# ---------------------------------------------------------------------------
# Clean mode
# ---------------------------------------------------------------------------
if [ "$DO_CLEAN" -eq 1 ]; then
  log "removing scratch tree: $SCRATCH/{src,build,out,downloads}"
  rm -rf "$SCRATCH/src" "$SCRATCH/build" "$SCRATCH/out" "$SCRATCH/downloads"
  exit 0
fi

# ---------------------------------------------------------------------------
# Pinned digest helpers
# ---------------------------------------------------------------------------
pinned_sha256() {
  case "$1" in
    "6.18.67") printf '%s' "$PINNED_SHA256_6_18_67" ;;
    *) printf '' ;;
  esac
}

sha256_of() { sha256sum "$1" | awk '{print $1}'; }

is_sha256() {
  printf '%s' "$1" | grep -Eq '^[0-9a-f]{64}$'
}

# ---------------------------------------------------------------------------
# Readiness report (never touches the network)
# ---------------------------------------------------------------------------
tool_status() {
  local t
  for t in "$@"; do
    if command -v "$t" >/dev/null 2>&1; then
      printf '  %-10s OK   %s\n' "$t" "$(command -v "$t")"
    else
      printf '  %-10s MISS %s\n' "$t" ""
    fi
  done
}

check_mode() {
  local missing=0 t
  echo "TinyAlpine kernel build - static readiness report"
  echo "  version : $VERSION"
  echo "  base    : $BASE_CONFIG"
  echo "  url     : $URL"
  echo "  fragment: $FRAGMENT"
  echo "  scratch : $SCRATCH"
  echo
  echo "Required for download/verify/extract:"
  for t in curl tar xz sha256sum; do
    if command -v "$t" >/dev/null 2>&1; then
      printf '  %-10s OK\n' "$t"
    else
      printf '  %-10s MISSING\n' "$t"; missing=$((missing+1))
    fi
  done
  echo
  echo "Required for compile (make/gcc/bc/flex/bison/ld):"
  for t in make gcc ld bc flex bison; do
    if command -v "$t" >/dev/null 2>&1; then
      printf '  %-10s OK   %s\n' "$t" "$(command -v "$t")"
    else
      printf '  %-10s MISSING\n' "$t"; missing=$((missing+1))
    fi
  done
  echo
  echo "Optional (compression / boot test):"
  tool_status zstd gzip cpio depmod qemu-system-x86_64 size
  echo

  [ -f "$FRAGMENT" ] || { echo "FATAL: fragment not found: $FRAGMENT"; return 1; }
  echo "Fragment assertions:"
  for key in \
    'CONFIG_CC_OPTIMIZE_FOR_SIZE=y' \
    'CONFIG_IKCONFIG=y' \
    'CONFIG_KERNEL_ZSTD=y' \
    'CONFIG_RD_ZSTD=y' \
    'CONFIG_ZRAM=y' \
    'CONFIG_ZRAM_BACKEND_ZSTD=y' \
    'CONFIG_ZRAM_DEF_COMP="zstd"' \
    'CONFIG_TMPFS=y' \
    'CONFIG_SQUASHFS=y' \
    'CONFIG_SQUASHFS_ZSTD=y' \
    '# CONFIG_SQUASHFS_XZ is not set' \
    '# CONFIG_SQUASHFS_LZ4 is not set' \
    '# CONFIG_SQUASHFS_ZLIB is not set' \
    'CONFIG_OVERLAY_FS=y' \
    'CONFIG_BLK_DEV_LOOP=y' \
    'CONFIG_BRIDGE=m' \
    'CONFIG_VETH=m' \
    'CONFIG_TUN=m' \
    'CONFIG_NETFILTER_ADVANCED=y' \
    'CONFIG_NETFILTER_XTABLES=y' \
    'CONFIG_NETFILTER_XTABLES_LEGACY=y' \
    'CONFIG_IP_NF_IPTABLES=m' \
    'CONFIG_IP_NF_IPTABLES_LEGACY=m' \
    'CONFIG_IPV6=y' \
    'CONFIG_NETFILTER_XT_TARGET_MASQUERADE=m' \
    'CONFIG_NETFILTER_XT_MATCH_ADDRTYPE=m' \
    'CONFIG_NF_TABLES=m' \
    'CONFIG_MEMCG=y' \
    'CONFIG_BPF_SYSCALL=y' \
    'CONFIG_CGROUP_BPF=y' \
    'CONFIG_CGROUP_DEVICE=y' \
    'CONFIG_USER_NS=y' \
    'CONFIG_USB=m' \
    'CONFIG_USB_XHCI_HCD=m' \
    'CONFIG_USB_EHCI_HCD=m' \
    'CONFIG_USB_STORAGE=m' \
    'CONFIG_BT=m' \
    'CONFIG_BT_HCIBTUSB=m' \
    'CONFIG_MEDIA_SUPPORT=m' \
    'CONFIG_USB_VIDEO_CLASS=m' \
    'CONFIG_CFG80211=m' \
    'CONFIG_MAC80211=m'; do
    if grep -qxF "$key" "$FRAGMENT"; then
      printf '  OK   %s\n' "$key"
    else
      printf '  FAIL %s\n' "$key"; missing=$((missing+1))
    fi
  done

  local pin
  pin="$(pinned_sha256 "$VERSION")"
  if [ -n "$SHA256" ]; then
    is_sha256 "$SHA256" && printf '\n  sha256 (override): %s\n' "$SHA256" \
      || { printf '\n  sha256 override is not a 64-hex digest\n'; missing=$((missing+1)); }
  elif [ -n "$pin" ]; then
    printf '\n  sha256 (pinned): %s\n' "$pin"
  else
    printf '\n  sha256: not pinned for %s; will read %s\n' "$VERSION" "$SUMS_URL"
  fi

  echo
  if [ "$missing" -eq 0 ]; then
    echo "STATUS: READY (toolchain and fragment complete)"
  else
    echo "STATUS: NOT READY ($missing issue(s) above; nothing was installed)"
  fi
  return 0
}

if [ "$CHECK_ONLY" -eq 1 ]; then
  check_mode
  exit 0
fi

# ---------------------------------------------------------------------------
# Prerequisites for a real build
# ---------------------------------------------------------------------------
require_tools() {
  local missing=() t
  for t in "$@"; do
    command -v "$t" >/dev/null 2>&1 || missing+=("$t")
  done
  if [ "${#missing[@]}" -ne 0 ]; then
    printf '[build] missing required tools: %s\n' "${missing[*]}" >&2
    printf '[build] NOT installing anything (2 GB host policy). Install them on\n' >&2
    printf '[build] a build host with: apt install build-essential bc flex bison \\\n' >&2
    printf '[build]   libelf-dev libssl-dev xz-utils zstd cpio\n' >&2
    exit 3
  fi
}

# ---------------------------------------------------------------------------
# Download + verify (pinned SHA-256, optional cross-check of signed sums)
# ---------------------------------------------------------------------------
download_kernel() {
  local tarball_path="$DL_DIR/$TARBALL"
  local expected="$SHA256" tmp
  mkdir -p "$DL_DIR" "$SRC_DIR" "$OUT_DIR"

  [ -f "$FRAGMENT" ] || die "config fragment not found: $FRAGMENT"
  [ "$BASE_CONFIG" = "defconfig" ] || [ "$BASE_CONFIG" = "tinyconfig" ] \
    || die "--base must be defconfig or tinyconfig"

  if [ -z "$expected" ]; then
    expected="$(pinned_sha256 "$VERSION")"
  fi

  if [ -z "$expected" ]; then
    log "no pinned digest for $VERSION; fetching signed sums file"
    tmp="$DL_DIR/sha256sums.asc.tmp"
    curl -fsSL --retry 3 --retry-delay 2 -o "$tmp" "$SUMS_URL" \
      || die "could not fetch $SUMS_URL"
    expected="$(awk -v f="$TARBALL" '$2 == f {print $1}' "$tmp" | head -1)"
    rm -f "$tmp"
    [ -n "$expected" ] || die "no digest for $TARBALL in $SUMS_URL"
  fi
  is_sha256 "$expected" || die "invalid expected sha256: $expected"

  if [ ! -f "$tarball_path" ]; then
    log "downloading $URL"
    tmp="$tarball_path.part"
    curl -fL --retry 3 --retry-delay 2 --max-time 1800 \
      -o "$tmp" "$URL" || die "download failed: $URL"
    mv "$tmp" "$tarball_path"
  else
    log "using cached $tarball_path"
  fi

  local actual
  actual="$(sha256_of "$tarball_path")"
  [ "$actual" = "$expected" ] \
    || die "sha256 mismatch for $TARBALL (expected $expected, got $actual)"
  log "sha256 OK: $actual"

  printf '%s  %s\n' "$actual" "$TARBALL" > "$DL_DIR/$TARBALL.sha256"
}

extract_kernel() {
  local tarball_path="$DL_DIR/$TARBALL"
  [ -f "$tarball_path" ] || die "tarball missing: $tarball_path"
  if [ ! -d "$KDIR" ]; then
    log "extracting $TARBALL into $SRC_DIR"
    tar -C "$SRC_DIR" -xJf "$tarball_path" --no-same-owner \
      || die "extraction failed"
  else
    log "source tree already present: $KDIR"
  fi
  [ -f "$KDIR/Makefile" ] || die "not a kernel tree: $KDIR"
}

# ---------------------------------------------------------------------------
# Config generation + strict assertions
# ---------------------------------------------------------------------------
cfg_value() {
  # cfg_value KEY  -> value after '=' (quotes preserved) or empty
  grep -E "^$1=" "$BUILD_DIR/.config" 2>/dev/null | head -1 | cut -d= -f2- || true
}

assert_config() {
  local fail=0 entry key want got
  for entry in \
    'CONFIG_CC_OPTIMIZE_FOR_SIZE=y' \
    'CONFIG_IKCONFIG=y' \
    'CONFIG_IKCONFIG_PROC=y' \
    'CONFIG_KERNEL_ZSTD=y' \
    'CONFIG_RD_ZSTD=y' \
    'CONFIG_BLK_DEV_INITRD=y' \
    'CONFIG_SWAP=y' \
    'CONFIG_ZRAM=y' \
    'CONFIG_ZRAM_BACKEND_ZSTD=y' \
    'CONFIG_ZRAM_DEF_COMP="zstd"' \
    'CONFIG_TMPFS=y' \
    'CONFIG_DEVTMPFS=y' \
    'CONFIG_SQUASHFS=y' \
    'CONFIG_OVERLAY_FS=y' \
    'CONFIG_BLK_DEV_LOOP=y' \
    'CONFIG_EXT4_FS=y' \
    'CONFIG_NETFILTER_ADVANCED=y' \
    'CONFIG_NETFILTER_XTABLES=y' \
    'CONFIG_NETFILTER_XTABLES_LEGACY=y' \
    'CONFIG_IP_NF_IPTABLES=m' \
    'CONFIG_IP_NF_IPTABLES_LEGACY=m' \
    'CONFIG_IPV6=y' \
    'CONFIG_BRIDGE=m' \
    'CONFIG_VETH=m' \
    'CONFIG_TUN=m' \
    'CONFIG_BRIDGE_NETFILTER=m' \
    'CONFIG_IP_NF_FILTER=m' \
    'CONFIG_IP_NF_NAT=m' \
    'CONFIG_IP_NF_MANGLE=m' \
    'CONFIG_NETFILTER_XT_TARGET_MASQUERADE=m' \
    'CONFIG_NETFILTER_XT_MATCH_ADDRTYPE=m' \
    'CONFIG_NF_TABLES=m' \
    'CONFIG_NF_TABLES_INET=y' \
    'CONFIG_NFT_NAT=m' \
    'CONFIG_NFT_CT=m' \
    'CONFIG_NFT_MASQ=m' \
    'CONFIG_NFT_COMPAT=m' \
    'CONFIG_MEMCG=y' \
    'CONFIG_BPF_SYSCALL=y' \
    'CONFIG_CGROUP_BPF=y' \
    'CONFIG_CGROUP_DEVICE=y' \
    'CONFIG_USER_NS=y' \
    'CONFIG_USB=m' \
    'CONFIG_USB_EHCI_HCD=m' \
    'CONFIG_USB_EHCI_PCI=m' \
    'CONFIG_USB_XHCI_HCD=m' \
    'CONFIG_USB_XHCI_PCI=m' \
    'CONFIG_USB_STORAGE=m' \
    'CONFIG_BT=m' \
    'CONFIG_BT_HCIBTUSB=m' \
    'CONFIG_MEDIA_SUPPORT=m' \
    'CONFIG_USB_VIDEO_CLASS=m' \
    'CONFIG_CFG80211=m' \
    'CONFIG_MAC80211=m'; do
    key="${entry%%=*}"
    want="${entry#*=}"
    got="$(cfg_value "$key")"
    if [ "$got" = "$want" ]; then
      log "config OK: $entry"
    else
      warn "config MISMATCH: $key expected '$want', got '${got:-<unset>}'"
      fail=1
    fi
  done
  for entry in \
    '# CONFIG_SQUASHFS_XZ is not set' \
    '# CONFIG_SQUASHFS_LZ4 is not set' \
    '# CONFIG_SQUASHFS_ZLIB is not set'; do
    if grep -qxF "$entry" "$BUILD_DIR/.config"; then
      log "config OK: $entry"
    else
      warn "config MISMATCH: expected '$entry'"
      fail=1
    fi
  done
  if [ "$fail" -ne 0 ]; then
    warn "final .config does not satisfy the TinyAlpine invariants"
    warn "see $BUILD_DIR/.config"
    return 1
  fi
}

generate_config() {
  mkdir -p "$BUILD_DIR"
  log "base config: $BASE_CONFIG"
  make -C "$KDIR" O="$BUILD_DIR" "$BASE_CONFIG" >/dev/null \
    || die "base config '$BASE_CONFIG' failed"

  log "merging fragment: $FRAGMENT"
  "$KDIR/scripts/kconfig/merge_config.sh" -m -O "$BUILD_DIR" \
    "$BUILD_DIR/.config" "$FRAGMENT" >/dev/null \
    || die "merge_config.sh failed"

  log "resolving with olddefconfig"
  make -C "$KDIR" O="$BUILD_DIR" olddefconfig >/dev/null || \
    die "olddefconfig failed"

  assert_config || die "config invariants not met"

  # Keep a copy of the exact config used, next to the artifact.
  mkdir -p "$OUT_DIR"
  cp "$BUILD_DIR/.config" "$OUT_DIR/config-${VERSION}-${ARCH}"
}

# ---------------------------------------------------------------------------
# Build + install + measure
# ---------------------------------------------------------------------------
build_kernel() {
  export KBUILD_BUILD_USER="tinyalpine"
  export KBUILD_BUILD_HOST="tinyalpine"
  export KBUILD_BUILD_TIMESTAMP
  KBUILD_BUILD_TIMESTAMP="$(date -u -d "@$SOURCE_DATE_EPOCH" '+%Y-%m-%d %H:%M:%S UTC' 2>/dev/null || echo "2025-01-01 00:00:00 UTC")"

  log "building bzImage + modules with -j$JOBS"
  make -C "$KDIR" O="$BUILD_DIR" -j"$JOBS" bzImage modules \
    || die "kernel build failed"

  [ -f "$BZIMAGE" ] || die "bzImage not produced at $BZIMAGE"
}

install_modules() {
  rm -rf "$STAGE"
  mkdir -p "$STAGE/boot"
  log "installing modules into $STAGE"
  make -C "$KDIR" O="$BUILD_DIR" modules_install \
    INSTALL_MOD_PATH="$STAGE" >/dev/null || die "modules_install failed"

  # The effective release includes CONFIG_LOCALVERSION (e.g. "-tinyalpine"),
  # so read it from the build instead of assuming it equals $VERSION.
  local krel moddir
  krel="$(cat "$BUILD_DIR/include/config/kernel.release" 2>/dev/null || printf '%s' "$VERSION")"
  moddir="$STAGE/lib/modules/$krel"
  if command -v depmod >/dev/null 2>&1; then
    log "generating module dependency database with depmod ($krel)"
    depmod -b "$STAGE" "$krel" || die "depmod failed for $STAGE"
    [ -f "$moddir/modules.dep" ] \
      || die "depmod did not produce $moddir/modules.dep"
    log "modules.dep OK"
  elif [ "${TINYALPINE_ALLOW_NO_DEPMOD:-0}" = "1" ]; then
    warn "depmod missing; continuing due to TINYALPINE_ALLOW_NO_DEPMOD=1 (modules will not autoload)"
  else
    die "depmod missing: install kmod on the build host, or set TINYALPINE_ALLOW_NO_DEPMOD=1 to skip"
  fi

  cp "$BUILD_DIR/.config" "$STAGE/boot/config-${VERSION}-${ARCH}"
  cp "$BZIMAGE" "$STAGE/boot/bzImage"
  [ -f "$BUILD_DIR/System.map" ] && cp "$BUILD_DIR/System.map" "$STAGE/boot/System.map"
}

measure() {
  local ko_count ko_bytes bz vmlinux_size total stage_bytes text=0 data=0 bss=0
  local metrics="$OUT_DIR/metrics.txt"
  bz="$(stat -c '%s' "$BZIMAGE")"
  vmlinux_size="$(stat -c '%s' "$VMLINUX" 2>/dev/null || echo 0)"
  ko_count="$(find "$STAGE/lib/modules" -type f -name '*.ko*' 2>/dev/null | wc -l)"
  ko_bytes="$(du -sb "$STAGE/lib/modules" 2>/dev/null | cut -f1)"
  stage_bytes="$(du -sb "$STAGE" 2>/dev/null | cut -f1)"
  total="$(du -sb "$BUILD_DIR" 2>/dev/null | cut -f1)"

  if command -v size >/dev/null 2>&1 && [ -f "$VMLINUX" ]; then
    # text data bss dec hex filename
    read -r text data bss _ _ _ < <(size "$VMLINUX" | tail -1) || true
  fi

  {
    echo "TinyAlpine kernel build metrics"
    echo "version            : $VERSION"
    echo "arch               : $ARCH"
    echo "base_config        : $BASE_CONFIG"
    echo "localversion       : $(cfg_value CONFIG_LOCALVERSION)"
    echo "bzImage_bytes      : $bz"
    echo "vmlinux_bytes      : $vmlinux_size"
    echo "vmlinux_text       : ${text:-0}"
    echo "vmlinux_data       : ${data:-0}"
    echo "vmlinux_bss        : ${bss:-0}"
    echo "modules_count      : $ko_count"
    echo "modules_bytes      : ${ko_bytes:-0}"
    echo "stage_bytes        : ${stage_bytes:-0}"
    echo "buildtree_bytes    : ${total:-0}"
    echo "zram_def_comp      : $(cfg_value CONFIG_ZRAM_DEF_COMP)"
    echo "cc_optimize        : $(cfg_value CONFIG_CC_OPTIMIZE_FOR_SIZE)"
    echo "kernel_compression : $(cfg_value CONFIG_KERNEL_ZSTD)"
  } | tee "$metrics"

  echo
  printf '  %-20s %12s\n' "bzImage" "$bz B"
  printf '  %-20s %12s\n' "vmlinux" "$vmlinux_size B"
  printf '  %-20s %12s\n' "modules (*.ko*)" "$ko_count files / ${ko_bytes:-0} B"
  printf '  %-20s %12s\n' "staged tree" "${stage_bytes:-0} B"
  echo "  metrics: $metrics"
}

package() {
  local name="tinyalpine-kernel-${VERSION}-${ARCH}.tar.zst"
  local out="$OUT_DIR/$name"
  log "packaging $out"
  if tar --zstd -C "$STAGE" -cf "$out" . 2>/dev/null; then
    :
  else
    warn "tar --zstd unavailable; falling back to gzip"
    name="tinyalpine-kernel-${VERSION}-${ARCH}.tar.gz"
    out="$OUT_DIR/$name"
    tar -C "$STAGE" -czf "$out" .
  fi
  ( cd "$OUT_DIR" && sha256sum "$name" > "$name.sha256" )
  log "package sha256: $(cut -d' ' -f1 "$out.sha256")"
  printf 'ARTIFACT=%s\n' "$out" >> "$OUT_DIR/metrics.txt"
}

qemu_boot() {
  local logf="$OUT_DIR/qemu-boot.log"

  if ! command -v qemu-system-x86_64 >/dev/null 2>&1; then
    warn "qemu-system-x86_64 not installed; skipping boot test"
    return 0
  fi
  [ -f "$BZIMAGE" ] || { warn "no bzImage; skipping boot test"; return 0; }

  local args=(-m 512 -smp 2 -kernel "$BZIMAGE" -nographic -no-reboot
              -append "console=ttyS0 earlyprintk=serial panic=-1 loglevel=7")
  if [ -n "$INITRAMFS" ] && [ -f "$INITRAMFS" ]; then
    args+=(-initrd "$INITRAMFS")
  else
    warn "no --initramfs given; QEMU will panic at 'no root device' (expected)"
  fi

  log "booting under QEMU (-m 512, timeout ${TINYALPINE_QEMU_TIMEOUT:-60}s)"
  timeout "${TINYALPINE_QEMU_TIMEOUT:-60}" \
    qemu-system-x86_64 "${args[@]}" >"$logf" 2>&1 || true
  log "QEMU log: $logf"
  grep -m1 'Linux version' "$logf" || warn "no 'Linux version' line captured"
}

# ---------------------------------------------------------------------------
# Main
# ---------------------------------------------------------------------------
# Download-only only needs the transfer/verify tools; compiling needs the
# full toolchain (and never installs it on a memory-constrained host).
require_tools curl tar xz sha256sum
if [ -n "$SHA256" ] && ! is_sha256 "$SHA256"; then
  die "invalid --sha256 digest (expected 64 lowercase hex chars)"
fi

download_kernel

if [ "$DOWNLOAD_ONLY" -eq 1 ]; then
  log "download-only requested; stopping"
  exit 0
fi

require_tools make gcc ld bc flex bison
extract_kernel
generate_config

if [ "$CONFIG_ONLY" -eq 1 ]; then
  log "config-only requested; stopping at $BUILD_DIR/.config"
  exit 0
fi

build_kernel
install_modules
measure
package

if [ "$DO_QEMU" -eq 1 ]; then
  qemu_boot
fi

log "done. Artifacts under $OUT_DIR"
