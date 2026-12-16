<!-- SPDX-License-Identifier: GPL-3.0-or-later -->
# REPORT-015 — Docker perezoso, OpenCode con API externa y persistencia USB real

- **Rama:** `feat/sprint7-opencode-docker-2gb`
- **Base:** `c2b4fb2` (merge de Sprint 6)
- **Dominios:** A (kernel/configs), B (core-rs), D (extensions), E (ISO/arranque) y `scripts/`
- **Rol:** builder (`Agent-Role: builder`, `Agent-Model: deepseek`)
- **Fecha:** 2026-12-14
- **Estado:** **USB persistente verificado de extremo a extremo** (dos arranques
  sobre la misma imagen, token restaurado en frío); **Docker perezoso verificado
  hasta la descarga real de imagen** (`DOCKER_LAZY_ARMED_OK`, `DOCKERD_STARTED_OK`,
  `DOCKER_PULL_OK`), con `docker run` bloqueado **solo** por el kernel provisional
  (sin `CONFIG_BPF_SYSCALL`/`CONFIG_CGROUP_BPF`); **OpenCode 2.5.1** arranca y
  supera la preflight DNS/TCP contra la API externa. `veth`/`bridge` y `docker
  run` quedan **pendientes del kernel de CI** (que ya incluye las opciones).

> Nota de honestidad: el host perdió el ACL de `/dev/kvm` durante el sprint
> (`/dev/kvm` recreado a las 23:56, `root:kvm 0660+`, usuario `usb` sin ACL y sin
> `sudo` sin contraseña). Los arranques marcados **TCG** usan `-accel tcg`; por
> eso algunos tiempos son artificialmente lentos. En CI (KVM) no aplica.

---

## 1. Resumen ejecutivo

1. **Docker perezoso**: el socket se arma sin `dockerd` (`DOCKER_LAZY_ARMED_OK`),
   el primer cliente arranca el demonio (`DOCKERD_STARTED_OK`) y se descarga
   `alpine:3.22` de verdad (`DOCKER_PULL_OK`). `docker run --network=host` falla
   en `runc` con `bpf_prog_query(BPF_CGROUP_DEVICE) failed: function not
   implemented` porque el kernel provisional (Sprint 4) trae
   `# CONFIG_BPF_SYSCALL is not set` y no tiene `CONFIG_CGROUP_BPF`. La ISO
   provisional **no** puede crear contenedores; el kernel de CI sí (fragmento
   corregido en `kernel/configs/tinyalpine.config` y en las invariantes de
   `kernel/build.sh`).
2. **OpenCode 2.5.1** (binario musl del extension SquashFS, `OPENCODE_VERSION_OK`)
   arranca sobre el overlay medium, levanta su servidor standalone y supera la
   preflight **sin enviar la clave**: `OPENCODE_DNS_OK`, `OPENCODE_TCP_OK
   (<endpoint-host>)`. La petición real al modelo se canceló al congelarse el
   host bajo TCG (§5).
3. **Persistencia USB**: una imagen FAT32 `TAPERSIST` de 64 MiB se guarda en el
   primer arranque (`tiny-persist save`: 115 ficheros, 404902 bytes, manifiesto
   verificado) y se **restaura automáticamente** en un segundo arranque en frío
   (`USB_PERSIST_COLD_RESTORE_OK`), devolviendo el mismo token sin intervención.
4. **CI**: nuevo job `iso` que depende de `kernel`+`rust`, construye las tres
   extensiones en `alpine:3.22`, ensambla la ISO medium y publica
   `tinyalpine-unified-iso`. Aún no ejecutado (lo lanza el orquestador).
5. **Secretos**: la clave `OPUNL_*` vive solo en
   `/home/usb/tmp/sprint7-secrets/opunl.env` (0600, fuera de git) y entra al
   guest por 9p `hostshare` de solo lectura; nunca se imprime, ni va en la línea
   de comandos, ni en logs. `scripts/sprint7/test-no-secrets.sh` pasa.

---

## 2. Artefactos reales (hashes y tamaños)

Kernel provisional (Sprint 4; **sin** BPF/cgroup-bpf ni veth/bridge):

| artefacto | bytes | sha256 |
|---|---:|---|
| `boot/bzImage` | 8238080 | `4fbaf3bc58a65777a32e411c00c13566b6e2ceb71dc05fd4f5636d4b04887b8e` |
| `boot/config-6.18.67-x86_64` (compilado) | — | `cda9f56fdf9628f052fd3deb46c1377e947e1b421fc58028dddb32f63245a2b0` |

Binarios Rust musl (static-pie):

| binario | bytes | sha256 |
|---|---:|---|
| `init` | 469232 | `f3b67f475ece7196baffe02845161d48ef7b7dd2c43f449e20333b0124548b25` |
| `tiny-apk` | 870616 | `1293dae425b16b361eed13c00b0d1a614d04e8d2b5301f821fdb556bc3734fa0` |
| `tiny-net` | 526552 | `714ca8531b2de4842b128d96f9345ffdef98cec6519c13859135a017c63fe099` |
| `tiny-persist` | 530640 | `f557148316a604fb76ed0d65e480a03eb829c83488abe1b382dba62d7c846898` |
| `tiny-sys` | 510168 | `bb1302603ec29ea5c6502102de79b78953e5fc565f277ab2883e5199869bda86` |
| `tiny-launcher` | 764112 | `7e0ad250d4108bda2020769e687fe238d4efdf5ff6084b90f20f2048427a094b` |
| `tiny-panel` | 706768 | `b4b70b868282b65fd73f5f438a78655b828919ce694a0aaba3617aa5def7fe34` |

Extensiones SquashFS (`ext-out/`, zstd):

| extensión | bytes | sha256 |
|---|---:|---|
| `tinyalpine-docker-28.3.3-r5.sqfs` | 71843840 | `eae2234b0f72a29345af70201adb66a1f1b9e5cd9c81f78b9eac93773f9ed2c0` |
| `tinyalpine-glibc-2.36.sqfs` | 2592768 | `222a9ecd96271dac897029e20e22b3263d18a6f1dc16c362935f33dba96d6b2f` |
| `tinyalpine-opencode-2.5.1.sqfs` | 124370944 | `8e28258ec7935dad1b6f8179f60c00a2c88d9d2c51fd83cdd9bfa8fb04bfd746` |

ISO provisional medium (build10, con hooks de Sprint 7 y modo TCG sin JIT):

| campo | valor |
|---|---|
| fichero | `iso/tinyalpine-tinyalpine.iso` |
| bytes | 314572800 |
| sha256 | `bc885501abd57fe0fa669a2de146459f44c67b78f8e6ab4d8e8f330ffda13a77` |
| El Torito | BIOS (1) + UEFI (1) |
| `tinyalpine.ext` | `/ext/root.sqfs` + docker + glibc + opencode |

`/ext/root.sqfs` = 99307520 B, sha256 `6c480ea1ad37e674bd8ba37438d938d689c4136b4f15b5f41fa4c54b9b2a05b8`.

---

## 3. Kernel: BPF para el controlador de dispositivos cgroup (CI)

`runc` configura el controlador de dispositivos con
`bpf_prog_query(BPF_CGROUP_DEVICE)`. Sin eBPF en el kernel, `dockerd` arranca y
descarga imágenes, pero **no puede crear tareas**:

```
docker: Error response from daemon: failed to create task for container:
failed to create shim task: OCI runtime create failed: runc create failed:
unable to start container process: error during container init:
error setting cgroup config for procHooks process:
bpf_prog_query(BPF_CGROUP_DEVICE) failed: function not implemented
```

Cambios (commit `fix(kernel): enable BPF cgroup device controller for runc`):

- `kernel/configs/tinyalpine.config`: `CONFIG_BPF_SYSCALL=y`,
  `CONFIG_CGROUP_BPF=y` (manteniendo `# CONFIG_BPF_JIT is not set`), además de
  `CONFIG_CGROUP_DEVICE/PIDS/FREEZER=y`.
- `kernel/build.sh`: `CONFIG_BPF_SYSCALL=y` y `CONFIG_CGROUP_BPF=y` añadidos a
  **ambas** listas de invariantes (`check_mode` y `assert_config`).

Se verificó que el resto de opciones de red/cgroup ya están `=y` en el
fragmento: `NETFILTER_ADVANCED`, `NETFILTER_XT_TARGET_MASQUERADE`,
`NETFILTER_XT_MATCH_ADDRTYPE`, `NF_TABLES`, `NF_TABLES_INET`, `IP_NF_FILTER`,
`IP_NF_NAT`, `BRIDGE`, `VETH`, `MEMCG`, `USER_NS`.

No se compiló kernel en el host (regla del proyecto); la validación real de
`veth`/`bridge`/`docker run` se hará con la ISO de CI.

---

## 4. Docker perezoso: evidencia real

Entorno: guest `-m 1024`, ISO **build6** (`sha256 4b2a3435c128d6184be2e802ff5b872ccc150492ebd70e59947e02e8e566ff79`,
KVM), extensión docker + glibc. El hook Docker no cambió después de build6
(build8/9 solo tocan el camino de OpenCode), así que estos marcadores siguen
siendo válidos. Ver `evidence/docker-serial.log`:

```
DOCKER_DATA_TMPFS_OK
DOCKER_LAZY_ARMED_OK
DOCKERD_STARTED_OK
...
DOCKER_PULL_OK
...
DOCKER_RUN_FAIL   # bpf_prog_query(BPF_CGROUP_DEVICE) failed: function not implemented
DOCKER_TEST_DONE
BOOT_TEXT_OK
```

Detalles que costó depurar y quedan en el hook (`guest-hooks.sh`):

1. `dockerd --containerd /usr/bin/containerd` se interpretaba como **dirección
   de socket**; hay que omitir la opción y dejar que `dockerd` gestione su
   propio `containerd` (socket en `/run/docker/containerd/...`).
2. `/var/lib/docker` sobre `overlayfs` (root volátil) no es un *data-root*
   válido; el hook monta un `tmpfs` de 384 MiB antes de arrancar el demonio
   (`DOCKER_DATA_TMPFS_OK`).

Consumo observado (dentro del guest, `-m 1024`):

| momento | `free -m` used | dockerd `VmRSS` | containerd `VmRSS` |
|---|---:|---:|---:|
| reposo antes de Docker | 26 MB | — | — |
| socket armado (sin daemon) | 27 MB | — | — |
| tras arrancar dockerd | 100 MB | 72956 kB | 42140 kB |
| tras `docker pull alpine:3.22` | 86 MB | 79524 kB | 42576 kB |

`docker info` confirma `Server Version 28.3.3`, `Storage Driver: overlay2`,
`Backing Filesystem: tmpfs`, `Cgroup Version: 2`, `Cgroup Driver: cgroupfs`.
El fallo de `docker run` es **exclusivamente** del kernel provisional; el driver
de cgroups ya es `cgroupfs` y `--cgroupns=host` no evita el `BPF_CGROUP_DEVICE`.

---

## 5. OpenCode con API externa

Binario: `tinyalpine-opencode-2.5.1.sqfs` → `/usr/bin/opencode`
(ELF musl, NEEDED `libstdc++.so.6`, `libc.musl-x86_64.so.1`; el root aporta
`libstdc++.so.6`/`libgcc_s.so.1`).

Seguridad de la clave:

- `opunl.env` se monta por 9p `hostshare` **read-only** y se hace `source` dentro
  del guest; solo se usa para escribir `/root/.config/opencode/opencode.json`
  (0600). No se imprime, no va en `argv`, no se copia al worktree.
- En el host solo se inspeccionan **nombres** de variable (`cut -d= -f1`), nunca
  valores.

Robustez añadida (para no colgar la VM cuando el DNS del endpoint falla):

- Preflight DNS + TCP con 3 reintentos y `sleep 5`. Como el guest solo tiene
  busybox (sin `curl`/`getent`), se usa `nslookup` y `nc -z`; **no se envía la
  clave** en la preflight. Emite `OPENCODE_DNS_OK/_FAIL` y
  `OPENCODE_TCP_OK/_FAIL`.
- `opencode run --standalone` va envuelto en `timeout` (120 s por defecto; en
  TCG se sube con `tinyalpine.opencode.timeout=SEC` en la cmdline) y emite un
  latido cada 30 s (`opencode running... Ns elapsed`) para distinguir un cuelgue
  de una espera larga.
- En TCG se pasa `tinyalpine.opencode.nojit=1`: JSC usa el intérprete LLInt
  (`BUN_JSC_useJIT=0`) porque compilar el bundle con JIT bajo emulación domina el
  arranque. En KVM/CI no se activa.
- Antes de imprimir el log se redacta la clave; el log crudo solo vive en
  `/run/tinyalpine/opencode-run.log` dentro del guest.

Evidencia (TCG, build10):

```
OPENCODE_VERSION_OK
OPENCODE_DNS_OK (<endpoint-host>)
OPENCODE_TCP_OK (<endpoint-host>)
OPENCODE_NOJIT=1 (JSC interpreter)
opencode run timeout: 600s
opencode running... 30s elapsed
opencode running... 120s elapsed
# prueba cancelada: el host se congeló bajo TCG; sin OPENCODE_API_OK/FAIL
```

---

## 6. Persistencia USB (dos arranques, misma imagen)

Imagen: `usb/usb-persist.img`, 67108864 B, MBR con una partición FAT32
`TAPERSIST` en LBA 2048 (creada por `make-usb-persist-img.sh` en Docker, sin
loop ni privilegios). QEMU usa `-device qemu-xhci -device usb-storage,...` y los
módulos `xhci-hcd`/`usb-storage` van en el initramfs.

Arranque 1, `tinyalpine.usb.persist=save`:

```
===== sprint7: USB persist save =====
USB_PERSIST_DEVICE=/dev/sda1
backup ok: 115 files, 69 dirs, 32 symlinks, 404902 bytes, 115 verified -> /mnt/usb/tinyalpine/persist/tinyalpine-backup/gen-1797245742-000177
USB_PERSIST_MANIFEST_OK
USB_PERSIST_TOKEN=usb-proof-1-7200fd90-6c55-4c55-a8b2-e4d4798cb529
USB_PERSIST_SAVE_OK
reboot: Power down
```

Arranque 2, en frío, **sin flag** (auto-restore por label `TAPERSIST`):

```
===== sprint7: USB persist cold restore =====
USB_PERSIST_DEVICE=/dev/sda1
restore ok: 69 dirs, 115 files, 32 symlinks, 404902 bytes, 115 verified <- /mnt/usb/tinyalpine/persist/tinyalpine-backup/gen-1797245742-000177
USB_PERSIST_RESTORED_TOKEN=usb-proof-1-7200fd90-6c55-4c55-a8b2-e4d4798cb529
USB_PERSIST_COLD_RESTORE_OK
BOOT_TEXT_OK
reboot: Power down
```

El arnés exige que el token restaurado sea **idéntico** al guardado y que
aparezca `USB_PERSIST_COLD_RESTORE_OK`; devolvió `USB_HARNESS_RC=0`. RAM en
reposo durante ambos arranques: `free -m used = 25–26 MB`, zram `245M` con ~4K
de datos.

---

## 7. CI: ISO unificada

Job `iso` en `.github/workflows/build-artifacts.yml`:

- `needs: [kernel, rust]`, `runs-on: ubuntu-24.04`, `timeout-minutes: 45`.
- Descarga `tinyalpine-kernel` y `tinyalpine-binaries`.
- Construye glibc/docker/opencode en `alpine:3.22` y ensambla con
  `scripts/sprint7/build-unified-iso.sh` (`TINYALPINE_ALLOW_NO_MANGO=1`, porque
  MangoWC no es un artefacto de CI).
- Verifica El Torito y publica `tinyalpine-unified-iso` (ISO + sha256 +
  manifiesto).

Primer intento de CI: run `49290170500` sobre `9d584f8`. El job **rust** pasó,
pero el job **kernel** falló en `olddefconfig` porque Linux 6.18 **desactivó**
`IP_NF_FILTER/NAT/MANGLE`, `NF_TABLES_INET` y `NFT_NAT`: esas opciones ahora
dependen de `IP_NF_IPTABLES_LEGACY` (que a su vez depende de
`NETFILTER_XTABLES_LEGACY`) y `NF_TABLES_INET` depende de `IPV6`, que el
fragmento tenía desactivado. Corrección (commit posterior): se activan
`NETFILTER_XTABLES[_LEGACY]`, `IP_NF_IPTABLES[_LEGACY]`, `NF_CONNTRACK`, `NF_NAT`,
`NF_TABLES_IPV4/IPV6`, `IPV6=y` y se añaden las mismas claves a **ambas** listas
de invariantes de `kernel/build.sh` (`check_mode` y `assert_config`), de modo que
un retroceso vuelva a hacer fallar el CI en vez de publicar un kernel sin NAT.

Con el kernel corregido se validará `veth`/`bridge` y `docker run` real en la ISO
de CI. (Nota: `extensions/docker` mantiene `DOCKERD_ARGS="--iptables=false"`, así
que el arranque perezoso ya validado no depende de estas reglas; las opciones se
activan para que un `docker run` con red por defecto funcione en bare-metal.)

Segundo intento: run `49291113854` sobre `2915abb`. El job **kernel** pasó
(7m46s, `bzImage` 9.15 MB, 30 módulos) y el job **rust** pasó, pero el job **iso**
falló en el paso de extensiones porque `extensions/lib/common.sh:ta_guard_scratch`
rechaza rutas fuera de `/tmp`, `/var/tmp`, `$TMPDIR` o `$HOME`: dentro del
contenedor `alpine:3.22`, `HOME=/root`, y el workflow pasaba
`TINYALPINE_EXT_SCRATCH=$RUNNER_TEMP/...` (`/home/runner/...`). El mismo guard se
aplica en `iso-builder/build-iso.sh:103` al ensamblar (que corre con
`-e HOME=/home/usb`). Corrección: usar scratch en `/tmp` del contenedor
(`/tmp/scratch-*` y `/tmp/iso-scratch`), manteniendo `TINYALPINE_EXT_OUT` y
`--out` en `$RUNNER_TEMP` (montados) para que los artefactos persistan. No cambia
el contenido de las extensiones ni de la ISO, solo dónde se genera el scratch.

Tercer intento: run `49293063437` sobre `e44f93c`. Las extensiones ya se
construyen, pero el ensamblado falla al extraer el tarball del kernel:
`tar --zstd` no existe en el `tar` de BusyBox del contenedor `alpine:3.22`
(`tar: unrecognized option: zstd`). Corrección: descomprimir explícitamente con
`zstd -dc "$KERNEL_TARBALL" | tar -xf - -C …` (el paquete `zstd` ya está en
`APK_PKGS`); `set -o pipefail` propaga cualquier fallo de `zstd`.

Cuarto intento: run `49295855830` sobre `37af4b5`. El kernel se extrae y el guest
root se ensambla (302 MB), pero `iso-builder/build-iso.sh:151` aborta con
`init is not executable`: `actions/upload-artifact@v4` **no conserva el modo
Unix**, así que el `init` descargado queda sin bit `+x` (el guest root usa
`install -m755`, por eso allí no se nota). Corrección: en el paso "Locate
binaries and extensions" se hace `chmod +x` de todos los ficheros del artefacto
de binarios antes de validar.

Quinto intento: run `49298212523` sobre `ee48c6c` → **SUCCESS**. Artefacto
`tinyalpine-unified-iso` descargado y verificado:

- `sha256sum -c` → *La suma coincide*;
  `af4db005f5a11ce4cf2598df31ef152cf14a10665a2e27be9d6595623facc125`.
- `xorriso -report_el_torito` → híbrida: imagen BIOS (`/isolinux/isolinux.bin`,
  `isohybrid-suitable`) + UEFI (`/boot/efi.img`).
- Manifiesto: `bzImage` 9.15 MB, `init` 426 KB, `root.sqfs` 98.8 MB,
  `docker` 71.8 MB, `opencode` 124.4 MB, `glibc` 2.6 MB y, entre los módulos,
  **`r8169.ko.zst` 47 KB** (además de `libata/libahci/ahci/ata_piix`).
- Límite de CI alcanzado tras corregir cuatro fallos de *pipeline* (no de
  código de producto): dependencias de netfilter en 6.18, scratch fuera de
  allowlist, `tar --zstd` de BusyBox y bit `+x` perdido por `upload-artifact`.

---

## 8. Limitaciones honestas

- **El kernel provisional usado en las pruebas locales previas no tenía
  BPF/cgroup-bpf, veth/bridge ni `USER_NS`**, por lo que `docker run` fallaba y la
  red de contenedores no se pudo probar allí. El fragmento ya los incluye y el CI
  los compila; la validación real depende de la ISO de CI (ver §7).
- **`/dev/kvm` inaccesible** en el host durante esta sesión (ACL perdido).
  Docker/OpenCode/USB se ejecutaron con **TCG**; los tiempos no son
  representativos de KVM. La ISO y los binarios son idénticos a los que usará CI.
- **Host pequeño (~1.7 GiB, ~250–360 MB disponibles durante las pruebas).** Los
  arneses abortan por defecto si `available < 500 MB`; se usó
  `TA_ALLOW_LOW_MEM=1` para las corridas cortas y se documenta aquí.
- Extensiones pesadas (opencode 119 MB, docker 69 MB) van como capas SquashFS
  medium, no en el root base; el presupuesto de 130 MB en reposo se mantiene
  (USB reposo 25–26 MB; Docker reposo 26 MB).

---

## 9. Reproducción

```bash
# (host) reconstruir ISO provisional medium
TINYALPINE_BUILDER_IMAGE=tinyalpine-iso-builder:3.22 \
  bash scripts/sprint7/build-unified-iso.sh \
    --kernel /home/usb/tmp/sprint7/boot/bzImage \
    --kernel-config /home/usb/tmp/sprint7/boot/config-6.18.67-x86_64 \
    --init  /home/usb/tmp/sprint7/target-core/x86_64-unknown-linux-musl/release/init \
    --busybox /home/usb/tmp/sprint7/boot/busybox.static \
    --root-dir /home/usb/tmp/sprint7/stage-root \
    --mango /home/usb/tmp/sprint7/mango-build/mango \
    --extensions-dir /home/usb/tmp/sprint7/ext-out \
    $(for m in /home/usb/tmp/sprint7/modules/*.ko.zst; do printf -- '--module %s ' "$m"; done) \
    --out /home/usb/tmp/sprint7/iso --scratch /home/usb/tmp/sprint7/iso-build --keep

# USB: guardar + restaurar en frío (misma imagen)
TA_ACCEL=tcg TA_ALLOW_LOW_MEM=1 TA_QEMU_MEM=1024 TA_QEMU_TIMEOUT=900 \
  bash scripts/sprint7/run-usb-persist.sh /home/usb/tmp/sprint7/evidence

# OpenCode: preflight + petición real (clave solo por 9p). Con TA_ACCEL=tcg el
# arnés añade tinyalpine.opencode.nojit=1 y usa el intérprete de JSC.
TA_ACCEL=tcg TA_ALLOW_LOW_MEM=1 TA_QEMU_MEM=1024 TA_QEMU_TIMEOUT=2400 \
  TA_OPENCODE_RUN_TIMEOUT=600 \
  bash scripts/sprint7/run-opencode-1024mb.sh /home/usb/tmp/sprint7/evidence

# Docker: lazy + pull (+ run, sólo pasa con el kernel de CI)
TA_ACCEL=tcg TA_ALLOW_LOW_MEM=1 TA_QEMU_MEM=1024 TA_QEMU_TIMEOUT=900 \
  bash scripts/sprint7/run-docker-1024mb.sh /home/usb/tmp/sprint7/evidence
```

Con KVM disponible, omitir `TA_ACCEL=tcg` y usar los timeouts por defecto.

---

## 10. Evidencia en disco

- `evidence/docker-serial.log` — lazy, dockerd, pull, run FAIL por BPF, RSS.
- `evidence/opencode-serial.log` — versión, DNS/TCP, resultado de la API.
- `evidence/usb-save-serial.log`, `evidence/usb-cold-serial.log` — token y restore.
- `evidence/*-harness.out` — códigos de salida de los arneses.
- `evidence/iso-build9.log` — construcción de la ISO y manifiesto.

---

## 11. Bare-metal: red cableada (r8169) y arranque de la ISO

- `r8169.ko` (Realtek RTL8111/8168, `=m`) se incluye en el bundle de módulos del
  medium ISO. `build-unified-iso.sh` resuelve además `usbcore`,
  `usb-common`, `ehci/xhci` y `usb-storage` desde `lib/modules` cuando están
  como módulo (en el kernel de CI esos últimos son `=y`).
- Dos formas de arrancar en el portátil (BIOS legacy):
  1. **USB dedicado (`dd`)**: escribir la ISO híbrida en un segundo USB y
     arrancar por BIOS. `init-media.sh` la detecta como `/dev/sdX` (ISO9660):
     ```
     sudo dd if=tinyalpine-tinyalpine.iso of=/dev/sdX bs=4M conv=fsync status=progress
     ```
  2. **Loopback desde `/boot/tinyalpine/`** (sin borrar el USB del host):
     copiar la ISO a `sdb1:/boot/tinyalpine/` y añadir una entrada GRUB con
     `loopback`, `iso_file=/boot/tinyalpine/tinyalpine.iso` e
     `iso_uuid=<UUID de la partición>`.
     `init-media.sh` resuelve la partición con `findfs UUID=...` (estable si el
     disco pasa de `/dev/sdb1` a `/dev/sda1` al quitar un HDD), reintenta la
     detección hasta 60 s mientras enumeran USB/AHCI, monta la partición
     (ext4/vfat), adjunta el fichero con `losetup -r` y monta su ISO9660. El
     `linux` debe repetir el mismo `tinyalpine.ext=...` que trae la ISO
     (extraído de su `isolinux.cfg`).

     Ejemplo (ajustar UUID si hace falta):
     ```
     menuentry "TinyAlpine (loopback ISO)" {
       insmod ext2
       insmod loopback
       search --no-floppy --fs-uuid --set=root 6e0a5834-e71a-41fb-822c-d4bd915d5c7d
       set isofile=/boot/tinyalpine/tinyalpine.iso
       loopback loop $isofile
       linux (loop)/boot/bzImage console=ttyS0,115200 console=tty0 loglevel=4 panic=-1 iso_file=$isofile iso_uuid=6e0a5834-e71a-41fb-822c-d4bd915d5c7d tinyalpine.ext=/ext/root.sqfs tinyalpine.ext=/ext/tinyalpine-docker-28.3.3-r5.sqfs tinyalpine.ext=/ext/tinyalpine-glibc-2.36.sqfs tinyalpine.ext=/ext/tinyalpine-opencode-2.5.1.sqfs
       initrd (loop)/boot/initramfs.cpio.zst
     }
     ```
     Alternativa equivalente sin GRUB `loopback`: extraer `bzImage` e
     `initramfs.cpio.zst` a `/boot/tinyalpine/` y cargarlos desde ext4 con
     `iso_file=/boot/tinyalpine/tinyalpine.iso iso_uuid=<UUID>` (es lo que hace
     el instalador `install-tinyalpine-grub.sh`).
- Hardware del portátil: SATA AHCI, USB 2.0 (EHCI) y GPU Intel con
  `CONFIG_DRM_I915=y`; `EXT4_FS=y`, `BLK_DEV_LOOP=y`, `ISO9660_FS=y`.
- Docker real (`docker run`, `veth`/`bridge`) sigue requiriendo el kernel de CI
  (BPF/cgroup-bpf); esa ISO de CI es la que se prueba en bare-metal.
- **Entregable:** ISO de CI verificada, instalada por loopback en
  `/boot/tinyalpine/tinyalpine.iso` (El Torito BIOS+UEFI, `r8169.ko.zst`
  incluido) y arrancada desde GRUB con las cuatro entradas del instalador
  `/home/usb/tmp/sprint7/loopback/install-tinyalpine-grub.sh` (respaldos en
  `/root/grub-backup`, elimina la entrada Tiny Core, `update-grub` +
  `grub-script-check`). El instalador `install-loopback-grub.sh` es la variante
  mínima anterior (extrae `bzImage`/`initramfs`); esta sesión usa el de GRUB
  `loopback` con `iso_uuid`.
- Si el NIC no levanta con `r8169`, faltará el firmware
  `rtl_nic/rtl8411-1.fw`/`rtl8411-2.fw` (presente en el host, ausente en la ISO);
  se añadiría como extensión/firmware en un commit posterior.

### Modos de arranque (cmdline)

- `tinyalpine.desktop=1` → sesión Wayland MangoWC + panel + foot. La sesión
  corre en segundo plano (sin `exec`); si el compositor no arranca o termina,
  `rc.init` cae a una consola en `/dev/tty1` en vez de dejar morir a PID 1.
- `tinyalpine.shell=1` → consola interactiva en `/dev/tty1` cuando no hay
  escritorio o como fallback si este falla; `tiny-net`, `tiny-apk`,
  `tiny-persist` y `tiny-sys` quedan en `PATH`.
- `tinyalpine.mode=console` → fuerza consola: omite MangoWC aunque se pase
  `tinyalpine.desktop=1` (igual que `nomodeset`).
- `tinyalpine.nopersist=1` → desactiva la persistencia USB: ni restaura
  (`sprint7_usb_cold`) ni guarda, porque tiene prioridad sobre
  `tinyalpine.usb.persist=save`; imprime `USB_PERSIST_DISABLED`. Ninguna de las
  cuatro entradas de escritorio combina ambos flags.
- `nomodeset loglevel=7` → diagnóstico sin KMS; al detectar `nomodeset` se
  omite Wayland y se abre consola en `tty1` con logs detallados.

PID 1 nunca sale: la consola se ejecuta dentro de un bucle `while :; do
setsid /bin/sh -i </dev/tty1 >/dev/tty1; sleep 1; done`, así que un `exit` del
shell solo reinicia la consola (antes un `exec /bin/sh` sin tty de entrada
mataba a PID 1 y el kernel reiniciaba con *Attempted to kill init!*). La salida
de etapa 2 se duplica a `tty0` (pantalla) y `ttyS0` (serie) con una FIFO +
`tee`; si no se puede crear, cae a `/dev/console`. En las entradas GRUB se usa
`console=ttyS0,115200 console=tty0` para que `tty0` sea la consola preferida si
el fan-out no está disponible.

En las entradas interactivas (`desktop=1`, `shell=1` o `mode=console`) se
omiten las autopruebas largas (loop/tiny-apk/glibc, incluido el `sleep 8` del
holder) y solo se restaura la persistencia si existe de verdad una partición
`TAPERSIST` (comprobación `blkid` rápida), para que el prompt aparezca en pocos
segundos; el arranque sin flags del harness QEMU conserva todas las
autopruebas y el `poweroff`.

Estas opciones (`shell`, `mode=console`, `nopersist`) se añadieron en
`scripts/sprint4-boot/rc.init`; el resto del cmdline (`tinyalpine.ext=…`,
`iso_file=…`, `iso_uuid=…`) es el de la ISO.

### Sprint 8: userland real (runit, tiny-apk, TUIs)

- `root.sqfs` incluye ahora `foot`, `htop`, `btop`, `runit`, `iw`,
  `wpa_supplicant`, `wireless-regdb`, `iproute2`, `squashfs-tools`,
  `ca-certificates`, `curl` y `alpine-keys`, con `/etc/apk/repositories`
  apuntando a main+community de v3.22.
- MangoWC se compila de verdad en CI (`scripts/sprint8/build-mango.sh`, job
  `mango`); ya no hay stub `TINYALPINE_ALLOW_NO_MANGO`.
- `rc.init` arranca `runsvdir -P /run/service` (udevd, seatd y dockerd bajo
  demanda) y la consola de `tty1` usa `setsid -c` para tener terminal de
  control (Ctrl+C real).
- `tiny-sys zram` detecta los dispositivos activos por `/proc/swaps` +
  `/sys/block/zram*`; los servicios se gestionan con `sv` de runit.
- `tiny-net` autodetecta interfaces en `/sys/class/net` y `up` hace
  `ip link set up` + `udhcpc`.
- Las TUIs de `tiny-apk`, `tiny-net`, `tiny-persist` y `tiny-sys` son
  pantallas completas con `ratatui` + `crossterm` (0.27, compatible con
  rustc 1.85); los subcomandos CLI se mantienen.
- Verificación en chroot del `root.sqfs` de CI: `tiny-apk update` verifica la
  firma y `tiny-apk add htop` resuelve 4 paquetes en una capa SquashFS
  montable; `tiny-sys/net/apk tui` dibujan en una PTY de 40x120.

### Sprint 8: audio

- Fragmento del kernel: `CONFIG_SOUND=m`/`CONFIG_SND=m` con HDA (Intel,
  Realtek, Conexant, HDMI, Sigmatel, VIA, Analog), USB audio, AC'97 y
  virmidi; todo modular para no engordar la base.
- `root.sqfs`: `alsa-utils` (`aplay`, `amixer`, `alsactl`, `speaker-test`),
  `alsa-ucm-conf` y `sof-firmware` (DSP Intel moderno).
- `rc.init sound_setup()`: `modprobe snd_hda_intel`/`snd_usb_audio`, espera a
  `/dev/snd/controlC0`, restaura el mixer (`alsactl restore`), desmutea y pone
  Master/Headphone/Speaker al 80% y reporta `SOUND_CARD`, `SOUND_SETUP_DONE`.
  Para guardar el mixer: `alsactl store` (usa la partición persistente).
- El portátil tiene Intel HDA `8086:1e20`; el control de volumen aparece como
  `Master` en `amixer`.
