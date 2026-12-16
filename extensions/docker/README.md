# Docker extension (lazy socket activation)

<!-- SPDX-License-Identifier: GPL-3.0-or-later -->

SquashFS layer with Docker 28.3.3, containerd 2.1.5, runc 1.3.7,
`docker-cli-buildx`, iptables libraries and a ~38 KiB static supervisor.

## Zero-idle model

Nothing Docker-related runs at boot. `activate.sh` starts
`tiny-docker-activate`, which:

1. binds `/run/docker.sock` and blocks in `accept(2)` (a few hundred KiB RSS);
2. on the **first** client connection, unlinks its socket and spawns
   `dockerd --host=unix:///run/docker.sock` detached;
3. waits until dockerd accepts, splices that first client to dockerd, then
   exits and leaves the socket owned by dockerd.

```
boot ──► activate.sh ──► supervisor (accept) ──idle: no dockerd, ~0 MB Docker
                                   │
client ──connect /run/docker.sock──┘
                                   ├─ unlink socket
                                   ├─ spawn dockerd (detached)
                                   ├─ wait ready
                                   └─ relay client ⇄ dockerd, then exit
```

Later clients connect directly to dockerd. Because `/run` is tmpfs, the next
boot starts cold again.

### Idle budget

| Component | Idle RSS |
|---|---|
| dockerd | 0 (not started) |
| containerd | 0 |
| supervisor | < 1 MiB (single static process) |

That is the meaning of "0 MB idle": Docker's daemons cost nothing until used;
the supervisor itself is not zero but is tiny and bounded.

## Build

Requires a **musl** C compiler for the supervisor:

```sh
docker run --rm -v "$PWD:/src:ro" -w /src \
  -v /tmp/tinyalpine-ext-out:/out alpine:3.22 sh -c '
    apk add --no-cache bash curl squashfs-tools gcc musl-dev file &&
    TINYALPINE_EXT_OUT=/out extensions/docker/build-docker.sh'
```

The script rejects a dynamically linked supervisor and any binary containing
glibc strings. The measured image size and SHA-256 are written to
`tinyalpine-docker-28.3.3-r5.sqfs.manifest.txt`.

Reference build (Alpine 3.22 container, 2026-12-13):

| Metric | Value |
|---|---|
| Image bytes | 71,843,840 (68.5 MiB) |
| SHA-256 | `9cd952cb01bfed9095b514b13ba24595c22314b7361bd23d44a9c6db5bb6143a` |
| Build time | ~7 min (downloads ~76 MiB, mksquashfs single-threaded) |

## Usage

```text
tinyalpine.ext=/ext/base.sqfs tinyalpine.ext=/ext/tinyalpine-docker-28.3.3-r5.sqfs
```

The base init must run `/etc/local.d/*.start` (OpenRC local, or the TinyAlpine
equivalent) or call `/usr/lib/tinyalpine/extensions/docker/activate.sh`
directly. Arming the socket is cheap; it does not start dockerd.

```sh
docker version              # first call starts dockerd via the supervisor
docker run --rm alpine:3.22 echo hello
```

Configuration lives in `/etc/tinyalpine/extensions/docker.env`
(`DOCKERD_ARGS`, default empty: bridge networking with iptables). Dockerd's
own configuration can be placed in `/etc/docker/daemon.json` from the overlay;
the recipe does not ship one because JSON cannot carry an SPDX header.

## Kernel and storage requirements

- `CONFIG_SQUASHFS=y`, `CONFIG_OVERLAY_FS=y`, `CONFIG_BLK_DEV_LOOP=y`
  (REPORT-003 already asserts these).
- cgroup v2 and namespace support (present in `defconfig`; the tinyconfig base
  does not enable them).
- Bridge networking (docker0 + veth + NAT) is the default and needs
  `CONFIG_BRIDGE`, `CONFIG_VETH`, `CONFIG_NETFILTER`, `CONFIG_IP_NF_*` and
  `CONFIG_NF_TABLES` (all enabled in the Sprint 7/8 kernel fragment).
  `iptables` ships in this extension. On a kernel without them, boot with
  `tinyalpine.docker.hostonly=1` (or set `DOCKERD_ARGS` to
  `--bridge=none --iptables=false`) and use `--network=host`.
- Nested containers need `CONFIG_MEMCG` for the cgroup v2 memory controller;
  the CI kernel enables it.
- `/var/lib/docker` is on the overlay upper. Without `tinyalpine.persist=` it
  is volatile (RAM + ZRAM). Point it at a real data partition for images that
  should survive reboots.

## Limits and risks

- **Activation race.** For the short window between unlinking the socket and
  dockerd binding it (<2 s), additional clients may get `ENOENT`. The first
  client is relayed correctly; retry logic in the Docker client handles the
  rest.
- **Not systemd socket activation.** dockerd does not accept an inherited
  listening descriptor, hence the one-shot relay. The supervisor exits after
  the first connection; there is no process supervising dockerd afterwards.
- **Root-equivalent socket.** Anyone able to open `/run/docker.sock` can run
  privileged containers. Keep the default `root:root 0660` permissions or
  restrict group membership through the overlay.
- **No rootless mode** is configured. Rootless Docker requires uid mapping
  (`/etc/subuid`, `newuidmap`) and additional kernel features; out of scope.
- **No automatic restart** of a crashed dockerd; reconnect triggers a fresh
  activation only after `/run` is recreated (reboot) or the unit is re-run.
- **Packaging without scripts.** Alpine `.apk` payloads are extracted without
  running post-install scripts. This deliberately avoids systemd/OpenRC
  integration; the recipe supplies its own minimal startup hook.
