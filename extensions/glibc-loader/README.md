# glibc-loader — aislated glibc for a 100% musl base

<!-- SPDX-License-Identifier: GPL-3.0-or-later -->

TinyAlpine never installs glibc into the base. This SquashFS extension carries
a private glibc runtime plus a wrapper, so a few glibc-only programs can run
without polluting `/` with `libc.so.6` or `ld-linux-x86-64.so.2`.

## Layout inside the image

```text
/opt/glibc/lib/
  ld-linux-x86-64.so.2          # glibc loader (entered explicitly)
  libc.so.6 libm.so.6 libmvec.so.1
  libpthread.so.0 libdl.so.2 librt.so.1
  libresolv.so.2 libutil.so.1 libanl.so.1
  libnss_{compat,dns,files,hesiod}.so.2
  libgcc_s.so.1 libstdc++.so.6
/usr/bin/glibc-exec              # shell wrapper, GPL-3.0-or-later
/etc/tinyalpine/extensions/glibc-loader.env
```

`glibc-exec` resolves the extension root from its own path, so the image can be
overlaid at `/`, loop-mounted at `/run/tinyalpine/lower/glibc` or unpacked in a
test directory. It never changes `PATH` or the system loader:

```sh
glibc-exec /path/to/glibc-binary --option
# equivalent to:
/opt/glibc/lib/ld-linux-x86-64.so.2 --library-path /opt/glibc/lib \
    /path/to/glibc-binary --option
```

Override the library directory with `TINYALPINE_GLIBC_LIBDIR`.

## Zero-idle / on-demand model

- The image contains **no daemon and no boot service**: mounting it read-only
  starts nothing, so idle RSS is 0 bytes.
- Page cache used by the loader/libraries is reclaimable and is not an
  anonymous RAM cost.
- Mount it only when needed: either list it on the kernel command line
  (`tinyalpine.ext=/ext/tinyalpine-glibc-2.36.sqfs`, applied at boot), or use
  the existing `desktop/ext-toggle.sh glibc on <image>` hook to attach it at
  runtime under `/run/tinyalpine/lower/glibc`. Nothing is extracted to tmpfs.

## Build

```sh
docker run --rm -v "$PWD:/src:ro" -w /src \
  -v /tmp/tinyalpine-ext-out:/out alpine:3.22 sh -c '
    apk add --no-cache bash curl squashfs-tools binutils tar xz file coreutils &&
    TINYALPINE_EXT_OUT=/out extensions/glibc-loader/build-glibc-loader.sh'
```

`--check` validates the pinned manifest without downloading; `--clean` removes
scratch. The script downloads pinned Debian bookworm `.deb` files, extracts
only their `data.tar.*` members (maintainer scripts never run), copies the
runtime into `/opt/glibc/lib`, and fails closed on a missing loader/libc or a
SquashFS magic mismatch.

## Test a glibc binary inside an Alpine/musl container

```sh
# Build a small dynamic glibc binary on a glibc host.
printf 'int main(void){return 0;}\n' >/tmp/hello.c
cc -O2 -o /tmp/hello /tmp/hello.c

docker run --rm -v /tmp/tinyalpine-ext-out:/out:ro -v /tmp/hello:/hello:ro \
  alpine:3.22 sh -c '
    apk add --no-cache squashfs-tools &&
    unsquashfs -q -d /ext /out/tinyalpine-glibc-2.36.sqfs &&
    /ext/opt/glibc/lib/ld-linux-x86-64.so.2 \
      --library-path /ext/opt/glibc/lib /hello && echo GLIBC-IN-MUSL-OK'
```

`extensions/tests/glibc-loader-smoke.sh` automates this: it compiles a probe if
`cc` exists, unpacks the image in `alpine:3.22` and runs the probe through the
private loader. The base container keeps using musl; only the child binary is
glibc.

## Licensing

Recipe and wrapper are GPL-3.0-or-later. The packaged runtime is a separate
upstream component: glibc and libstdc++/libgcc_s are LGPL-2.1-or-later /
GPL-3.0-or-later-with-runtime-exception, and their upstream copyright files are
copied to `/usr/share/licenses/glibc/`. Nothing is linked into TinyAlpine's
musl binaries.

## Limits

- Only x86_64 is supported.
- This extension supplies the loader and the common C/C++ runtime, not a full
  desktop library set. Programs that need extra glibc-linked libraries (NSS
  plugins, GTK, CUPS, etc.) must ship or pin those separately.
- A glibc program may still call `execve` on other glibc helpers and get ENOENT;
  the wrapper only controls the first process.
