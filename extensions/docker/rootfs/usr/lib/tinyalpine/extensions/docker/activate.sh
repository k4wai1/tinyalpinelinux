#!/bin/sh
# SPDX-License-Identifier: GPL-3.0-or-later
#
# activate.sh - arm the lazy Docker socket without starting dockerd.
#
# Safe to run more than once. The heavy daemon starts only when a client
# connects to $DOCKER_SOCKET (default /run/docker.sock).

[ -r /etc/tinyalpine/extensions/docker.env ] && \
    . /etc/tinyalpine/extensions/docker.env

SOCKET="${DOCKER_SOCKET:-/run/docker.sock}"
ACTIVATOR=/usr/libexec/tinyalpine/tiny-docker-activate
LOG=/run/tinyalpine/docker-activate.log

[ -x "$ACTIVATOR" ] || exit 1
mkdir -p /run/tinyalpine /var/lib/docker /var/log 2>/dev/null || true

# Already armed or already running: the supervisor fast-path exits if
# dockerd is listening, so spawning it again is harmless.
if pgrep -f "tiny-docker-activate.*$SOCKET" >/dev/null 2>&1; then
    exit 0
fi

# shellcheck disable=SC2086
nohup "$ACTIVATOR" --socket "$SOCKET" --dockerd /usr/bin/dockerd -- ${DOCKERD_ARGS:-} \
    >>"$LOG" 2>&1 &
exit 0
