<!-- SPDX-License-Identifier: GPL-3.0-or-later -->
# REPORT-004 — Core init (PID 1) y `tiny-persist` (Rust + musl)

- **Rama:** `feat/core-rust-init`
- **Dominio:** B (`core-rs`)
- **Rol:** builder (`Agent-Role: builder`, `Agent-Model: deepseek`)
- **Fecha:** 2026-12-13
- **Base:** `main` @ `b0d43fd`
- **Estado:** código y tests escritos; **sin compilación** (toolchain ausente, §1).

---

## 1. Estado real del toolchain

Verificado con `command -v` en el host de trabajo:

| Herramienta | Estado |
|---|---|
| `rustc` | AUSENTE |
| `cargo` | AUSENTE |
| `rustup` | AUSENTE |
| `rustfmt` / `clippy-driver` | AUSENTE |
| target `x86_64-unknown-linux-musl` | AUSENTE |
| `gcc` | presente (irrelevante para Rust) |

**Decisión (regla dura #6):** no se instaló nada ni se usó `sudo`. No se compiló
ni se ejecutaron los tests. La validación realizada fue **estática**:

1. Parseo de `Cargo.toml` y `.cargo/config.toml` con `python3` `tomllib` (OK).
2. Comprobación de balance de `{}`, `()` y `[]` en ambos binarios (OK).
3. Revisión manual de firmas `libc`, tipos `c_ulong`/`c_int`, y de que cada
   rama divergente (`-> !`) no deja bloques con tipo `()`.
4. Comprobación de cabeceras SPDX en todos los archivos nuevos.

La compilación musl y la ejecución de `cargo test` quedan **pendientes** en un
host con `rustup target add x86_64-unknown-linux-musl`.

---

## 2. Archivos entregados

| Archivo | Contenido |
|---|---|
| `core-rs/.cargo/config.toml` | target musl y `RUSTFLAGS` exactos de AGENTS.md. |
| `core-rs/Cargo.toml` | paquete `tinyalpine-core`, bins `init` y `tiny-persist`, workspace con `tiny-apk`, licencia GPL-3.0-or-later. |
| `core-rs/src/bin/init.rs` | PID 1 temprano (montajes, ZRAM, SquashFS+OverlayFS, `pivot_root`). |
| `core-rs/src/bin/tiny-persist.rs` | backup/restore atómico y verificado de rutas mutables. |
| `docs/reports/REPORT-004-core-init.md` | este informe. |

No se tocó `core-rs/tiny-apk/` ni `core-rs/src/apk/` (otra rama).

### 2.1 Flags de compilación

`core-rs/.cargo/config.toml` fija:

```toml
[build]
target = "x86_64-unknown-linux-musl"

[target.x86_64-unknown-linux-musl]
rustflags = [
    "-C", "target-feature=+crt-static",
    "-C", "opt-level=z",
    "-C", "lto=yes",
    "-C", "strip=symbols",
]
```

Equivale al `RUSTFLAGS` mandatorio de `AGENTS.md` §1.2. `[profile.release]`
refuerza `opt-level="z"`, `lto=true`, `codegen-units=1`, `panic="abort"`,
`strip="symbols"`.

---

## 3. Orden de arranque implementado en `init.rs`

```
[initramfs: /init = binario Rust estático]
 1. logging temprano -> /dev/kmsg (fallback stderr)
 2. mkdir /dev /proc /sys /run /tmp
 3. mount devtmpfs /dev            (nosuid, mode=0755)
    mount proc     /proc           (nosuid,nodev,noexec)
    mount sysfs    /sys            (nosuid,nodev,noexec)
    mount tmpfs    /run            (nosuid,nodev, mode=0755)
    mount tmpfs    /tmp            (nosuid,nodev, mode=1777)
 4. ZRAM:
      hot_add /dev/zramN            (/sys/class/zram-control/hot_add)
      comp_algorithm = zstd         (antes de fijar disksize)
      disksize = min(max(MemTotal/4,16MiB),512MiB), alineado a página
      cabecera swap v1 en el dispositivo (magic SWAPSPACE2)
      swapon(/dev/zramN)
 5. leer cmdline: tinyalpine.ext=, tinyalpine.persist[.fstype]=, tinyalpine.init=
      fallback lista: /etc/tinyalpine/extensions.list, /run/tinyalpine/extensions.list
 6. por cada extensión:
      loop-control -> loopN
      LOOP_SET_FD(imagen)
      mount -t squashfs -o ro,nosuid,nodev /dev/loopN /run/tinyalpine/lower/NN-nombre
 7. upper/work:
      si tinyalpine.persist=<dev>: montar ext4/vfat en /run/tinyalpine/persist
          upperdir=persist/upper  workdir=persist/work
      si no: upperdir=/run/tinyalpine/upper workdir=/run/tinyalpine/work (tmpfs)
 8. mount -t overlay overlay \
      lowerdir=<alto>:...:<base>,upperdir=...,workdir=... /newroot
 9. mover /proc /sys /dev /run /tmp dentro de /newroot (MS_MOVE)
      montar devpts en /newroot/dev/pts y tmpfs en /newroot/dev/shm
10. chdir(/newroot); pivot_root(".", ".oldroot"); umount2("/.oldroot", MNT_DETACH)
11. chdir("/"); execv(init real)  (tinyalpine.init= o init=, default /sbin/init;
      fallbacks /bin/init, /usr/sbin/init) -> shell de emergencia si todo falla
```

Coherencia con `REPORT-001` §7 y `REPORT-002` §6.3: se preserva el orden
`devtmpfs/proc/sys → zram → extensiones → pivot`; las extensiones **no se
copian** a tmpfs, se montan SquashFS de solo lectura.

### 3.1 Mapa de syscalls / operaciones

| Etapa | Operación | Syscall / interfaz | Flags relevantes |
|---|---|---|---|
| `/dev` | devtmpfs | `mount(2)` | `MS_NOSUID` |
| `/proc` | procfs | `mount(2)` | `MS_NOSUID|MS_NOEXEC|MS_NODEV` |
| `/sys` | sysfs | `mount(2)` | `MS_NOSUID|MS_NOEXEC|MS_NODEV` |
| `/run`, `/tmp` | tmpfs | `mount(2)` | `MS_NOSUID|MS_NODEV` |
| ZRAM alta | crear zram | `read(2)` sobre `hot_add` | — |
| ZRAM comp | `comp_algorithm` | `write(2)` sysfs | `zstd` |
| ZRAM tamaño | `disksize` | `write(2)` sysfs | bytes alineados |
| ZRAM swap | cabecera v1 | `open/write/fsync` en `/dev/zramN` | `SWAPSPACE2` |
| ZRAM activar | swap | `swapon(2)` | flags 0 |
| Loop | libre | `ioctl(LOOP_CTL_GET_FREE)` | `/dev/loop-control` |
| Loop | asociar | `ioctl(LOOP_SET_FD)` | imagen `O_RDONLY` |
| SquashFS | montar | `mount(2)` | `MS_RDONLY|MS_NOSUID|MS_NODEV` |
| Overlay | componer | `mount(2)` | `MS_NOSUID|MS_NODEV` |
| Raíz | mover montajes | `mount(2)` | `MS_MOVE` |
| Raíz | pivote | `syscall(SYS_pivot_root)` | — |
| Raíz | soltar oldroot | `umount2(2)` | `MNT_DETACH` |
| Init real | exec | `execv(2)` | entorno heredado |

### 3.2 Orden de `lowerdir`

La lista de extensiones se interpreta **de base a específica**: la primera
línea es la capa más baja y la última la de mayor prioridad. `OVERLAYFS`
interpreta el **primer** elemento de `lowerdir` como el de mayor prioridad, por
eso el código invierte la lista (`lowers.iter().rev()`), produciendo
`app:common:base`. Esto mantiene la semántica de `REPORT-002` §6.3.

### 3.3 Modos de `upper`

- **Persistente:** `tinyalpine.persist=/dev/sdXN` (fstype `ext4` por defecto,
  `tinyalpine.persist.fstype=` para forzar; se intenta `ext4` y `vfat`).
  `upper/` y `work/` viven en esa partición.
- **Volátil:** sin dispositivo persistente, `upper/` y `work/` viven en el
  tmpfs de `/run`, respaldado por ZRAM. Se pierde al apagar, como TinyCore.

---

## 4. Presupuesto de RAM

El init no reserva buffers grandes: sólo se aloja la cabecera de swap (una
página) y `Vec<u8>` de 4 KiB. El consumo relevante es el de los montajes:

| Componente | Coste RAM estimado | Nota |
|---|---|---|
| `init` estático musl | ~200–400 KiB RSS | sin libc dinámica |
| ZRAM `disksize` | ≤ 512 MiB **virtuales**, no residentes | sólo páginas comprimidas reales |
| `lower` SquashFS | páginas de caché bajo demanda | no se descomprime en RAM |
| `upper` volátil | sólo lo escrito (copy-up) | tmpfs+zram |
| `upper` persistente | ~0 RAM de datos | páginas de caché reclamables |

La cota de 130 MB en reposo depende de kernel+userland; este init no añade
buffers proporcionales a RAM. `choose_zram_size` usa `MemTotal/4` con techo de
512 MiB y suelo de 16 MiB, alineado a página, evitando reservar swap
desproporcionado en equipos de 2 GB.

---

## 5. `tiny-persist`: diseño

CLI: `tiny-persist backup <destino>` / `tiny-persist restore <destino>`.
Requiere `root` (o `TINYALPINE_ALLOW_NONROOT=1` para pruebas).

### 5.1 Rutas mutables (fuente `REPORT-002` §7)

Se respaldan: `etc`, `root`, `home`, `var/lib`, `var/log`, `var/spool`,
`var/cache/apk`. Se excluyen explícitamente `var/run`, `var/lock`, `var/tmp`
(volátiles) y `lost+found`. Sockets, FIFOs y nodos de dispositivo se omiten
siempre. `/run`, `/tmp`, `/proc`, `/sys`, `/dev` nunca se recorren.

### 5.2 Formato y atomicidad

```
<destino>/tinyalpine-backup/
├── gen-<epoch>-<pid>/
│   ├── MANIFEST
│   └── data/<ruta-relativa...>
└── CURRENT            # nombre de la generación activa
```

`MANIFEST` (texto, tab-separado):

```
TINYALPINE-PERSIST 1
D\t<modo-octal>\t<rel>
F\t<modo-octal>\t<size>\t<fnv64-hex>\t<rel>
L\t<target>\t<rel>
```

- El backup se construye en `.tmp-<pid>`, se `fsync`ea, se renombra a
  `gen-...` (rename atómico en el mismo FS) y **se verifica releyendo** todos
  los ficheros (`verify_generation`).
- Sólo tras verificar se publica `CURRENT` con `write`+`rename` atómico.
- Se conservan las 2 generaciones más recientes; el resto se poda.
- Restore verifica la generación completa **antes** de tocar `/`, y luego
  instala por fichero con `write` a temporal en el mismo directorio + `fsync`
  + `rename` atómico + `chmod`. No hay ventana de fichero a medias.

### 5.3 Endurecimiento contra symlinks

- El recorrido usa `symlink_metadata` (equivalente `lstat`) y **nunca sigue**
  symlinks: un symlink se registra por su `readlink` y no se desciende.
- Se rechazan rutas con `..`, rutas absolutas, componentes `RootDir`/`Prefix`
  y caracteres de control (`\n`, `\r`, `\t`, `\0`) — no pueden inyectar líneas
  falsas en el manifiesto.
- En restore, `ensure_no_symlink_parents` comprueba con `lstat` que **ningún
  componente padre** sea symlink antes de crear ficheros; evita escribir fuera
  del árbol vía un `/etc` o `/var/lib` enlazado.
- Los symlinks se recrean verbatim (destino permitido) pero nunca se siguen
  durante backup/restore.

### 5.4 Verificación

Checksum `FNV-1a 64` por fichero (offset/tamaño), almacenado en el manifiesto.
Se recalcula:
1. al terminar el backup (antes de publicar `CURRENT`);
2. al empezar el restore (antes de escribir);
3. al copiar cada fichero durante el restore (detección de corrupción en vuelo).

FNV no es criptográfico: detecta corrupción accidental, no un adversario activo
(ver §8).

---

## 6. Elección de dependencias y licencias

| Crate | Versión | Licencia | Uso | Compatibilidad GPLv2 |
|---|---|---|---|---|
| `libc` | `0.2` | MIT **OR** Apache-2.0 | bindings `mount`, `ioctl`, `swapon`, `pivot_root`, `geteuid`… | se elige **MIT**, compatible GPLv2 |

No hay otras dependencias. Se evaluó `rustix` (preferido por AGENTS) pero se
descartó para el primer corte porque:

1. `init` necesita llamadas de bajo nivel que `rustix` no expone de forma
   estable en todas las versiones (`pivot_root`, `swapon`, `LOOP_SET_FD`,
   `LOOP_CTL_GET_FREE`);
2. con toolchain no disponible, minimizar superficie de API reduce el riesgo de
   error de compilación;
3. `libc` es sólo bindings, no enlaza glibc: con `+crt-static` y target musl
   produce un binario **musl estático**.

`Cargo.toml` declara `license = "GPL-3.0-or-later"`. No se incorpora `glibc`,
`systemd`, `GTK`, `Qt` ni `Electron`.

---

## 7. Tests incluidos (no ejecutados)

`src/bin/init.rs`:
- `meminfo_parses_total`
- `zram_size_is_quarter_capped_and_aligned`
- `swap_header_layout_is_valid` (offsets de versión/last_page/uuid y magic)
- `swap_header_rejects_tiny_area`
- `cmdline_extracts_tinyalpine_keys`
- `cmdline_respects_generic_init`
- `extension_lines_parse_names_and_comments`
- `names_are_sanitized`

`src/bin/tiny-persist.rs`:
- `fnv_vectors` (vectores conocidos FNV-1a 64)
- `mutable_and_excluded_prefixes`
- `sanitize_rejects_traversal`
- `manifest_roundtrip`
- `manifest_rejects_unknown_record`
- `generation_names_are_validated`

Ejecución prevista en host con toolchain:
`cargo test --target x86_64-unknown-linux-musl`.

---

## 8. Limitaciones reales

1. **Sin compilación ni tests ejecutados** en este host (§1). Posible deriva de
   API `libc` hasta el primer `cargo build`.
2. **`pivot_root`** exige que el root actual sea un montaje distinto de `/` y
   que el proceso tenga `CAP_SYS_ADMIN`; está pensado para initramfs, no para
   ejecutarse desde un sistema ya arrancado.
3. **Loop devices**: `LOOP_CTL_GET_FREE` requiere `/dev/loop-control`; el
   fallback escanea `/sys/block/loop*/loop/backing_file`. No se configuran
   particiones dentro de la imagen (`LOOP_SET_STATUS64`/partscan).
4. **OverlayFS** requiere `CONFIG_OVERLAY_FS` y límite de `lowerdir`; no se
   gestionan *whiteouts* de desinstalación en caliente (fuera de alcance).
5. **Cabecera swap v1**: implementación mínima (version, last_page,
   nr_badpages, uuid, magic). No se marcan páginas malas ni se soporta
   `mkswap` con tamaño de página distinto de múltiplo de 4096.
6. **Sin udev**: se confía en `devtmpfs`; los nodos de dispositivos aparecen por
   el kernel. Módulos de hardware deben venir como extensiones (coordinación
   Dominio A).
7. **Sin RAID/LVM/dm-crypt**: `tinyalpine.persist` espera un dispositivo de
   bloque ya listo; el desbloqueo/ensamblado no está implementado.
8. **Persistencia no comprimida**: los datos se copian tal cual; en medios
   pequeños convendría compresión (fuera de alcance).
9. **FNV-1a** no es criptográfico; no protege frente a manipulación deliberada
   del medio. Para integridad hostil habría que añadir SHA-256 y firma.
10. **Metadatos**: se preservan modo y contenido; **no** se preservan
    propietario/grupo (requiere `chown` root), `xattrs`, ACLs, hardlinks,
    sparse files ni timestamps.
11. **Atomicidad**: es por fichero y por generación; no existe snapshot
    transaccional de todo `/etc`+`/var` (requeriría overlay/snapshot de FS).
12. **`upper` persistente sin cuota**: un `upper` en ext4/vfat puede crecer sin
    límite; no se aplica presupuesto de RAM/almacenamiento.
13. **Nombres no UTF-8** se omiten en el manifiesto (formato de texto).
14. **`restore` sobre directorios existentes**: no borra ficheros que ya no
    estén en el backup; sólo aplica/sobrescribe lo respaldado.

---

## 9. Próximos pasos

1. Host con `rustup target add x86_64-unknown-linux-musl`; `cargo build` y
   `cargo test` de ambos bins; corregir cualquier deriva de API `libc`.
2. Añadir `scripts/qemu-test` (Dominio A/E) que arranque un initramfs con
   `init` y una extensión base SquashFS y verifique `pivot_root` + login.
3. Medir RSS real de `init` y tiempo `power-on → exec real init` en QEMU `-m 512`.
4. Evaluar migración selectiva a `rustix` cuando se fije la versión de toolchain.
5. Integrar `tiny-persist` con el apagado (`rc.shutdown` equivalente) y con
   `tiny-apk` para la lista de rutas mutables.
