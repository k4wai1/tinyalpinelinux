<!-- SPDX-License-Identifier: GPL-3.0-or-later -->
# Sprint 7 — CI notes for the orchestrator

The builder does not push, checkout, merge or run GitHub Actions. These are the
exact commands the orchestrator runs after the Sprint 7 commits are on the
remote.

## Push and launch

```sh
# from the main checkout, push the already-committed branch
git -C /home/usb/tinyalpine push origin \
  feat/sprint7-opencode-docker-2gb

# build kernel (+new Docker/USB config), musl binaries and the unified ISO
gh workflow run build-artifacts.yml \
  --ref feat/sprint7-opencode-docker-2gb

# watch the run and grab its id
gh run list --workflow build-artifacts.yml \
  --branch feat/sprint7-opencode-docker-2gb --limit 5
RUN_ID=<id>
gh run watch "$RUN_ID" --exit-status
```

## Download the artifacts

```sh
DEST=/home/usb/tmp/sprint7/ci
mkdir -p "$DEST"
gh run download "$RUN_ID" -n tinyalpine-kernel       -D "$DEST/kernel"
gh run download "$RUN_ID" -n tinyalpine-binaries     -D "$DEST/binaries"
gh run download "$RUN_ID" -n tinyalpine-unified-iso  -D "$DEST/iso"
```

`$DEST/kernel` contains `tinyalpine-kernel-6.18.67-x86_64.tar.zst` (bzImage,
modules and `boot/config-*`). `$DEST/iso` contains the same unified medium ISO
plus its `.sha256` and manifest.

## Re-run the veth/bridge validation locally (final pass)

Once `$DEST/kernel` and `$DEST/iso` exist, boot the CI ISO (which uses the new
kernel) and run the Docker harness **without** forcing `--network=host`; the
default bridge path now has `CONFIG_BRIDGE`, `CONFIG_VETH`, nftables and
`CONFIG_MEMCG=y` compiled in. Expected new markers:

- `DOCKER_BRIDGE_NET_OK` (container gets a `172.17.0.0/16` address)
- `DOCKER_NAT_OK` (container reaches the user-network gateway/DNS)

The Sprint 7 provisional run documents `--network=host` because the kernel
reused from Sprint 4 has no bridge/veth; that limitation is lifted by this CI
kernel.

## No secrets in CI

The workflow never references the external model API. The OpenCode API test is a
local QEMU run that reads `/home/usb/tmp/sprint7-secrets/opunl.env` through a
read-only 9p share; nothing is uploaded.
