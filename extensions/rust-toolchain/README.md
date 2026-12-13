# Rust toolchain extension

<!-- SPDX-License-Identifier: GPL-3.0-or-later -->

Read-only SquashFS layer with a native `x86_64-unknown-linux-musl` Rust
toolchain.

## Contents

| Component | Version | Source | SHA-256 |
|---|---|---|---|
| rustc | 1.100.1 | static.rust-lang.org | `9fd334da…d834f1` |
| cargo | 1.100.1 | static.rust-lang.org | `251a031c…5966f` |
| rust-std (musl) | 1.100.1 | static.rust-lang.org | `077a34ee…043da8ad` |
| gcc / binutils / musl-dev | Alpine v3.22 | dl-cdn.alpinelinux.org | per-package, see `packages.txt` |
| ca-certificates-bundle | 2026-10-20 | Alpine v3.22 | `d35216a0…9594eb` |

The complete list of 29 pinned Alpine packages (with SHA-256 and size) is in
`packages.txt`. Every upstream tarball digest is in `manifest.env`.

## Build

```sh
docker run --rm -v "$PWD:/src:ro" -w /src \
  -v /tmp/tinyalpine-ext-out:/out alpine:3.22 sh -c '
    apk add --no-cache bash curl xz squashfs-tools &&
    TINYALPINE_EXT_OUT=/out extensions/rust-toolchain/build-rust-toolchain.sh'
```

Expected image size is ~200–250 MB (estimated; the recipe prints the real
value and hard-fails above 500 MB). Downloads are ~250 MB: three official
tarballs plus the pinned `.apk` closure.

After building, the recipe probes the installed `rustc` when the build host can
execute it and asserts that `x86_64-unknown-linux-musl` is an advertised
target. The musl host binary is statically linked, so this works on Alpine and
usually on glibc hosts too.

## Usage

```text
tinyalpine.ext=/ext/base.sqfs tinyalpine.ext=/ext/tinyalpine-rust-1.100.1-x86_64-unknown-linux-musl.sqfs
```

Inside TinyAlpine:

```sh
rustc --version
cargo --version
rustc --print target-list | grep x86_64-unknown-linux-musl
cargo build --release      # links with the packaged gcc + musl-dev
```

Set `CARGO_HOME` and the project directory on the persistent overlay
(`tinyalpine.persist=`) so the registry cache and `target/` survive reboots.
The extension is read-only; `cargo` may write only to the overlay upper.

## Design notes and limits

- **Exact target triple.** Alpine's own `rust` package targets
  `x86_64-alpine-linux-musl`; this recipe uses the official
  `x86_64-unknown-linux-musl` distribution instead, matching AGENTS.md §1.2.
- **No rustup.** `rustc`, `cargo`, `rust-std` and their manifests are installed
  directly under `/usr`. Cross-compiling to other triples requires installing
  the corresponding `rust-std` component yourself (not included).
- **LLVM is linked into rustc.** The official tarball is self-contained; it
  does not pull glibc.
- **gcc from Alpine is needed for linking** (`cc`, `musl-dev`, `binutils`,
  `make`). Pure-Rust crates still use it as the linker driver.
- **Not measured end-to-end.** The image must be built on a host with ~2.5 GB
  free disk; this development host has ~380 MB in `/tmp`, so only manifest,
  script and checksum paths were validated here (see REPORT-008). The image
  size in `manifest.env` is an estimate.
