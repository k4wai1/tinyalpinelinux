#!/usr/bin/env bash
# SPDX-License-Identifier: GPL-3.0-or-later
#
# e2e-server-qemu.sh - Stage 5 server certification E2E on real QEMU + KVM.
#
# Boots the hybrid ISO directly (no external -kernel/-initrd) in three ways:
#   1. BIOS functional boot (-m 256M): SSH via hostfwd + 9p hostshare, idle
#      RAM < 32 MB with network+SSH up, clean module set, on-demand load/unload
#      of bluetooth/camera/audio/cifs/nfs/docker, real tiny-apk HTTPS update.
#   2. UEFI boot with OVMF pflash (readonly CODE + writable VARS copy): SSH and
#      server-mode markers.
#   3. Cold USB persistence: two sequential boot/poweroff cycles of a variant
#      ISO whose baked cmdline carries tinyalpine.persist=UUID=<uuid>, with a
#      real ext4 image attached as usb-storage behind qemu-xhci. Boot 1 writes
#      files and runs tiny-apk update/add over HTTPS; boot 2 proves they
#      survived without any save flag.
#
# One QEMU at a time, always under `timeout`, never with `-kernel`.
#
# Environment:
#   TINYALPINE_STAGE5  work dir (default /home/usb/tmp/stage05)
#   ISO                server ISO (default $WORKDIR/iso/tinyalpine-server-x86_64.iso)
#   PERSIST_ISO        variant ISO with tinyalpine.persist=UUID=... in cmdline
#   PERSIST_IMG        raw ext4 image (MBR partition 1) for USB persistence
#   PERSIST_UUID       UUID baked in PERSIST_ISO / PERSIST_IMG
#   SHARE              host dir exported as 9p hostshare (ssh/id_ed25519,
#                      ssh/authorized_keys)
#   CORE_DIR           host release dir for guest binary hash comparison
#   OUT                evidence dir (default $WORKDIR/evidence/e2e)
#   MEM                guest RAM in MB (default 256)
#   BOOT_TIMEOUT       per-boot qemu timeout seconds (default 180)
#   TA_ALLOW_LOW_MEM=1 skip the host free-memory guard
#
# Exit codes: 0 all assertions passed, 1 failure, 2 usage/environment error,
#             4 another QEMU is already running.

set -euo pipefail

SCRIPT_DIR="$(cd "$(dirname "${BASH_SOURCE[0]}")" && pwd -P)"
ROOT="$(cd "$SCRIPT_DIR/.." && pwd -P)"
# shellcheck source=../kernel/lib/iso-check.sh
. "$ROOT/kernel/lib/iso-check.sh"

WORKDIR=${TINYALPINE_STAGE5:-/home/usb/tmp/stage05}
ISO=${ISO:-$WORKDIR/iso/tinyalpine-server-x86_64.iso}
PERSIST_ISO=${PERSIST_ISO:-$WORKDIR/iso-variants/tinyalpine-server-persist-x86_64.iso}
PERSIST_IMG=${PERSIST_IMG:-$WORKDIR/usb/persist.img}
PERSIST_UUID=${PERSIST_UUID:-$(cat "$WORKDIR/usb/persist.uuid" 2>/dev/null || true)}
SHARE=${SHARE:-$WORKDIR/share}
CORE_DIR=${CORE_DIR:-$WORKDIR/binaries/core-rs/target/x86_64-unknown-linux-musl/release}
OUT=${OUT:-$WORKDIR/evidence/e2e}
MEM=${MEM:-256}
BOOT_TIMEOUT=${BOOT_TIMEOUT:-180}
KEY="$SHARE/ssh/id_ed25519"

mkdir -p "$OUT"

PASS=0
FAIL=0
FAILED=0
ok()   { PASS=$((PASS + 1)); printf 'ok   %s\n' "$1"; }
bad()  { FAIL=$((FAIL + 1)); FAILED=1; printf 'FAIL %s\n' "$1"; }
die()  { printf 'ERROR: %s\n' "$1" >&2; exit "${2:-2}"; }

QEMU_PID=""
cleanup() {
    stop_qemu
}
trap cleanup EXIT

stop_qemu() {
    if [ -n "$QEMU_PID" ] || pgrep -f '^qemu-system-x86_64' >/dev/null 2>&1; then
        pkill -TERM -f '^qemu-system-x86_64' 2>/dev/null || true
        local i
        for i in $(seq 1 20); do
            pgrep -f '^qemu-system-x86_64' >/dev/null 2>&1 || break
            sleep 0.5
        done
        pkill -KILL -f '^qemu-system-x86_64' 2>/dev/null || true
    fi
    if [ -n "$QEMU_PID" ]; then
        wait "$QEMU_PID" 2>/dev/null || true
    fi
    QEMU_PID=""
}

require_env() {
    command -v qemu-system-x86_64 >/dev/null 2>&1 || die "qemu-system-x86_64 not found"
    command -v ssh >/dev/null 2>&1 || die "ssh not found"
    [ -r /dev/kvm ] || die "/dev/kvm not accessible"
    [ -f "$ISO" ] || die "ISO not found: $ISO"
    [ -f "$CORE_DIR/init" ] || die "CORE_DIR/init not found: $CORE_DIR"
    for bin in init tiny-apk tiny-net tiny-persist tiny-sys tiny-mod-trigger; do
        [ -f "$CORE_DIR/$bin" ] || die "CORE_DIR binary missing: $CORE_DIR/$bin"
    done
    [ -f "$KEY" ] || die "SSH private key not found: $KEY"
    [ -f "$SHARE/ssh/authorized_keys" ] || die "authorized_keys not found in $SHARE/ssh"
    if [ "${TA_ALLOW_LOW_MEM:-0}" != 1 ]; then
        local avail
        avail=$(free -m | awk '/^Mem:/{print $7}')
        [ -n "$avail" ] && [ "$avail" -ge 350 ] || \
            die "host low memory (${avail:-?}MB available); set TA_ALLOW_LOW_MEM=1 to override" 3
    fi
    if pgrep -f '^qemu-system-x86_64' >/dev/null 2>&1; then
        die "another QEMU is already running" 4
    fi
}

ssh_guest() {
    local port="$1"
    shift
    ssh -i "$KEY" \
        -o IdentitiesOnly=yes \
        -o StrictHostKeyChecking=no \
        -o UserKnownHostsFile=/dev/null \
        -o BatchMode=yes \
        -o ConnectTimeout=3 \
        -o LogLevel=ERROR \
        -p "$port" root@127.0.0.1 "$@"
}

qemu_start() { # serial err mon port extra...
    local serial="$1" err="$2" mon="$3" port="$4"
    shift 4
    stop_qemu
    rm -f "$serial" "$err" "$mon"
    timeout --signal=TERM --kill-after=15 "$BOOT_TIMEOUT" \
        qemu-system-x86_64 -machine q35 -enable-kvm -cpu host -smp 2 -m "$MEM" \
        -display none -serial "file:$serial" \
        -monitor "unix:$mon,server,nowait" -no-reboot \
        -device virtio-net-pci,netdev=n0 \
        -netdev "user,id=n0,hostfwd=tcp:127.0.0.1:$port-:22" \
        -virtfs "local,path=$SHARE,mount_tag=hostshare,security_model=none,readonly=on" \
        "$@" >"$err" 2>&1 &
    QEMU_PID=$!
}

wait_ssh() { # port serial_log
    local port="$1" log="$2" i
    for i in $(seq 1 90); do
        if ssh_guest "$port" true >/dev/null 2>&1; then
            return 0
        fi
        if [ -f "$log" ] && grep -qE 'Kernel panic|Attempted to kill init' "$log"; then
            echo "PANIC detected in $log" >&2
            return 1
        fi
        if [ -n "$QEMU_PID" ] && ! kill -0 "$QEMU_PID" 2>/dev/null; then
            echo "QEMU exited before SSH became reachable ($log)" >&2
            return 1
        fi
        sleep 1
    done
    return 1
}

wait_serial_marker() { # log marker [tries]
    local log="$1" marker="$2" tries="${3:-30}" i
    for i in $(seq 1 "$tries"); do
        if [ -f "$log" ] && grep -qF -- "$marker" "$log"; then
            return 0
        fi
        sleep 1
    done
    return 1
}

poweroff_guest() { # port
    local port="$1" i
    ssh_guest "$port" 'sync; poweroff -f' >/dev/null 2>&1 || true
    for i in $(seq 1 30); do
        if [ -n "$QEMU_PID" ] && ! kill -0 "$QEMU_PID" 2>/dev/null; then
            break
        fi
        if ! pgrep -f '^qemu-system-x86_64' >/dev/null 2>&1; then
            break
        fi
        sleep 0.5
    done
    stop_qemu
}

assert_serial() { # log markers...
    local log="$1"
    shift
    local marker
    for marker in "$@"; do
        if grep -qF -- "$marker" "$log"; then
            ok "serial: $marker"
        else
            bad "serial missing marker: $marker ($log)"
        fi
    done
}

assert_no_panic() { # log label
    if grep -qE 'Kernel panic|Attempted to kill init' "$1"; then
        bad "$2: panic in serial log"
    else
        ok "$2: no kernel panic"
    fi
}

run_guest_script() { # port script log
    local port="$1" script="$2" log="$3"
    set +e
    ssh_guest "$port" sh -s <"$script" 2>&1 | tee "$log"
    local rc=${PIPESTATUS[0]}
    set -e
    return "$rc"
}

# ---------------------------------------------------------------------------
# 1. Static hybrid ISO checks
# ---------------------------------------------------------------------------
static_checks() {
    local iso="$1" size
    size=$(stat -c '%s' "$iso")
    if [ "$(od -An -c -j 32769 -N5 "$iso" | tr -d ' \n')" = "CD001" ]; then
        ok "ISO9660 signature"
    else
        bad "ISO9660 signature missing"
    fi
    if [ "$(od -An -tx1 -j 510 -N2 "$iso" | tr -d ' \n')" = "55aa" ]; then
        ok "MBR 0x55AA hybrid signature"
    else
        bad "MBR 0x55AA hybrid signature missing"
    fi
    if ta_iso_check_hybrid "$iso" "$size"; then
        ok "El Torito BIOS+UEFI structure"
    else
        bad "El Torito BIOS+UEFI structure"
    fi
    if [ -f "$iso.sha256" ]; then
        if (cd "$(dirname "$iso")" && sha256sum -c "$(basename "$iso").sha256" >/dev/null); then
            ok "ISO matches .sha256 sidecar"
        else
            bad "ISO does not match .sha256 sidecar"
        fi
    fi
    sha256sum "$iso" | tee "$OUT/iso.sha256"
}

# ---------------------------------------------------------------------------
# 2. BIOS functional boot
# ---------------------------------------------------------------------------
run_bios() {
    local serial="$OUT/bios-serial.log" err="$OUT/bios-qemu.err"
    local mon="$OUT/bios-monitor.sock" port=22322
    local script="$OUT/bios-guest.sh" log="$OUT/bios-ssh.log"

    qemu_start "$serial" "$err" "$mon" "$port" \
        -cdrom "$ISO" -boot d \
        -device intel-hda -device hda-duplex

    if wait_ssh "$port" "$serial"; then
        ok "BIOS: SSH reachable over hostfwd"
    else
        bad "BIOS: SSH did not come up"
        tail -40 "$serial" | sed 's/^/     /' || true
        stop_qemu
        return
    fi
    wait_serial_marker "$serial" "CONSOLE_SHELL_READY" || true

    cat >"$script" <<'GUEST'
set +e
fail=0
need() { echo "FAIL: $*"; fail=1; }
okg()  { echo "PASS: $*"; }

sleep 2
echo "=== identity ==="
uname -a
cat /proc/cmdline
grep -q 'tinyalpine.mode=server' /proc/cmdline && echo "CMDLINE_SERVER_MODE_OK" || need "cmdline lacks tinyalpine.mode=server"
echo "MODE_FILE=$(cat /etc/tinyalpine/mode 2>/dev/null || echo none)"

echo "=== idle RAM (network + SSH up, before module/apk work) ==="
grep -E '^(MemTotal|MemFree|MemAvailable|Buffers|Cached|SReclaimable|Shmem):' /proc/meminfo
free -k
free -m
used_kb=$(awk '/^MemTotal:/{t=$2} /^MemFree:/{f=$2} /^Buffers:/{b=$2} /^Cached:/{c=$2} /^SReclaimable:/{s=$2} END{print t-f-b-c-s}' /proc/meminfo)
used_free_m=$(free -m | awk '/^Mem:/{print $3}')
echo "IDLE_USED_KB=$used_kb"
echo "IDLE_FREE_USED_MB=$used_free_m"
if [ "$used_kb" -lt 32768 ]; then
    echo "IDLE_RAM_OK ($used_kb kB < 32768 kB)"
else
    need "idle RAM used ${used_kb} kB >= 32768 kB"
fi
if [ "$used_free_m" -lt 32 ]; then
    echo "IDLE_RAM_FREE_OK (${used_free_m} MiB < 32 MiB)"
else
    need "free -m used ${used_free_m} MiB >= 32 MiB"
fi

echo "=== binary hashes ==="
sha256sum /sbin/init /usr/sbin/tiny-apk /usr/sbin/tiny-net \
    /usr/sbin/tiny-persist /usr/sbin/tiny-sys /usr/sbin/tiny-mod-trigger

echo "=== protected paths ==="
ls -l /sbin/modprobe /usr/lib/kmod/modprobe /sbin/modprobe-ta 2>&1
readlink /sbin/modprobe
readlink /usr/lib/kmod/modprobe
[ "$(readlink /sbin/modprobe)" = "modprobe-ta" ] && echo "MODPROBE_WRAPPER_OK" || need "/sbin/modprobe -> modprobe-ta"
[ "$(readlink /usr/lib/kmod/modprobe)" = "../../sbin/modprobe-ta" ] && echo "KMOD_MODPROBE_WRAPPER_OK" || need "/usr/lib/kmod/modprobe -> modprobe-ta"
[ -x /sbin/modprobe-ta ] && echo "MODPROBE_TA_OK" || need "modprobe-ta missing"
[ -s /etc/tinyalpine/module-exclusions.conf ] && echo "EXCLUSIONS_CONF_OK" || need "module-exclusions.conf missing"
ko_count=$(find /lib/modules -name '*.ko.zst' 2>/dev/null | wc -l)
echo "KO_ZST_COUNT=$ko_count"
[ "$ko_count" -gt 100 ] && echo "KO_ZST_OK" || need "too few .ko.zst modules ($ko_count)"

echo "=== clean boot modules (nothing heavy at boot) ==="
boot_mods=$(awk '{print $1}' /proc/modules)
echo "BOOT_MODULES=$boot_mods"
bad_mods=""
for pat in '^snd' '^soundcore$' '^bridge$' '^veth$' '^btusb$' '^bluetooth$' '^uvcvideo$' '^cifs$' '^nfs$'; do
    if printf '%s\n' "$boot_mods" | grep -qE "$pat"; then
        bad_mods="$bad_mods $pat"
    fi
done
if [ -z "$bad_mods" ]; then
    echo "CLEAN_BOOT_MODULES_OK"
else
    need "unexpected boot modules:$bad_mods"
fi

echo "=== on-demand module load/unload ==="
for class in bluetooth camera audio cifs nfs docker; do
    echo "--- $class load ---"
    tiny-mod-trigger trigger "$class"
    rc=$?
    [ "$rc" -eq 0 ] && echo "TRIGGER_${class}_LOAD_RC_OK" || need "trigger $class load rc=$rc"
    mods=$(awk '{print $1}' /proc/modules)
    echo "MODULES_AFTER_LOAD_${class}=$mods"
    case "$class" in
        bluetooth)
            printf '%s\n' "$mods" | grep -qw btusb && printf '%s\n' "$mods" | grep -qw bluetooth \
                && echo "LOAD_${class}_OK" || need "bluetooth modules not loaded" ;;
        camera)
            printf '%s\n' "$mods" | grep -qw uvcvideo \
                && echo "LOAD_${class}_OK" || need "uvcvideo not loaded" ;;
        audio)
            printf '%s\n' "$mods" | grep -qw snd && printf '%s\n' "$mods" | grep -qw snd_hda_intel \
                && echo "LOAD_${class}_OK" || need "audio/snd_hda_intel not loaded" ;;
        cifs)
            printf '%s\n' "$mods" | grep -qw cifs \
                && echo "LOAD_${class}_OK" || need "cifs not loaded" ;;
        nfs)
            printf '%s\n' "$mods" | grep -qw nfs \
                && echo "LOAD_${class}_OK" || need "nfs not loaded" ;;
        docker)
            printf '%s\n' "$mods" | grep -qw bridge && printf '%s\n' "$mods" | grep -qw veth \
                && echo "LOAD_${class}_OK" || need "docker modules not loaded" ;;
    esac

    echo "--- $class unload ---"
    tiny-mod-trigger trigger "$class" --unload
    rc=$?
    [ "$rc" -eq 0 ] && echo "TRIGGER_${class}_UNLOAD_RC_OK" || need "trigger $class unload rc=$rc"
    mods=$(awk '{print $1}' /proc/modules)
    echo "MODULES_AFTER_UNLOAD_${class}=$mods"
    case "$class" in
        bluetooth)
            if printf '%s\n' "$mods" | grep -qE '^(btusb|bluetooth)$'; then
                need "bluetooth still loaded"
            else
                echo "UNLOAD_${class}_OK"
            fi ;;
        camera)
            if printf '%s\n' "$mods" | grep -qw uvcvideo; then
                need "uvcvideo still loaded"
            else
                echo "UNLOAD_${class}_OK"
            fi ;;
        audio)
            if printf '%s\n' "$mods" | grep -qE '^(snd.*|soundcore)$'; then
                need "audio modules still loaded"
            else
                echo "UNLOAD_${class}_OK"
            fi ;;
        cifs)
            if printf '%s\n' "$mods" | grep -qw cifs; then
                need "cifs still loaded"
            else
                echo "UNLOAD_${class}_OK"
            fi ;;
        nfs)
            if printf '%s\n' "$mods" | grep -qw nfs; then
                need "nfs still loaded"
            else
                echo "UNLOAD_${class}_OK"
            fi ;;
        docker)
            if printf '%s\n' "$mods" | grep -qE '^(bridge|veth|nf_nat|nf_conntrack|xt_conntrack|xt_MASQUERADE)$'; then
                need "docker modules still loaded"
            else
                echo "UNLOAD_${class}_OK"
            fi ;;
    esac
done

echo "=== tiny-apk real HTTPS ==="
timeout 120 tiny-apk update >/tmp/apk-update.out 2>&1
rc=$?
cat /tmp/apk-update.out
if [ "$rc" -eq 0 ] && grep -q 'firma: verificada' /tmp/apk-update.out; then
    echo "TINYAPK_UPDATE_OK"
else
    need "tiny-apk update rc=$rc"
fi
timeout 60 tiny-apk info tzdata >/tmp/apk-info.out 2>&1
rc=$?
if [ "$rc" -eq 0 ] && grep -qi 'tzdata' /tmp/apk-info.out; then
    echo "TINYAPK_INFO_OK"
else
    cat /tmp/apk-info.out
    need "tiny-apk info tzdata rc=$rc"
fi

echo "BIOS_GUEST_DONE fail=$fail"
exit "$fail"
GUEST

    if run_guest_script "$port" "$script" "$log"; then
        ok "BIOS: guest assertions passed"
    else
        bad "BIOS: guest assertions failed (see $log)"
    fi

    assert_serial "$serial" \
        "BOOT_TEXT_OK" "BOOT_MODE=server" "WIFI_DISABLED: mode=server" \
        "SOUND_DISABLED: mode=server" "DHCP_OK:" "SSHD_STARTED" \
        "CONSOLE_SHELL_READY"
    assert_no_panic "$serial" "BIOS"

    local bin guest_hash host_hash mismatch=0
    for bin in init tiny-apk tiny-net tiny-persist tiny-sys tiny-mod-trigger; do
        guest_hash=$(awk -v n="$bin" '$2 ~ ("/" n "$") {print $1}' "$log" | tail -1)
        host_hash=$(sha256sum "$CORE_DIR/$bin" | awk '{print $1}')
        if [ -z "$guest_hash" ] || [ "$guest_hash" != "$host_hash" ]; then
            bad "guest hash mismatch for $bin (guest=${guest_hash:-missing} host=$host_hash)"
            mismatch=1
        fi
    done
    [ "$mismatch" -eq 0 ] && ok "guest binary SHA-256 hashes match host CI artifacts"

    poweroff_guest "$port"
}

# ---------------------------------------------------------------------------
# 3. UEFI boot with OVMF pflash
# ---------------------------------------------------------------------------
run_uefi() {
    local ovmf_code="" ovmf_vars="" f
    for f in /usr/share/OVMF/OVMF_CODE_4M.fd /usr/share/OVMF/OVMF_CODE.fd \
             /usr/share/edk2/ovmf/OVMF_CODE.fd /usr/share/edk2/x64/OVMF_CODE.fd; do
        [ -f "$f" ] && { ovmf_code="$f"; break; }
    done
    for f in /usr/share/OVMF/OVMF_VARS_4M.fd /usr/share/OVMF/OVMF_VARS.fd \
             /usr/share/edk2/ovmf/OVMF_VARS.fd /usr/share/edk2/x64/OVMF_VARS.fd; do
        [ -f "$f" ] && { ovmf_vars="$f"; break; }
    done
    if [ -z "$ovmf_code" ] || [ -z "$ovmf_vars" ]; then
        bad "UEFI: OVMF firmware not found"
        return
    fi
    local serial="$OUT/uefi-serial.log" err="$OUT/uefi-qemu.err"
    local mon="$OUT/uefi-monitor.sock" port=22323
    local vars="$OUT/OVMF_VARS.fd" script="$OUT/uefi-guest.sh" log="$OUT/uefi-ssh.log"
    cp "$ovmf_vars" "$vars"

    qemu_start "$serial" "$err" "$mon" "$port" \
        -drive "if=pflash,format=raw,readonly=on,file=$ovmf_code" \
        -drive "if=pflash,format=raw,file=$vars" \
        -cdrom "$ISO" -boot d

    if wait_ssh "$port" "$serial"; then
        ok "UEFI: SSH reachable over hostfwd"
    else
        bad "UEFI: SSH did not come up"
        tail -40 "$serial" | sed 's/^/     /' || true
        stop_qemu
        return
    fi
    wait_serial_marker "$serial" "CONSOLE_SHELL_READY" || true

    cat >"$script" <<'GUEST'
set +e
fail=0
need() { echo "FAIL: $*"; fail=1; }
sleep 2
echo "=== identity ==="
uname -a
cat /proc/cmdline
grep -q 'tinyalpine.mode=server' /proc/cmdline && echo "UEFI_CMDLINE_SERVER_MODE_OK" || need "cmdline lacks tinyalpine.mode=server"
echo "=== idle RAM ==="
grep -E '^(MemTotal|MemFree|Buffers|Cached|SReclaimable):' /proc/meminfo
free -k
used_kb=$(awk '/^MemTotal:/{t=$2} /^MemFree:/{f=$2} /^Buffers:/{b=$2} /^Cached:/{c=$2} /^SReclaimable:/{s=$2} END{print t-f-b-c-s}' /proc/meminfo)
echo "UEFI_IDLE_USED_KB=$used_kb"
[ "$used_kb" -lt 32768 ] && echo "UEFI_IDLE_RAM_OK" || need "UEFI idle RAM ${used_kb} kB >= 32768 kB"
printf '%s\n' "$(awk '{print $1}' /proc/modules)" | grep -qE '^(snd|bridge|veth|btusb|bluetooth|uvcvideo|cifs|nfs)' \
    && need "UEFI boot loaded unexpected modules" || echo "UEFI_CLEAN_MODULES_OK"
echo "UEFI_SSH_OK"
exit "$fail"
GUEST

    if run_guest_script "$port" "$script" "$log"; then
        ok "UEFI: guest assertions passed"
    else
        bad "UEFI: guest assertions failed (see $log)"
    fi

    assert_serial "$serial" "BOOT_TEXT_OK" "BOOT_MODE=server" "DHCP_OK:" "SSHD_STARTED"
    assert_no_panic "$serial" "UEFI"
    poweroff_guest "$port"
}

# ---------------------------------------------------------------------------
# 4. Cold USB persistence with tinyalpine.persist=UUID=<uuid>
# ---------------------------------------------------------------------------
run_persistence() {
    [ -f "$PERSIST_ISO" ] || { bad "persistence: variant ISO missing: $PERSIST_ISO"; return; }
    [ -f "$PERSIST_IMG" ] || { bad "persistence: USB image missing: $PERSIST_IMG"; return; }
    [ -n "$PERSIST_UUID" ] || { bad "persistence: PERSIST_UUID missing"; return; }
    local serial1="$OUT/persist-boot1-serial.log" err1="$OUT/persist-boot1-qemu.err"
    local mon1="$OUT/persist-boot1-monitor.sock" port=22324
    local token="PERSIST-$(date +%s)-$$"
    local script1="$OUT/persist-boot1-guest.sh" log1="$OUT/persist-boot1-ssh.log"
    echo "$token" >"$OUT/persist-token.txt"

    qemu_start "$serial1" "$err1" "$mon1" "$port" \
        -cdrom "$PERSIST_ISO" -boot d \
        -device qemu-xhci \
        -device usb-storage,drive=usbdisk \
        -drive "if=none,id=usbdisk,file=$PERSIST_IMG,format=raw"

    if wait_ssh "$port" "$serial1"; then
        ok "persist boot1: SSH reachable"
    else
        bad "persist boot1: SSH did not come up"
        tail -40 "$serial1" | sed 's/^/     /' || true
        stop_qemu
        return
    fi
    wait_serial_marker "$serial1" "CONSOLE_SHELL_READY" || true

    cat >"$script1" <<'GUEST'
set +e
fail=0
need() { echo "FAIL: $*"; fail=1; }
TOKEN="@PERSIST_TOKEN@"
echo "=== persistence mount ==="
cat /proc/cmdline
grep -q 'tinyalpine.persist=UUID=@PERSIST_UUID@' /proc/cmdline \
    && echo "PERSIST_CMDLINE_OK" || need "cmdline lacks persist UUID"
mount | grep 'on /run/tinyalpine/persist type ext4' && echo "PERSIST_MOUNT_OK" || need "persist ext4 not mounted"
grep -q 'upperdir=/run/tinyalpine/persist/upper' /proc/mounts \
    && echo "PERSIST_OVERLAY_UPPER_OK" || need "overlay upper is not on persistence"

echo "=== persisted cmdline exclusions ==="
grep -qx 'cifs' /etc/tinyalpine/module-exclusions.conf \
    && echo "CMDLINE_EXCLUDE_PERSISTED_OK" || need "cifs missing from module-exclusions.conf"
tiny-mod-trigger trigger cifs >/tmp/exclude-cifs.out 2>&1
rc=$?
cat /tmp/exclude-cifs.out
if [ "$rc" -eq 3 ] && ! grep -qw cifs /proc/modules; then
    echo "EXCLUDED_CIFS_RC3_OK"
else
    need "cifs exclusion not enforced (rc=$rc)"
fi

echo "=== write persistent state ==="
echo "$TOKEN" > /root/e2e-persist-proof.txt
echo "$TOKEN" > /run/tinyalpine/persist/direct-proof.txt
sync
echo "PERSIST_TOKEN_WRITTEN=$TOKEN"

echo "=== real tiny-apk HTTPS update + add into persistent disk ==="
ln -sfn /run/tinyalpine/persist /mnt/persist
mkdir -p /mnt/persist/apkroot/etc/apk /mnt/persist/cache /mnt/persist/stage /mnt/persist/state
: > /mnt/persist/apkroot/etc/apk/world
timeout 120 tiny-apk update --cache /mnt/persist/cache >/tmp/apk-update.out 2>&1
rc=$?
cat /tmp/apk-update.out
if [ "$rc" -eq 0 ] && grep -q 'firma: verificada' /tmp/apk-update.out; then
    echo "TINYAPK_UPDATE_OK"
else
    need "tiny-apk update rc=$rc"
fi
timeout 180 tiny-apk add \
    --root /mnt/persist/apkroot \
    --cache /mnt/persist/cache \
    --stage /mnt/persist/stage \
    --state /mnt/persist/state \
    --repo https://dl-cdn.alpinelinux.org/alpine/v3.22/main \
    tzdata >/tmp/apk-add.out 2>&1
rc=$?
cat /tmp/apk-add.out
if [ "$rc" -eq 0 ] && grep -q 'imagen' /tmp/apk-add.out; then
    echo "TINYAPK_ADD_OK"
else
    need "tiny-apk add rc=$rc"
fi
grep -qx 'tzdata' /mnt/persist/apkroot/etc/apk/world && echo "PERSIST_WORLD_OK" || need "world lacks tzdata"
find /mnt/persist/cache/layers -name 'tzdata*' | grep -q . && echo "PERSIST_LAYER_OK" || need "tzdata layer image missing"
sync
echo "PERSIST_BOOT1_DONE fail=$fail"
exit "$fail"
GUEST
    sed -i \
        -e "s/@PERSIST_TOKEN@/$token/g" \
        -e "s/@PERSIST_UUID@/$PERSIST_UUID/g" \
        "$script1"

    if run_guest_script "$port" "$script1" "$log1"; then
        ok "persist boot1: guest assertions passed"
    else
        bad "persist boot1: guest assertions failed (see $log1)"
    fi
    assert_serial "$serial1" "mounted persistence" "USB_PERSIST_HOOK_SKIPPED" "CMDLINE_EXCLUDE: cifs"
    if grep -qF 'USB_PERSIST_COLD_FAIL' "$serial1"; then
        bad "persist boot1: legacy USB hook attempted to run"
    else
        ok "persist boot1: legacy USB hook skipped"
    fi
    assert_no_panic "$serial1" "persist boot1"
    poweroff_guest "$port"

    # --- second cold boot of the same ISO + ext4 image ---
    local serial2="$OUT/persist-boot2-serial.log" err2="$OUT/persist-boot2-qemu.err"
    local mon2="$OUT/persist-boot2-monitor.sock"
    local script2="$OUT/persist-boot2-guest.sh" log2="$OUT/persist-boot2-ssh.log"

    qemu_start "$serial2" "$err2" "$mon2" "$port" \
        -cdrom "$PERSIST_ISO" -boot d \
        -device qemu-xhci \
        -device usb-storage,drive=usbdisk \
        -drive "if=none,id=usbdisk,file=$PERSIST_IMG,format=raw"

    if wait_ssh "$port" "$serial2"; then
        ok "persist boot2: SSH reachable after cold reboot"
    else
        bad "persist boot2: SSH did not come up"
        tail -40 "$serial2" | sed 's/^/     /' || true
        stop_qemu
        return
    fi
    wait_serial_marker "$serial2" "CONSOLE_SHELL_READY" || true

    cat >"$script2" <<'GUEST'
set +e
fail=0
need() { echo "FAIL: $*"; fail=1; }
TOKEN="@PERSIST_TOKEN@"
echo "=== cold persisted state ==="
mount | grep 'on /run/tinyalpine/persist type ext4' && echo "PERSIST_MOUNT_OK" || need "persist ext4 not mounted"
got_root=$(cat /root/e2e-persist-proof.txt 2>/dev/null)
got_direct=$(cat /run/tinyalpine/persist/direct-proof.txt 2>/dev/null)
echo "PERSIST_RESTORED_ROOT=$got_root"
echo "PERSIST_RESTORED_DIRECT=$got_direct"
[ "$got_root" = "$TOKEN" ] && echo "PERSIST_OVERLAY_COLD_OK" || need "overlay file did not survive cold boot"
[ "$got_direct" = "$TOKEN" ] && echo "PERSIST_DIRECT_COLD_OK" || need "direct file did not survive cold boot"
echo "=== persisted tiny-apk layer ==="
ln -sfn /run/tinyalpine/persist /mnt/persist
grep -qx 'tzdata' /mnt/persist/apkroot/etc/apk/world && echo "PERSIST_WORLD_SURVIVED_OK" || need "world tzdata lost"
find /mnt/persist/cache/layers -name 'tzdata*' | grep -q . && echo "PERSIST_LAYER_SURVIVED_OK" || need "tzdata layer lost"
echo "PERSIST_BOOT2_DONE fail=$fail"
exit "$fail"
GUEST
    sed -i -e "s/@PERSIST_TOKEN@/$token/g" "$script2"

    if run_guest_script "$port" "$script2" "$log2"; then
        ok "persist boot2: guest assertions passed"
    else
        bad "persist boot2: guest assertions failed (see $log2)"
    fi
    assert_serial "$serial2" "mounted persistence" "USB_PERSIST_HOOK_SKIPPED"
    if grep -qF 'USB_PERSIST_COLD_FAIL' "$serial2"; then
        bad "persist boot2: legacy USB hook attempted to run"
    else
        ok "persist boot2: legacy USB hook skipped"
    fi
    assert_no_panic "$serial2" "persist boot2"
    poweroff_guest "$port"
}

main() {
    require_env
    echo "== static hybrid ISO checks =="
    static_checks "$ISO"

    echo "== BIOS functional boot (direct ISO, -m ${MEM}M) =="
    run_bios

    echo "== UEFI boot (OVMF pflash, direct ISO, -m ${MEM}M) =="
    run_uefi

    echo "== cold USB persistence (tinyalpine.persist=UUID=$PERSIST_UUID) =="
    run_persistence

    {
        echo "E2E_SERVER_PASS=$PASS"
        echo "E2E_SERVER_FAIL=$FAIL"
        echo "ISO=$(sha256sum "$ISO" | awk '{print $1}')"
        if [ -f "$PERSIST_ISO" ]; then
            echo "PERSIST_ISO=$(sha256sum "$PERSIST_ISO" | awk '{print $1}')"
        fi
        if [ -f "$PERSIST_IMG" ]; then
            echo "PERSIST_IMG=$(sha256sum "$PERSIST_IMG" | awk '{print $1}')"
        fi
        echo "PERSIST_UUID=$PERSIST_UUID"
        echo "PERSIST_TOKEN=$(cat "$OUT/persist-token.txt" 2>/dev/null || echo '')"
    } | tee "$OUT/summary.txt"

    if [ "$FAIL" -eq 0 ]; then
        echo "E2E_SERVER_OK"
        exit 0
    fi
    echo "E2E_SERVER_FAILED"
    exit 1
}

main "$@"
