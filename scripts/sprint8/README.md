<!-- SPDX-License-Identifier: GPL-3.0-or-later -->

# Sprint 8 — real MangoWC in the unified ISO

The unified ISO no longer ships the `mango was not built into this CI image`
stub. `assemble-guest-root.sh` now fails closed when no executable MangoWC
binary is supplied, so every ISO contains the real compositor.

## Build pipeline

1. The `mango` job in `.github/workflows/build-artifacts.yml` runs
   `scripts/sprint8/build-mango.sh` inside an `alpine:edge` container.
2. That script installs the C/meson toolchain (`wlroots0.20-dev`,
   `scenefx-dev`, `libinput-dev`, `pixman-dev`, `libdrm-dev`, `wayland-dev`,
   `mesa-dev`, `pango-dev`, `cairo-dev`, `cjson-dev`, `libdisplay-info-dev`,
   `libliftoff-dev`, `pcre2-dev`, ...), clones
   `https://github.com/mangowm/mango` at `main` with `--depth 1`, and runs
   `meson setup ... -Dprefix=/usr -Dxwayland=disabled` + `meson compile`.
3. The resulting `mango` binary is uploaded as the `tinyalpine-mango` artifact.
4. The `iso` job downloads it, restores the exec bit (upload-artifact does not
   preserve modes), and passes `--mango "$MANGO"` to
   `scripts/sprint7/build-unified-iso.sh`.

## Why Alpine edge

MangoWC `main` requires `scenefx-0.5` (`>= 0.5.0`) and `wlroots-0.20`
(`>= 0.20.0`). Those versions are published in `edge/community`; the guest
recipe already installs them from the edge repositories listed in `$REPOS`.

## Local check (without QEMU)

```sh
docker run --rm -v "$PWD:/work" -w /work \
  -e TINYALPINE_MANGO_OUT=/work/mango-out \
  alpine:edge sh scripts/sprint8/build-mango.sh
```

The build is intentionally not run on the 1.7 GiB local host; CI runners carry
the CPU/RAM budget. `--mango` is also accepted directly by
`build-unified-iso.sh` for a caller-provided binary.
