# brave-origin — trimmed Brave Origin for 2 GB Wayland machines

<!-- SPDX-License-Identifier: GPL-3.0-or-later -->

Brave Origin is an official Brave browser build (upstream:
<https://brave.com/origin/>). This extension packages the pinned official
`linux-amd64` archive with a TinyAlpine wrapper. The base stays musl; the
browser runs through the separate `glibc-loader` extension.

## What is trimmed

- Locales: only `en-US`, `en-GB`, `es` and `es-419` `.pak` files are kept.
- Nothing is extracted into `/`; the SquashFS layer is read-only.
- The HTTP cache is forced to a disk/USB path, never `/tmp`, `/run` or
  `/dev/shm`.
- No autostart entry and no boot process: Brave runs only when invoked.

The upstream archive (~192 MiB) and binary are **never committed**. The recipe
pins the archive SHA-256 from the upstream GitHub release and also verifies the
detached `.sha256` asset.

## Modes

| Mode | Profile | Cache | Use |
|---|---|---|---|
| `ondemand` (default) | `/var/lib/brave-origin` | `/var/cache/brave-origin` | Normal; starts only when opened. |
| `persistent` | same as ondemand | same | Explicit alias. |
| `ephemeral` | temp dir under `/run` removed on exit | disk path | Short sessions; profile RAM is released. |

```sh
brave-origin                      # ondemand
brave-origin --mode=ephemeral
TINYALPINE_BRAVE_CACHE=/mnt/usb/brave-cache brave-origin
TINYALPINE_BRAVE_MODE=ephemeral brave-origin
```

`TINYALPINE_BRAVE_CACHE` must point at persistent storage; paths under tmpfs are
rejected with exit 2. `TINYALPINE_BRAVE_NO_SANDBOX=1` adds `--no-sandbox` for
kernels without unprivileged user namespaces (security trade-off, opt-in
only).

## Build

```sh
docker run --rm -v "$PWD:/src:ro" -w /src \
  -v /tmp/tinyalpine-ext-out:/out alpine:3.22 sh -c '
    apk add --no-cache bash curl unzip squashfs-tools binutils tar file coreutils &&
    TINYALPINE_EXT_OUT=/out extensions/brave-origin/build-brave-origin.sh'
```

The script requires `unzip` and `mksquashfs`, verifies the archive and
`.sha256`, checks that the binary uses `ld-linux-x86-64.so.2`, trims locales,
copies upstream license/notice files and writes the `NEEDED` closure to
`/etc/tinyalpine/extensions/brave-origin.needed.txt`.

## Runtime requirements and honest limits

- Requires the `glibc-loader` extension mounted as a sibling
  (`/run/tinyalpine/lower/glibc`) or overlaid at `/opt/glibc`. The wrapper
  looks in both places and honours `TINYALPINE_GLIBC_LIBDIR`.
- The isolated glibc extension supplies libc/libm/libpthread/libdl/librt,
  libnss and libstdc++/libgcc_s. Brave may request additional Chromium
  dependencies (for example `libnss3`, `libcups`, `libatk`, `libgbm`); the
  generated `needed.txt` lists the exact closure for the pinned build. On a
  minimal image you must add those as further pinned components or accept that
  the browser will not start yet. Only the loader path is validated here.
- Wayland is forced with `--ozone-platform=wayland`; Xwayland is not used.
- On a 2 GB machine, cache size is capped at 256 MiB via `--disk-cache-size`.
  Still, a Chromium browser is the heaviest component in the project; use
  `ephemeral` and close tabs to keep RSS bounded.

## Licensing

The wrapper, desktop entry and metadata are GPL-3.0-or-later. Brave Origin is a
separate, unmodified upstream component with its own license (MPL-2.0 for the
open Chromium/Brave code plus proprietary Brave parts). It is aggregated, not
linked or relicensed. Upstream license/notice files are copied into
`/usr/share/licenses/brave-origin/`; see the README there.
