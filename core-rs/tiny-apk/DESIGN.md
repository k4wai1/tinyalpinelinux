<!-- SPDX-License-Identifier: GPL-3.0-or-later -->
# tiny-apk — Diseño (Dominio B / core-rs)

> Estado: **diseño + stubs**. El host de auditoría NO tiene toolchain Rust
> (`rustc`/`cargo`/`rustup`) ni target `x86_64-unknown-linux-musl`, así que
> **nada de este crate se ha compilado**. Ver `docs/reports/REPORT-002-alpine-apk-bridge.md`
> §1 "Estado real de toolchain".

## 1. Objetivo

`tiny-apk` traduce el modelo de paquetes de Alpine Linux (`musl` + `.apk` v2) al
modelo volátil de TinyAlpine: en lugar de extraer paquetes a `/` (que en
TinyAlpine es `tmpfs`/RAM), cada paquete o *grupo lógico* se convierte en una
imagen **SquashFS (zstd)** de solo lectura que se monta con `loop` y se compone
con **OverlayFS**. El estado mutable (`/etc`, `/var`, sockets, claves, bases de
datos) vive en una capa `upper` explícita (persistente o volátil en `zram`).

Restricciones duras heredadas de `AGENTS.md`:

- Target único `x86_64-unknown-linux-musl`, estático (`+crt-static`, LTO, `opt-level=z`).
- GPL-3.0-or-later en todo fuente/script.
- Prohibido `glibc`, `systemd`, `GTK`, `Qt`, `Electron`.
- Prohibido descomprimir `.apk` en `/` (`tmpfs`): montaje SquashFS + `overlayfs`.
- Presupuesto 2 GB RAM; base en reposo ≤130 MB.

## 2. Pipeline

```
repos (/etc/apk/repositories)
   │  GET <repo>/x86_64/APKINDEX.tar.gz
   ▼
[index]  split 2 miembros gzip (firma + datos)
   │      verifica RSA-4096/SHA-1 sobre el miembro de datos comprimido
   │      parsea APKINDEX (registros separados por línea en blanco)
   ▼
[resolver]  grafo de dependencias (D:, p:, i:, k:, conflictos, versiones)
   │        world (/etc/apk/world) como raíces
   ▼
[fetch]  GET <repo>/x86_64/<P>-<V>.apk
   │     split 3 miembros gzip (firma + control + datos)
   │     verifica firma RSA-4096/SHA-1 sobre control comprimido
   │     verifica datahash = SHA-256 sobre datos comprimidos
   ▼
[build]  extrae data.tar a staging en DISCO (nunca tmpfs)
   │     mksquashfs -comp zstd  →  <grupo>.sqfs  (offline, host de build)
   ▼
[mount]  loop,ro squashfs  →  lowerdir
          overlayfs(lowerdir=capa_N:...:capa_1, upperdir=<persistente|zram>)
          montado sobre /
```

### 2.1 Capas

- **base**: `musl`, `busybox`, `apk-tools`, `alpine-baselayout(-data)`,
  `alpine-keys`, `alpine-release`, `musl-utils`, `openrc`/init propio.
- **grupo lógico**: p. ej. `docker`, `rust-toolchain`, `graphical`. Un `.sqfs`
  por grupo, con las dependencias resueltas *dentro* del grupo; los paquetes
  compartidos se colocan en `base` o en una capa `common`.
- Orden de `lowerdir` en OverlayFS: **el primero de la lista tiene prioridad**.
  Se ordena `app_grupo : common : base` para que lo específico gane.

> SquashFS es de solo lectura: no hay borrados en caliente. "Desinstalar" =
> reconstruir la capa del grupo (offline) o marcar *whiteout* en `upper`.
> `tiny-apk` no borra ficheros de `lower`.

## 3. Módulos (ver `src/`)

| Módulo        | Responsabilidad                                                        |
|---------------|------------------------------------------------------------------------|
| `index.rs`    | Structs del parser de `APKINDEX` y de `.PKGINFO`; campos y tipos.      |
| `version.rs`  | `AlpineVersion` y comparación (aprox. de `apk_version.c`).             |
| `container.rs`| Contenedor `.apk` v2: separación de los 3 streams gzip y verificación. |
| `resolver.rs` | Grafo de dependencias, proveedores (`so:`,`cmd:`,`pc:`), `install_if`. |
| `layer.rs`    | Plan de capas SquashFS + OverlayFS (`OverlayPlan`, `LayerSpec`).       |
| `mutable.rs`  | Tabla de rutas mutables y su política de persistencia.                 |
| `lib.rs`      | Reexports.                                                             |

## 4. Formato `.apk` v2 (verificado empíricamente)

`archivo.apk` = concatenación de **3 miembros gzip** independientes:

1. **firma** — tar con `.SIGN.RSA.<keyname>` (RSA-4096 → 512 bytes).
   Firma `SHA-1` (PKCS#1 v1.5) del **stream de control comprimido** (miembro 2).
2. **control** — tar con `.PKGINFO` y scripts opcionales
   (`.pre-install`, `.post-install`, `.pre-upgrade`, `.post-upgrade`, `.trigger`).
3. **datos** — tar con el árbol de ficheros.

`APKINDEX.tar.gz` = **2 miembros gzip**: firma (tar con `.SIGN.RSA.*`) + datos
(tar con `DESCRIPTION` y `APKINDEX`). La firma cubre el stream de datos comprimido.

Checksums (codificación `Q1` = marca + base64):

- `C:` (identidad de paquete) = `Q1` + base64(`sha1(control comprimido)`).
- `Z:` (checksum de fichero) = `Q1` + base64(`sha1(contenido del fichero)`).
- `.PKGINFO datahash` = `sha256(datos comprimidos)` (¡no el tar sin comprimir!).

## 5. Esquema de datos resumido (detalle en `src/index.rs`)

```rust
pub struct IndexEntry {
    pub checksum: Checksum,          // C: Q1+base64(sha1)
    pub name: String,                // P:
    pub version: AlpineVersion,      // V:
    pub arch: String,                // A:
    pub size: u64,                   // S: bytes del .apk
    pub installed_size: u64,         // I:
    pub description: String,         // T:
    pub url: String,                 // U:
    pub license: String,             // L:
    pub origin: String,              // o:
    pub maintainer: String,          // m:
    pub build_time: i64,             // t:
    pub commit: String,              // c:
    pub provider_priority: Option<u32>, // k:
    pub depends: Vec<Dependency>,    // D:
    pub provides: Vec<Provides>,     // p:
    pub install_if: Vec<Dependency>, // i:
}
```

## 6. Estrategia de montaje

```text
mkdir -p /run/tinyapk/{merged,work,upper}
mount -t squashfs -o loop,ro grupo.sqfs /run/tinyapk/lower/grupo
mount -t overlay overlay \
  -o lowerdir=/run/tinyapk/lower/app:/run/tinyapk/lower/base,\
     upperdir=/run/tinyapk/upper,workdir=/run/tinyapk/work \
  /run/tinyapk/merged
# pivot_root / switch_root → /run/tinyapk/merged
```

- Modo **volátil**: `upperdir` en `tmpfs` respaldado por `zram` (se pierde al
  apagar). Modo **persistente**: `upperdir` en la partición de datos.
- `/run`, `/var/run`, `/tmp` se montan `tmpfs` aparte (nunca se persisten).
- `/proc`, `/sys`, `/dev` se montan tras el `pivot_root`.

## 7. Riesgos principales

1. **Sin toolchain musl en el host** → no verificable aquí; sólo diseño/stubs.
2. **SHA-1** en firmas (débil criptográficamente, pero es el estándar actual de apk v2).
3. **apk-tools 3.x** (v3.25 trae `apk-tools 3.0.11`): introduce formato ADB; los
   repos aún sirven `.apk` v2 (verificado), pero hay que vigilar el cambio.
4. **OverlayFS** requiere `CAP_SYS_ADMIN` + `loop`; límite de `lowerdir` y
   complejidad de *whiteouts* si se desinstala en caliente.
5. **Scripts de paquete** asumen `/` escribible: se ejecutan contra el `upper`
   del overlay (copy-up), nunca contra el `lower` de solo lectura.
6. **Comparación de versiones** debe tener paridad exacta con `apk_version.c`
   (sufijos `_alpha`..`_p`, `-rN`); los stubs son aproximación.
7. **`/lib/apk/db`** es la BD nativa de apk y debe ser escribible: `tiny-apk`
   mantiene su propia BD en `/var/lib/tinyapk` y redirige/ignora la de apk.
