#!/bin/sh
# SPDX-License-Identifier: GPL-3.0-or-later
#
# guest-hooks.sh - Sprint 7 runtime hooks sourced by rc.init.
#
# Everything here is gated by /proc/cmdline from rc.init. Markers are stable
# so the host harness can grep the serial log. No secret value is ever printed:
# the external API key is sourced from a read-only 9p share and only used to
# write /root/.config/opencode/opencode.json.

sprint7_net_up() {
    ip link set lo up 2>/dev/null || true
    ip link set eth0 up 2>/dev/null || true
    if command -v udhcpc >/dev/null 2>&1; then
        udhcpc -i eth0 -q -n -t 5 -T 2 >/dev/null 2>&1 || true
    fi
    if [ ! -s /etc/resolv.conf ]; then
        ip addr add 10.0.2.15/24 dev eth0 2>/dev/null || true
        ip route add default via 10.0.2.2 2>/dev/null || true
        echo 'nameserver 10.0.2.3' > /etc/resolv.conf
    fi
    echo "--- ip addr (eth0) ---"
    ip addr show eth0 2>/dev/null || true
    echo "--- resolv.conf ---"
    cat /etc/resolv.conf 2>/dev/null || true
}

sprint7_mem() {
    echo "--- free -m ($1) ---"
    free -m 2>/dev/null || true
    echo "--- zramctl ($1) ---"
    zramctl 2>/dev/null || true
}

sprint7_mount_ext() {
    # sprint7_mount_ext <glob> <mountpoint>
    _sqfs=$(ls $1 2>/dev/null | head -1)
    [ -n "$_sqfs" ] || return 1
    mkdir -p "$2" || return 1
    if grep -q " $2 " /proc/mounts 2>/dev/null; then
        return 0
    fi
    mount -t squashfs -o ro "$_sqfs" "$2" || return 1
    echo "mounted $_sqfs on $2"
}

sprint7_cgroups() {
    mkdir -p /sys/fs/cgroup
    if ! grep -q ' /sys/fs/cgroup cgroup2 ' /proc/mounts 2>/dev/null; then
        mount -t cgroup2 none /sys/fs/cgroup 2>/dev/null || \
            mount -t tmpfs cgroup2 /sys/fs/cgroup 2>/dev/null || true
    fi
}

sprint7_rss() {
    for p in dockerd containerd opencode; do
        for pid in $(pidof "$p" 2>/dev/null); do
            echo "RSS $p[$pid]: $(grep VmRSS /proc/$pid/status 2>/dev/null)"
        done
    done
}

# ---------------------------------------------------------------------------
# tinyalpine.docker=1 - lazy dockerd, cgroups, pull and host-network run.
# The provisional Sprint 4 kernel has no bridge/veth, so the container uses
# --network=host; bridge/veth/NAT are validated with the CI kernel.
# ---------------------------------------------------------------------------
sprint7_docker() {
    echo "===== sprint7: docker lazy start ====="
    sprint7_mem idle-before-docker
    export DOCKER_HOST=unix:///run/docker.sock
    sprint7_cgroups
    mkdir -p /run/tinyalpine /run/containerd /var/lib/docker /var/log
    if ! grep -q ' /var/lib/docker ' /proc/mounts 2>/dev/null; then
        if mount -t tmpfs -o size=384M,mode=0711 tmpfs /var/lib/docker 2>/dev/null; then
            echo "DOCKER_DATA_TMPFS_OK"
        fi
    fi

    ACT=/usr/libexec/tinyalpine/tiny-docker-activate
    if [ ! -x "$ACT" ]; then
        echo "DOCKER_ACTIVATOR_MISSING"
        return 1
    fi
    # Bridge networking (docker0 + veth + NAT) needs iptables and the kernel
    # bridge; enable it when the kernel/cmdline supports it
    # (tinyalpine.docker.bridge=1), otherwise keep the host-only defaults.
    DOCKERD_ARGS="--iptables=false --ip6tables=false --bridge=none"
    if grep -q 'tinyalpine.docker.bridge=1' /proc/cmdline 2>/dev/null; then
        DOCKERD_ARGS="--ip6tables=false"
        echo "DOCKER_BRIDGE_REQUESTED"
    fi
    nohup "$ACT" --socket /run/docker.sock --dockerd /usr/bin/dockerd -- \
        $DOCKERD_ARGS \
        --data-root /var/lib/docker --exec-root /run/docker \
        >>/run/tinyalpine/docker-activate.log 2>&1 &
    sleep 2
    if pgrep -x dockerd >/dev/null 2>&1; then
        echo "DOCKER_LAZY_ARMED_OK (dockerd already running)"
    elif pgrep -f tiny-docker-activate >/dev/null 2>&1; then
        echo "DOCKER_LAZY_ARMED_OK"
    else
        echo "DOCKER_LAZY_ARMED_FAIL"
    fi
    echo "--- docker-activate.log ---"
    head -n 10 /run/tinyalpine/docker-activate.log 2>/dev/null || true
    sprint7_mem lazy-armed
    sprint7_net_up

    echo "--- docker version (triggers activation) ---"
    /usr/bin/docker version 2>&1 | head -n 20 || true
    _i=0
    while [ "$_i" -lt 90 ]; do
        if /usr/bin/docker info >/dev/null 2>&1; then
            break
        fi
        _i=$((_i + 1))
        sleep 1
    done
    if pgrep -x dockerd >/dev/null 2>&1 && /usr/bin/docker info >/dev/null 2>&1; then
        echo "DOCKERD_STARTED_OK"
    else
        echo "DOCKERD_STARTED_FAIL (waited ${_i}s)"
    fi
    echo "--- docker-activate.log (tail) ---"
    tail -n 25 /run/tinyalpine/docker-activate.log 2>/dev/null || true
    echo "--- dockerd.log (tail) ---"
    tail -n 40 /run/tinyalpine/dockerd.log 2>/dev/null || true
    if ! /usr/bin/docker info >/dev/null 2>&1; then
        echo "--- direct dockerd probe ---"
        mkdir -p /var/lib/docker-probe
        mount -t tmpfs -o size=128M,mode=0711 tmpfs /var/lib/docker-probe 2>/dev/null || true
        timeout 12 /usr/bin/dockerd --host=unix:///run/docker-probe.sock \
            --iptables=false --ip6tables=false --bridge=none \
            --data-root /var/lib/docker-probe --exec-root /run/docker-probe \
            2>&1 | tail -n 30 || true
        umount /var/lib/docker-probe 2>/dev/null || true
        rm -rf /var/lib/docker-probe /run/docker-probe
    fi
    sprint7_mem dockerd
    sprint7_rss
    echo "--- docker info ---"
    /usr/bin/docker info 2>&1 | head -n 40 || true

    echo "--- docker pull alpine:3.22 ---"
    if /usr/bin/docker pull alpine:3.22 >/run/tinyalpine/docker-pull.log 2>&1; then
        echo "DOCKER_PULL_OK"
    else
        echo "DOCKER_PULL_FAIL"
        tail -n 20 /run/tinyalpine/docker-pull.log 2>/dev/null || true
    fi
    sprint7_mem after-pull
    sprint7_rss

    echo "--- docker run --network=host ---"
    if /usr/bin/docker run --rm --network=host alpine:3.22 \
            sh -c 'echo TINYALPINE_DOCKER_RUN; uname -a; id; cat /etc/alpine-release'; then
        echo "DOCKER_RUN_OK"
        echo "DOCKER_NET_HOST_OK"
    else
        echo "DOCKER_RUN_FAIL"
    fi

    # Bridge network: docker0 + veth pair + NAT. Only when requested, since it
    # needs iptables and the kernel bridge/xt modules.
    if grep -q 'tinyalpine.docker.bridge=1' /proc/cmdline 2>/dev/null; then
        echo "--- bridge network ---"
        if /usr/bin/docker run --rm alpine:3.22 \
                sh -c 'echo TINYALPINE_DOCKER_BRIDGE; ip -br addr 2>/dev/null || ifconfig 2>/dev/null; ip route 2>/dev/null'; then
            echo "DOCKER_BRIDGE_RUN_OK"
        else
            echo "DOCKER_BRIDGE_RUN_FAIL"
        fi
        echo "--- docker0 / veth ---"
        ip link show docker0 2>/dev/null || echo "no docker0"
        ip -br link 2>/dev/null | grep -E 'veth|docker0' || true
        echo "--- iptables nat ---"
        iptables -t nat -L POSTROUTING -n 2>&1 | head -n 8 || true
        echo "--- iptables docker chains ---"
        iptables -t nat -S 2>&1 | grep -E 'DOCKER|MASQUERADE' | head -n 10 || true
        echo "--- bridge connectivity (gateway + external) ---"
        /usr/bin/docker run --rm alpine:3.22 sh -c '
            GW=$(ip route | awk "/default/{print \$3; exit}")
            echo "GW=$GW"
            ping -c1 -W2 "$GW" >/dev/null 2>&1 && echo BRIDGE_GW_PING_OK || echo BRIDGE_GW_PING_FAIL
            ext=0
            for _try in 1 2 3; do
                ping -c2 -W3 10.0.2.2 >/dev/null 2>&1 && { ext=1; break; }
            done
            [ "$ext" -eq 1 ] && echo BRIDGE_EXT_PING_OK || echo BRIDGE_EXT_PING_FAIL
            wget -q -T5 -O - http://10.0.2.2:80 >/dev/null 2>&1; echo "wget_probe_rc=$?"
        ' || true
        echo "--- published port (-p 18080:8080) ---"
        /usr/bin/docker run -d --name taport -p 18080:8080 alpine:3.22 \
            sh -c 'while :; do printf "HTTP/1.0 200 OK\r\n\r\ntinyalpine-port-ok\n" | nc -l -p 8080; done' 2>&1 | tail -n 2 || true
        sleep 3
        pgrep -a docker-proxy | head -n 2 || echo "no docker-proxy process"
        netstat -ltn 2>/dev/null | grep 18080 || true
        if wget -q -T3 -O - http://127.0.0.1:18080/ 2>/dev/null | grep -q tinyalpine-port-ok; then
            echo DOCKER_PORT_PUBLISH_LOCALHOST_OK
        else
            echo DOCKER_PORT_PUBLISH_LOCALHOST_FAIL
        fi
        if wget -q -T3 -O - http://10.0.2.15:18080/ 2>/dev/null | grep -q tinyalpine-port-ok; then
            echo DOCKER_PORT_PUBLISH_DNAT_OK
        else
            echo DOCKER_PORT_PUBLISH_DNAT_FAIL
        fi
        echo "Holding for the host-side hostfwd probe (60s)..."
        sleep 60
        /usr/bin/docker rm -f taport >/dev/null 2>&1 || true
        echo "PORT_DONE"
    fi
    sprint7_mem after-container
    sprint7_rss
    echo "--- namespaces ---"
    lsns 2>/dev/null | head -n 10 || true
    echo "--- cgroup ---"
    cat /proc/self/cgroup 2>/dev/null || true
    echo "--- overlayfs/squashfs mounts ---"
    mount 2>/dev/null | grep -E 'overlay|squashfs' || true
    echo "DOCKER_TEST_DONE"
}

# ---------------------------------------------------------------------------
# tinyalpine.opencode=1 - real request to the external model API.
# ---------------------------------------------------------------------------
# Preflight DNS + TCP reachability. The guest has busybox only (no curl/getent)
# and we refuse to put the API key on a command line, so we validate name
# resolution and the TCP path to the API port. That is enough to fail fast on a
# transient EAI_AGAIN instead of letting opencode retry until the harness timeout.
sprint7_opencode_net() {
    _hp=${OPUNL_BASE_URL#*://}
    _hp=${_hp%%/*}
    _host=${_hp%%:*}
    case "$OPUNL_BASE_URL" in
        https://*) _port=${_hp#*:}; [ "$_port" = "$_hp" ] && _port=443 ;;
        http://*)  _port=${_hp#*:}; [ "$_port" = "$_hp" ] && _port=80 ;;
        *)         _port=443 ;;
    esac
    _try=0
    _dns=0
    while [ "$_try" -lt 3 ]; do
        _try=$((_try + 1))
        if nslookup "$_host" >/run/tinyalpine/opencode-dns.log 2>&1; then
            echo "OPENCODE_DNS_OK ($_host)"
            _dns=1; break
        fi
        echo "OPENCODE_DNS_FAIL (attempt $_try)"
        sleep 5
    done
    [ "$_dns" = 1 ] || return 1
    _try=0
    _tcp=0
    while [ "$_try" -lt 3 ]; do
        _try=$((_try + 1))
        if nc -z -w 20 "$_host" "$_port" >/dev/null 2>&1; then
            echo "OPENCODE_TCP_OK ($_host:$_port)"
            _tcp=1; break
        fi
        echo "OPENCODE_TCP_FAIL (attempt $_try)"
        sleep 5
    done
    [ "$_tcp" = 1 ] || return 1
    return 0
}

sprint7_opencode() {
    echo "===== sprint7: opencode external API ====="
    sprint7_mem idle-before-opencode
    sprint7_net_up

    export HOME=/root
    export XDG_CONFIG_HOME=/root/.config
    export XDG_DATA_HOME=/root/.local/share
    export XDG_CACHE_HOME=/root/.cache
    export XDG_RUNTIME_DIR=/run/user/0
    mkdir -p "$XDG_CONFIG_HOME" "$XDG_DATA_HOME" "$XDG_CACHE_HOME" "$XDG_RUNTIME_DIR"
    chmod 700 "$XDG_RUNTIME_DIR" 2>/dev/null || true
    if [ ! -x /usr/bin/opencode ]; then
        echo "OPENCODE_EXT_MISSING"
        return 1
    fi
    if [ -f /etc/ssl/certs/ca-certificates.crt ]; then
        export SSL_CERT_FILE=/etc/ssl/certs/ca-certificates.crt
    fi

    mkdir -p /mnt/hostshare
    if ! mount -t 9p -o trans=virtio,version=9p2000.L hostshare /mnt/hostshare 2>/dev/null; then
        echo "OPENCODE_API_FAIL: 9p hostshare mount failed"
        return 1
    fi
    if [ ! -r /mnt/hostshare/opunl.env ]; then
        echo "OPENCODE_API_FAIL: /mnt/hostshare/opunl.env missing"
        return 1
    fi
    # Source without tracing; values are never echoed.
    set +x
    # shellcheck disable=SC1091
    . /mnt/hostshare/opunl.env
    if [ -z "${OPUNL_API_KEY:-}" ] || [ -z "${OPUNL_BASE_URL:-}" ] || \
       [ -z "${OPUNL_PACKAGE:-}" ] || [ -z "${OPUNL_MODEL:-}" ]; then
        echo "OPENCODE_API_FAIL: opunl.env incomplete"
        return 1
    fi

    echo "--- opencode --version ---"
    if /usr/bin/opencode --version 2>&1 | tee /run/tinyalpine/opencode-version.log; then
        if grep -qE 'v?[0-9]+\.[0-9]+' /run/tinyalpine/opencode-version.log 2>/dev/null; then
            echo "OPENCODE_VERSION_OK"
        else
            echo "OPENCODE_VERSION_FAIL"
        fi
    else
        echo "OPENCODE_VERSION_FAIL"
    fi

    mkdir -p /root/.config/opencode
    json_escape() {
        # Escape backslash and double quote for JSON string values.
        printf '%s' "$1" | sed -e 's/\\/\\\\/g' -e 's/"/\\"/g'
    }
    {
        printf '{\n'
        printf '  "$schema": "https://opencode.ai/config.json",\n'
        printf '  "providers": {\n'
        printf '    "opunl": {\n'
        printf '      "name": "OP Unlimited (external API)",\n'
        printf '      "package": "%s",\n' "$(json_escape "$OPUNL_PACKAGE")"
        printf '      "settings": {\n'
        printf '        "baseURL": "%s",\n' "$(json_escape "$OPUNL_BASE_URL")"
        printf '        "apiKey": "%s"\n' "$(json_escape "$OPUNL_API_KEY")"
        printf '      },\n'
        printf '      "models": {\n'
        printf '        "%s": { "name": "%s" }\n' \
            "$(json_escape "$OPUNL_MODEL")" "$(json_escape "$OPUNL_MODEL")"
        printf '      }\n'
        printf '    }\n'
        printf '  }\n'
        printf '}\n'
    } > /root/.config/opencode/opencode.json
    echo "opencode config written (values not printed)"

    sprint7_mem before-opencode-run
    echo "--- network preflight (DNS + TCP, no API key sent) ---"
    if ! sprint7_opencode_net; then
        echo "--- dns log (tail) ---"
        tail -n 12 /run/tinyalpine/opencode-dns.log 2>/dev/null || true
        echo "OPENCODE_API_FAIL: network preflight DNS/TCP failed"
        sprint7_mem after-opencode-run
        echo "OPENCODE_TEST_DONE"
        return 1
    fi
    ls -ld /dev/shm /dev/pts/ptmx 2>&1 || true
    mkdir -p /root/.local/state
    # Default hard cap is 120 s (CI/KVM). The provisional host may run QEMU
    # under TCG; tinyalpine.opencode.timeout=SEC lets a slow (non-KVM) boot give
    # Bun enough time without weakening the normal limit.
    _oc_timeout=120
    _oc_nojit=0
    for _a in $(cat /proc/cmdline 2>/dev/null); do
        case "$_a" in
            tinyalpine.opencode.timeout=*) _oc_timeout="${_a#*=}" ;;
            tinyalpine.opencode.nojit=*)   _oc_nojit=1 ;;
        esac
    done
    if [ "$_oc_nojit" = 1 ]; then
        # TCG emulation makes JSC's JIT compile step dominate startup; the
        # LLInt interpreter starts faster under emulation. KVM/CI keeps JIT.
        export BUN_JSC_useJIT=0
        export BUN_JSC_useConcurrentJIT=0
        echo "OPENCODE_NOJIT=1 (JSC interpreter)"
    fi
    echo "opencode run timeout: ${_oc_timeout}s"
    echo "--- opencode run --model opunl/$OPUNL_MODEL ---"
    rm -f /run/tinyalpine/opencode-run.rc
    (
        timeout "$_oc_timeout" /usr/bin/opencode run --standalone --print-logs --log-level debug \
            --model "opunl/$OPUNL_MODEL" \
            'Reply with exactly TINYALPINE_OPENCODE_OK and nothing else.' \
            >/run/tinyalpine/opencode-run.log 2>&1
        echo $? >/run/tinyalpine/opencode-run.rc
    ) &
    _oc_pid=$!
    _oc_wait=0
    while kill -0 "$_oc_pid" 2>/dev/null; do
        sleep 30
        _oc_wait=$((_oc_wait + 30))
        echo "opencode running... ${_oc_wait}s elapsed"
    done
    wait "$_oc_pid" 2>/dev/null || true
    rc=$(cat /run/tinyalpine/opencode-run.rc 2>/dev/null || echo 1)
    echo "opencode run exit=$rc"
    echo "--- opencode run output (redacted, tail) ---"
    tail -n 120 /run/tinyalpine/opencode-run.log 2>/dev/null | while IFS= read -r line; do
        case "$line" in
            *"$OPUNL_API_KEY"*) echo '[redacted]' ;;
            *) echo "$line" ;;
        esac
    done || true
    if grep -q 'TINYALPINE_OPENCODE_OK' /run/tinyalpine/opencode-run.log 2>/dev/null; then
        echo "OPENCODE_API_OK"
    else
        echo "OPENCODE_API_FAIL"
    fi
    sprint7_mem after-opencode-run
    echo "OPENCODE_TEST_DONE"
}

# ---------------------------------------------------------------------------
# USB persistence: save phase and automatic cold restore.
# ---------------------------------------------------------------------------
sprint7_usb_wait() {
    _i=0
    while [ "$_i" -lt 20 ]; do
        for d in /dev/sd?1 /dev/sd[a-z]1; do
            [ -b "$d" ] || continue
            _info=$(blkid "$d" 2>/dev/null || true)
            case "$_info" in
                *LABEL=\"TAPERSIST\"*|*LABEL=TAPERSIST*)
                    echo "$d"; return 0 ;;
            esac
        done
        _i=$((_i + 1))
        sleep 1
    done
    return 1
}

sprint7_usb_save() {
    echo "===== sprint7: USB persist save ====="
    dev=$(sprint7_usb_wait) || { echo "USB_PERSIST_SAVE_FAIL: TAPERSIST not found"; return 1; }
    echo "USB_PERSIST_DEVICE=$dev"
    mkdir -p /mnt/usb
    mount -t vfat -o rw "$dev" /mnt/usb || { echo "USB_PERSIST_SAVE_FAIL: mount"; return 1; }
    mkdir -p /mnt/usb/tinyalpine/persist
    token="usb-proof-$$-$(cat /proc/sys/kernel/random/uuid 2>/dev/null || echo fallback)"
    mkdir -p /etc/tinyalpine
    {
        echo "TOKEN=$token"
        echo "PHASE=save"
    } > /etc/tinyalpine/usb-proof.conf
    sync
    if tiny-persist save /mnt/usb/tinyalpine/persist; then
        echo "USB_PERSIST_MANIFEST_OK"
    else
        echo "USB_PERSIST_SAVE_FAIL: tiny-persist save"
        umount /mnt/usb 2>/dev/null || true
        return 1
    fi
    printf 'AUTO_RESTORE=1\n' > /mnt/usb/tinyalpine/persist/auto-restore
    echo "USB_PERSIST_TOKEN=$token"
    sync
    umount /mnt/usb 2>/dev/null || true
    echo "USB_PERSIST_SAVE_OK"
    sync
    poweroff -f
}

sprint7_usb_cold() {
    echo "===== sprint7: USB persist cold restore ====="
    dev=$(sprint7_usb_wait) || { echo "USB_PERSIST_ABSENT"; return 0; }
    echo "USB_PERSIST_DEVICE=$dev"
    mkdir -p /mnt/usb
    mount -t vfat -o ro "$dev" /mnt/usb || { echo "USB_PERSIST_COLD_FAIL: mount"; return 1; }
    if [ ! -f /mnt/usb/tinyalpine/persist/auto-restore ]; then
        echo "USB_PERSIST_COLD_SKIP: no auto-restore marker"
        umount /mnt/usb 2>/dev/null || true
        return 0
    fi
    if tiny-persist restore /mnt/usb/tinyalpine/persist; then
        if grep -q '^TOKEN=' /etc/tinyalpine/usb-proof.conf 2>/dev/null; then
            echo "USB_PERSIST_RESTORED_TOKEN=$(sed -n 's/^TOKEN=//p' /etc/tinyalpine/usb-proof.conf)"
            echo "USB_PERSIST_COLD_RESTORE_OK"
        else
            echo "USB_PERSIST_COLD_FAIL: token missing after restore"
        fi
    else
        echo "USB_PERSIST_COLD_FAIL: tiny-persist restore"
    fi
    umount /mnt/usb 2>/dev/null || true
}
