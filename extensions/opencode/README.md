# OpenCode extension

<!-- SPDX-License-Identifier: GPL-3.0-or-later -->

Read-only SquashFS layer with a pinned OpenCode release and a CA bundle.

## Pinned release

| Item | Value |
|---|---|
| Version | 2.5.1 (2026-12-09) |
| Asset | `opencode-linux-x64-musl.tar.gz` |
| Bytes | 133,692,939 |
| SHA-256 | `f63eb18f629813fa5a79585c054964bbb85d28423a70ca2602d1949b43c16ed2` |
| Upstream | `https://github.com/anomalyco/opencode/releases/download/v2.5.1/` |
| CA bundle | Alpine v3.22 `ca-certificates-bundle` `20261020-r0` |

Both the archive and the release `SHA256SUMS` manifest are downloaded and
verified, and the archive digest must appear in `SHA256SUMS`. Upstream ships a
**dynamically linked musl** binary (`interpreter /lib/ld-musl-x86_64.so.1`,
273,118,632 bytes). The recipe accepts only a musl interpreter and rejects
glibc; the TinyAlpine base userland provides the loader (documented below).

## Build

```sh
docker run --rm -v "$PWD:/src:ro" -w /src \
  -v /tmp/tinyalpine-ext-out:/out alpine:3.22 sh -c '
    apk add --no-cache bash curl squashfs-tools binutils file &&
    TINYALPINE_EXT_OUT=/out extensions/opencode/build-opencode.sh'
```

Download is 133,692,939 B. The reference Alpine 3.22 build produced
**124,370,944 B (118.6 MiB)**, SHA-256
`a67efd6de5dc32e216f757b265d2bed497cfb13554fb92f95f17ced0425bfe7c`
(archive verified, CA package verified, `opencode --version` → `opencode
v2.5.1`). The hard cap is 220 MB.

## Usage

```text
tinyalpine.ext=/ext/base.sqfs tinyalpine.ext=/ext/tinyalpine-opencode-2.5.1.sqfs
```

```sh
opencode --version
opencode
```

The binary needs a terminal. Configuration and credentials belong on the
persistent overlay (`~/.config/opencode`, `~/.local/share/opencode`) and are
never written into the read-only image. If no upstream license file is present
in the release archive the recipe warns and packages only the binary; check the
upstream project terms before redistribution.

## Limits

- The image is not auto-updated. Upgrade by building a new pinned release; the
  extension is immutable.
- It is a large single binary (273,118,632 B uncompressed); mount it only when
  needed to keep the idle memory footprint small (SquashFS pages are
  demand-paged, not copied to RAM).
- TLS trust comes from the packaged bundle; private CAs require an additional
  overlay file under `/etc/ssl/certs`.
- The binary is dynamically linked against musl, not static. The base userland
  must provide `/lib/ld-musl-x86_64.so.1` (Alpine/musl base does). A hostile or
  glibc loader is rejected at build time.
- Upstream ships no LICENSE file in the release archive; the recipe warns and
  packages only the binary.
