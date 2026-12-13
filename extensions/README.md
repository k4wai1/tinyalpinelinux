# extensions/ — SquashFS extension recipes

<!-- SPDX-License-Identifier: GPL-3.0-or-later -->

TinyAlpine follows the Tiny Core model: the base system boots from a read-only
SquashFS tree composed by overlayfs, and optional software arrives as further
read-only `*.sqfs` layers. Extensions are never extracted into `/` (tmpfs);
the kernel page cache backs them and ZRAM absorbs any writable copy-up.

This directory contains reproducible recipes for the Sprint 2/3 extensions.
Every script carries `SPDX-License-Identifier: GPL-3.0-or-later`, pins
versions, verifies SHA-256 for every downloaded artifact and fails closed on
any mismatch or missing tool.

| Extension | Image | Pinned payload | Image size |
|---|---|---|---|
| Rust toolchain | `tinyalpine-rust-1.100.1-x86_64-unknown-linux-musl.sqfs` | rustc/cargo/rust-std 1.100.1 + Alpine v3.22 gcc/musl-dev | ~200–250 MB (estimate) |
| Docker (lazy) | `tinyalpine-docker-28.3.3-r5.sqfs` | docker 28.3.3, containerd 2.1.5, runc 1.3.7 | **68.5 MiB** (71,843,840 B, measured) |
| OpenCode | `tinyalpine-opencode-2.5.1.sqfs` | OpenCode 2.5.1 musl build + CA bundle | **118.6 MiB** (124,370,944 B, measured) |
| glibc loader (isolated) | `tinyalpine-glibc-2.36.sqfs` | Debian bookworm glibc 2.36 loader + libc/libm/NSS/libstdc++ | measured by the build (see REPORT-011) |
| Brave Origin (trimmed) | `tinyalpine-brave-origin-1.101.63.sqfs` | official Brave Origin 1.101.63, ES/EN locales only | measured by the build (see REPORT-011) |

`glibc-loader` keeps glibc entirely inside its own image under `/opt/glibc`;
the base remains 100% musl. `brave-origin` depends on that loader and runs
only on demand. Neither adds a boot process.

The exact measured values are printed by each build and stored next to the
image in `<name>.sqfs.manifest.txt` and `<name>.sqfs.sha256`.

The Docker image was built end-to-end inside a transient `alpine:3.22`
container on 2026-12-13: 71,843,840 bytes, SHA-256
`9cd952cb01bfed9095b514b13ba24595c22314b7361bd23d44a9c6db5bb6143a`.
OpenCode was also built end-to-end: 124,370,944 bytes, SHA-256
`a67efd6de5dc32e216f757b265d2bed497cfb13554fb92f95f17ced0425bfe7c`.
The Rust image was not built on this host (download and scratch budget); see
REPORT-008 for exactly what was validated.

## Building

The recipes require `mksquashfs` (squashfs-tools). The Docker recipe also needs
a **musl** C compiler; the Rust and OpenCode recipes do not. The recommended,
reproducible build environment is the local `alpine:3.22` container image:

```sh
docker run --rm -v "$PWD:/src:ro" -w /src \
  -v /tmp/tinyalpine-ext-out:/out alpine:3.22 sh -c '
    apk add --no-cache bash curl squashfs-tools gcc musl-dev file &&
    TINYALPINE_EXT_OUT=/out extensions/docker/build-docker.sh'
```

Substitute the recipe path for `extensions/rust-toolchain/...`,
`extensions/opencode/...`, `extensions/glibc-loader/...` or
`extensions/brave-origin/...` (the last two also need `binutils` and,
for Brave, `unzip`). Each script also supports:

```sh
build-*.sh --check          # static readiness + manifest validation
build-*.sh --download-only  # download and verify, build nothing
build-*.sh --clean          # remove its scratch directory
```

Scratch defaults to `/tmp/opencode/sprint2-iso/<extension>`; outputs default
to `/tmp/opencode/sprint2-iso/extensions-out`. Override with
`TINYALPINE_EXT_SCRATCH` and `TINYALPINE_EXT_OUT`. For safety, `--scratch`
must be an absolute subdirectory of `/tmp`, `/var/tmp`, `$TMPDIR` or `$HOME`;
`/`, `/etc`, exact `/tmp`, symlinks and relative paths abort with rc=2 before
any `rm -rf`. `--check` returns 3 when required tools are missing and 1 when
the pinned manifest is invalid. Nothing is written into the repository, and
no `.apk`, binary or image is committed.

## Using an extension

Copy the image to the boot medium (or a persistence partition) and append it to
the kernel command line, lowest layer first:

```text
tinyalpine.ext=/ext/base.sqfs tinyalpine.ext=/ext/tinyalpine-docker-28.3.3-r5.sqfs
```

The core-rs init (`core-rs/src/bin/init.rs`) attaches each image to a free loop
device, mounts it read-only with `nosuid,nodev`, and builds the overlay with
the last listed image on top. The writeable `upper` lives in RAM (ZRAM) unless
`tinyalpine.persist=<device>` is given.

## Reproducibility

- Versions and digests are pinned in each `manifest.env` and `packages.txt`.
- Alpine `.apk` files are extracted as plain tarballs; package scripts are
  **not** executed. Only the signed repository artifact whose SHA-256 matches
  is accepted.
- Images are built single-threaded (`-processors 1`) with fixed
  `SOURCE_DATE_EPOCH` (default `1735689600`, 2025-01-01 UTC), fixed block size
  (128 KiB) and mtimes, so the same inputs produce the same image.
- xattrs are intentionally dropped (`-no-xattrs`); ownership is forced to
  root (`-all-root`).

## Licensing

Recipes and scripts are GPL-3.0-or-later. The packaged upstream programs keep
their own licenses and remain separate, non-linked components: Rust toolchain
(Apache-2.0/MIT), Docker (Apache-2.0) and OpenCode (MIT; its release archive
ships no LICENSE, so the recipe only warns). The Rust extension also bundles
`gcc`/`g++` (GPLv3+ with a runtime exception) as an independent build tool,
which is permitted aggregation and does not relicense TinyAlpine. The
`glibc-loader` image ships glibc/libstdc++/libgcc (LGPL-2.1+/GPL-3.0+ runtime
exception) as a separate component under `/opt/glibc`; it does **not** put
glibc in the base. `brave-origin` is an unmodified Brave build under Brave's own
licenses (MPL-2.0 plus proprietary parts), aggregated separately. No systemd,
GTK, Qt or Electron component is added to the base system by these recipes.
