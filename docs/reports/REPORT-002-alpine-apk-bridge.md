<!-- SPDX-License-Identifier: GPL-3.0-or-later -->
# REPORT-002 — Puente Alpine Linux (musl + apk) → TinyAlpine

- **Rama:** `research/alpine-musl-apk`
- **Dominio:** B (`core-rs`)
- **Rol:** builder (`Agent-Role: builder`, `Agent-Model: deepseek`)
- **Fecha de auditoría:** 2026-12-13
- **Estado:** investigación + diseño + stubs. **Sin compilación** (ver §1).

---

## 1. Estado real de toolchain y entorno

La máquina de auditoría (host `Linux 5.10.246-loc-os`, x86_64) **no dispone** de:

| Herramienta            | Estado  |
|------------------------|---------|
| `rustc` / `cargo`      | AUSENTE |
| `rustup`               | AUSENTE |
| target `x86_64-unknown-linux-musl` | AUSENTE |
| `mksquashfs` / `unsquashfs` | AUSENTE |
| `qemu-system-x86_64`   | AUSENTE |

Sí están disponibles: `openssl`, `python3` (3.13), `zstd`, `gcc`, `make`.
El kernel del host **sí** soporta `squashfs` y `overlayfs` (`/proc/filesystems`).

> **Decisión (regla dura #3):** NO se ha instalado toolchain ni target musl, y
> NO se ha compilado nada. El crate `core-rs/tiny-apk` entrega **diseño +
> esquemas + stubs Rust** y un verificador de formato en Python (stdlib). La
> compilación musl queda pendiente para un host con toolchain.

Red: `dl-cdn.alpinelinux.org` accesible (HTTP 200). Descargas sólo en
`/tmp/opencode/alpine-audit` (no se versionan rootfs ni `.apk`).

---

## 2. Artefactos descargados y verificados

Base: `https://dl-cdn.alpinelinux.org/alpine/`. `latest-stable` apunta a **v3.25.0**
(fecha 2026-12-03). Existen directorios hasta `v3.25`.

| Artefacto | URL | SHA-256 | Tamaño |
|-----------|-----|---------|--------|
| minirootfs estable | `latest-stable/releases/x86_64/alpine-minirootfs-3.25.0-x86_64.tar.gz` | `2ca566adec81d9e0002c2a50366c3a139236bfc9b5763165fd02809613bab568` | 3 715 252 B |
| minirootfs edge | `edge/releases/x86_64/alpine-minirootfs-3.25.0-x86_64.tar.gz` | `a88cfe931e72a91baff0afef615dd73823891d9e8971aaa0a414df81d9463e0e` | 3 715 241 B |
| APKINDEX main | `v3.25/main/x86_64/APKINDEX.tar.gz` | (índice, parseado) | 538 876 B |
| paquete zlib | `v3.25/main/x86_64/zlib-1.4-r0.apk` | `c81f2e580754a6bebb9b3a17034082d35cfa275723d5a27c47e8bfdfab18aca7` | 56 759 B |
| paquete alpine-keys | `.../alpine-keys-2.6-r0.apk` | `7da53029da16114e6879e074b59ef3f5a8aab42c01865b91c35f3715d3fd6afb` | 12 200 B |
| paquete alpine-baselayout | `.../alpine-baselayout-3.8.0-r0.apk` | — | 8 291 B |

**Hallazgo:** los minirootfs de `latest-stable` y `edge` (ambos 3.25.0) tienen
**idéntico listado de ficheros** y binarios clave con el **mismo SHA-256**
(`busybox`, `apk`, `ld-musl-x86_64.so.1`); sólo difieren el orden/instante de
empaquetado. En la práctica, edge-minirootfs == stable-minirootfs hoy.

---

## 3. Layout interno del minirootfs

Árbol FHS estándar (`bin dev etc home lib media mnt opt proc root run sbin srv
sys tmp usr var`). Componentes clave:

```
/bin/busybox                 ELF musl, 812 800 B (busybox 1.38.0-r9)
/sbin/apk                    ELF musl, 115 096 B (apk-tools 3.0.11-r0)
/lib/ld-musl-x86_64.so.1     loader+libc musl, 670 312 B
/lib/libc.musl-x86_64.so.1   -> ld-musl-x86_64.so.1
/etc/apk/arch                "x86_64"
/etc/apk/repositories        cdn.alpinelinux.org/v3.25/{main,community}
/etc/apk/world               alpine-baselayout alpine-keys alpine-release
                             apk-tools busybox musl-utils
/etc/apk/keys/*.rsa.pub      3 claves RSA (4a6a0840, 5261cecb, 6165ee59)
/etc/apk/protected_paths.d/  (vacío)
/lib/apk/db/installed        BD de paquetes instalados (texto)
/lib/apk/db/scripts.tar.gz   scripts .pre/.post/.trigger de los instalados
/lib/apk/db/triggers         rutas monitorizadas por triggers
/lib/apk/exec/               (vacío)
```

Repositorios configurados (`/etc/apk/repositories`):
`https://cdn.alpinelinux.org/v3.25/main` y `.../community`.
El `world` inicial confirma que la base es exactamente:
`alpine-baselayout`, `alpine-keys`, `alpine-release`, `apk-tools`, `busybox`,
`musl-utils`.

> **Nota crítica:** la base trae **apk-tools 3.0.11**, no la serie 2.x. Aun así,
> los repositorios de v3.25 siguen sirviendo paquetes en formato **`.apk` v2**
> (concatenación de streams gzip; verificado abajo). Hay que vigilar la
> transición al formato ADB de apk3.

---

## 4. Formato de paquetes (verificado empíricamente)

### 4.1 `.apk` v2 = 3 miembros gzip concatenados

Verificado con `zlib-1.4-r0.apk`, `alpine-keys-2.6-r0.apk`,
`alpine-baselayout-3.8.0-r0.apk` mediante `tools/apk-inspect.py`:

| Miembro | Contenido | Comprimido (zlib) | Sin comprimir |
|---------|-----------|-------------------|---------------|
| 0 — firma | tar con `.SIGN.RSA.<key>` (512 B) | 719 B | 2 048 B |
| 1 — control | tar con `.PKGINFO` + scripts | 527 B | 2 560 B |
| 2 — datos | tar con el árbol de ficheros | 55 513 B | 122 880 B |

`alpine-baselayout` incluye en el **control** los scripts
`.pre-install`, `.post-install`, `.pre-upgrade`, `.post-upgrade`
(y en otros paquetes `.trigger`).

### 4.2 Firmas criptográficas

- Clave: **RSA-4096** (`openssl rsa -text` → `Public-Key: (4096 bit)`), firma
  de **512 bytes** en `.SIGN.RSA.alpine-devel@lists.alpinelinux.org-<id>.rsa.pub`.
- Esquema: **RSA PKCS#1 v1.5 + SHA-1**.
- **Qué se firma (verificado con `openssl dgst -sha1 -verify`):**
  - en un `.apk`: los **bytes comprimidos del stream de control** (miembro 1);
  - en `APKINDEX.tar.gz`: los **bytes comprimidos del stream de datos** (miembro 1).
  - Verificar sobre el stream *sin comprimir* **falla**; SHA-256 **falla**.
- Consecuencia de diseño: para validar hay que conservar el **rango comprimido**
  del stream firmado, no sólo el tar descomprimido.

### 4.3 `APKINDEX.tar.gz` = 2 miembros gzip

| Miembro | Contenido |
|---------|-----------|
| 0 — firma | tar con `.SIGN.RSA.<key>` (512 B) |
| 1 — datos | tar con `DESCRIPTION` (`v3.25.0-149-gbb75373d209`) y `APKINDEX` |

`APKINDEX` (main/x86_64) contiene **6 100 paquetes**. Formato: registros de
líneas `X:valor`, separados por **línea en blanco**.

### 4.4 Checksums (codificación `Q1`)

Formato textual: `Q1` + base64(digest SHA-1) (20 bytes). Significado:

| Campo | Fórmula **verificada** |
|-------|------------------------|
| `C:` (identidad de paquete) | `Q1` + base64(`sha1(stream de control COMPRIMIDO)`) |
| `Z:` (checksum de fichero) | `Q1` + base64(`sha1(contenido del fichero)`) |
| `.PKGINFO datahash` | `sha256(stream de datos COMPRIMIDO)` |

Comprobaciones realizadas:
- `C:` de `zlib-1.4-r0` = `Q1qDG2JUDatFRrLWszVx3sU+o38Qo=` == sha1(control comprimido). ✔
- `Z:` de `bin/busybox` == sha1(`/bin/busybox` extraído). ✔
- `datahash` de zlib/alpine-keys/baselayout == sha256(datos comprimidos). ✔

> Truco de validación: **`datahash` es sobre el gzip, no sobre el tar**. Un
> lector que sólo descomprima y hashee el tar obtendrá un valor distinto y
> rechazará paquetes válidos.

---

## 5. Esquema del parser de APKINDEX (Rust)

Implementado en `core-rs/tiny-apk/src/index.rs`. Campos y tipos:

| Código | Campo Rust | Tipo |
|--------|-----------|------|
| `C` | `checksum` | `Checksum` (`algo` + `digest [u8;20]`) |
| `P` | `name` | `String` |
| `V` | `version` | `AlpineVersion` |
| `A` | `arch` | `String` |
| `S` | `size` | `u64` |
| `I` | `installed_size` | `u64` |
| `T` | `description` | `String` |
| `U` | `url` | `String` |
| `L` | `license` | `String` |
| `o` | `origin` | `String` |
| `m` | `maintainer` | `String` |
| `t` | `build_time` | `i64` |
| `c` | `commit` | `String` |
| `k` | `provider_priority` | `Option<u32>` |
| `D` | `depends` | `Vec<Dependency>` |
| `p` | `provides` | `Vec<Provides>` |
| `i` | `install_if` | `Vec<InstallIf>` |

Códigos presentes en el índice de v3.25 (factual): `A C D I L P S T U V c i k
m o p t`. La BD **instalada** (`/lib/apk/db/installed`) añade `q` (replaces
priority), `r` (replaces), `F` (directorio), `R` (fichero), `Z` (checksum),
`a`/`M` (metadatos `uid:gid:modo`); modelada por `InstalledEntry` en
`container.rs`.

Tipos de dependencia:

```rust
pub enum DepName { Package(String), Soname(String), Command(String), PkgConfig(String) }
pub struct Dependency { name: DepName, op: Option<DepOp>, version: Option<AlpineVersion>, conflict: bool }
pub enum DepOp { Eq, Gt, Ge, Lt, Le, Fuzzy }
```

`so:` (SONAME), `cmd:` (comando), `pc:` (pkg-config) y `!pkg` (conflicto) se
parsean desde el mismo token. `provides` puede llevar versión (`so:libz.so.1=1.4`).

`.PKGINFO` (clave = valor) se modela en `container.rs::PkgInfo`, incluyendo
`datahash: [u8;32]`, `replaces`, `replaces_priority` y scripts en
`ControlSection::scripts` (`Scripts`).

---

## 6. Diseño de `tiny-apk` (Rust, musl)

Pipeline y módulos (detalle en `core-rs/tiny-apk/DESIGN.md`):

```
repos → [index] parse+verifica APKINDEX → [resolver] grafo → [fetch] .apk+verifica
     → [build] extrae a DISCO → mksquashfs -comp zstd → [mount] loop,ro + overlayfs → /
```

| Módulo | Contrato |
|--------|----------|
| `index` | structs `IndexEntry`, `Dependency`, `Provides`, `InstallIf`, `Checksum`; `parse_apkindex()` real (stdlib-only). |
| `version` | `AlpineVersion` (`epoch`-less, `-rN`, sufijos `_alpha.._p`); `Ord` documentado como aproximación de `apk_version.c` (faltan golden tests). |
| `container` | `ApkContainer`, `ControlSection`, `PkgInfo`, `Scripts`, `InstalledEntry`; `split_apk_members`/`verify_signature`/`verify_datahash` como contratos (requieren `flate2`/`rsa`/`sha1`/`sha2`). |
| `resolver` | `RepoIndex`, `RepoPolicy`, `ResolveRequest`, `ResolvedPackage`, `ResolveError`; `best_candidate` implementado (prioriza repo→`k:`→versión); `resolve()` pendiente (greedy + backtracking acotado). |
| `layer` | `LayerSpec` (`mksquashfs_argv`, `mount_argv`), `OverlayPlan` (`overlay_options`), `UpperSpec`, `MountPolicy`. |
| `mutable` | tabla `MUTABLE_PATHS` + `policy_for()` (prefijo más específico). |

### 6.1 Resolución de dependencias
- Raíces = `/etc/apk/world` (y grupos pedidos).
- Candidatos = paquetes con ese nombre **o** que lo `provides` (`so:/cmd:/pc:`).
- Selección: mayor prioridad de repo (main > community > edge), luego `k:`,
  luego versión.
- Conflictos `!pkg`, ciclos detectados; `install_if` se aplica al estabilizar.
- `replaces`/`replaces_priority` se usan al **actualizar**, no al resolver nuevo.

### 6.2 Conversión a SquashFS
- **Build-time, offline** (host con `mksquashfs`), nunca en el sistema vivo.
- Se extrae el `data.tar` de cada `.apk` a un **staging en disco** (jamás a
  `tmpfs`/`/`), respetando `uid/gid/modo`, y se empaqueta:
  `mksquashfs <staging> <grupo>.sqfs -comp zstd -noappend -all-root`.
- Capas: `base` (musl, busybox, apk-tools, baselayout, keys, release) +
  `common` (compartido) + una capa por **grupo lógico** (`docker`, `graphical`…).

### 6.3 Montaje sin descomprimir en RAM
```
mount -t squashfs -o loop,ro grupo.sqfs /run/tinyapk/lower/grupo
mount -t overlay overlay \
  -o lowerdir=<app>:<common>:<base>,upperdir=<persist|tmpfs>,workdir=<...> \
  /run/tinyapk/merged
pivot_root /run/tinyapk/merged /run/tinyapk/merged/.oldroot
```
- El **primer** `lowerdir` tiene prioridad (lo específico gana a la base).
- `/proc`, `/sys`, `/dev`: `devtmpfs`/`procfs`/`sysfs` tras el `pivot_root`.
- `/run`, `/tmp`: `tmpfs` aparte; nunca en la capa persistente.
- Modo volátil: `upperdir` en `tmpfs` respaldado por `zram`. Modo persistente:
  `upperdir` en partición de datos.

> SquashFS es de solo lectura: no hay borrados en caliente. "Desinstalar" =
> reconstruir la capa (offline) o escribir *whiteout* en el `upper`.

---

## 7. Rutas mutables persistentes (OverlayFS)

Fuente de verdad: `core-rs/tiny-apk/src/mutable.rs` (`MUTABLE_PATHS`).
Políticas: **P** = persistente (`upper` en partición de datos), **V** = volátil
(`zram`/`tmpfs`), **E** = efímero (`tmpfs` dedicado, nunca persistir),
**K** = montaje del kernel.

| Ruta | Pol. | Qué escribe / por qué |
|------|------|------------------------|
| `/etc` | P | configuración global |
| `/etc/apk`, `/etc/apk/keys`, `/etc/apk/repositories`, `/etc/apk/world` | P | repos, claves de confianza, paquetes raíz |
| `/etc/passwd`, `/etc/shadow`, `/etc/group` | P | cuentas; `shadow` modo 640 root:shadow |
| `/etc/hostname`, `/etc/hosts`, `/etc/resolv.conf` | P | identidad y DNS |
| `/etc/ssh` | P | claves de host (regenerar sólo en primer arranque) |
| `/etc/ssl` | P | certificados CA |
| `/etc/network`, `/etc/udhcpc` | P | configuración de red |
| `/etc/crontabs`, `/etc/local.d`, `/etc/runlevels` | P | cron y servicios OpenRC |
| `/var` | P | datos variables |
| `/var/lib/docker` | P | imágenes/volúmenes/contenedores (pesado → partición aparte) |
| `/var/lib/postgresql`, `/var/lib/mysql`, `/var/lib/redis`, `/var/lib/nginx` | P | bases de datos y caché |
| `/var/log` | P | logs (opcional rotar a zram) |
| `/var/spool` (cron, mail) | P | colas |
| `/var/cache/apk` | P | caché de `.apk` |
| `/var/tmp` | V | temporales ligeros |
| `/run` | E | tmpfs: PID files y sockets |
| `/var/run` | E | symlink → `/run` |
| `/run/docker.sock` | E | socket de dockerd |
| `/run/postgresql` | E | socket Unix de PostgreSQL |
| `/tmp` | E | tmpfs |
| `/proc`, `/sys`, `/dev` | K | procfs/sysfs/devtmpfs |
| **`/lib/apk/db`** | P | BD nativa de apk (`installed`, `scripts.tar.gz`, `triggers`); **escribible** |

### 7.1 Caso especial: `/lib/apk/db`
`/lib` vive en la capa de **solo lectura**, pero apk necesita escribir
`/lib/apk/db/{installed,scripts.tar.gz,triggers}`. Opciones:
1. `tiny-apk` mantiene **su propia BD** en `/var/lib/tinyapk` (persistente) y no
   usa la de apk; los scripts/triggers se ejecutan contra el `upper` del overlay.
2. Si se requiere compatibilidad con `apk` nativo, montar `/lib/apk/db` como
   `bind` de un directorio en `upper` (copy-up inicial de los ficheros base).

Se recomienda (1) para TinyAlpine; (2) sólo como *compat shim* opcional.

### 7.2 Sockets y claves
- **Nunca** persistir `/run/*.sock` ni PID files: se recrean al arrancar cada
  servicio (rocket: `/run/docker.sock`, `/run/postgresql/.s.PGSQL.5432`).
- **Sí** persistir claves: `/etc/apk/keys`, `/etc/ssh/ssh_host_*`,
  `/etc/ssl/certs`, `/root/.ssh`, `/home/*/.ssh`.
- `/etc/machine-id` y semillas RNG: persistir y regenerar en primer arranque.

---

## 8. Riesgos

1. **Toolchain ausente:** nada compilado; el crate es diseño/stubs. Riesgo de
   deriva entre diseño y código hasta que exista host con `x86_64-...-musl`.
2. **SHA-1** en firmas (débil); es el estándar actual de apk v2. No se puede
   "endurecer" sin romper compatibilidad; mitigación = pinning de claves.
3. **apk-tools 3.x / formato ADB:** v3.25 trae apk 3.0.11; hoy los repos sirven
   v2 (verificado), pero la transición a ADB/v3 puede romper el parser.
4. **OverlayFS:** requiere `CAP_SYS_ADMIN` + `loop`; límite de nº de `lowerdir`;
   *whiteouts* y *copy-up* si se modifica en caliente.
5. **Scripts de paquete** asumen `/` escribible: deben correr contra el `upper`.
   Algunos (p. ej. `addgroup` de baselayout) fallan si `/etc/group` es de solo
   lectura → obligatorio overlay escribible para `/etc`.
6. **Paridad de versiones:** `AlpineVersion` es aproximación; requiere *golden
   tests* contra `apk version -t` antes de producción.
7. **RAM 2 GB:** un `mksquashfs` mergado de miles de paquetes es pesado → debe
   hacerse **offline** en host de build, no en el sistema vivo.
8. **Kernel:** `squashfs` (con zstd) y `overlay` deben estar compilados en el
   kernel de TinyAlpine (coordinación con Dominio A).

---

## 9. Entregables y próximos pasos

Entregado en esta rama:
- `core-rs/tiny-apk/DESIGN.md` — arquitectura.
- `core-rs/tiny-apk/Cargo.toml` — manifiesto (build musl documentado, no ejecutado).
- `core-rs/tiny-apk/src/{lib,index,version,container,resolver,layer,mutable}.rs` — esquemas/stubs con SPDX.
- `core-rs/tiny-apk/tools/apk-inspect.py` — verificador de formato (stdlib; reproducido con éxito sobre `.apk` e índice reales).
- `docs/reports/REPORT-002-alpine-apk-bridge.md` — este informe.

Próximos pasos (`feat/tiny-apk`, Sprint 1):
1. Host con `rustup target add x86_64-unknown-linux-musl`; fijar deps
   (`flate2`,`tar`,`sha1`,`sha2`,`rsa`,`base64`) y compilar.
2. Golden tests de `AlpineVersion` contra `apk version -t`.
3. Implementar `split_apk_members` + verificación de firma/`datahash` en Rust.
4. Resolutor con backtracking + manejo de `install_if`/`replaces`.
5. PoC de capa: base mínima → `.sqfs` zstd → montaje loop+overlay en QEMU.

---

## 10. Criterio de cierre (para el revisor hy4-B)

- [x] Esquema del parser de `APKINDEX` (structs Rust concretas + tabla de campos).
- [x] Estrategia SquashFS + OverlayFS (pipeline, orden de `lowerdir`, `upper`).
- [x] Lista de rutas mutables persistentes (`MUTABLE_PATHS`, §7).
- [x] Formato `.apk`/`APKINDEX`, firmas y scripts **verificados con paquetes reales**.
- [x] Estado real de toolchain documentado (§1) y ausencia de compilación declarada.
- [ ] **Pendiente de la revisión:** compilación musl (no posible en este host).
