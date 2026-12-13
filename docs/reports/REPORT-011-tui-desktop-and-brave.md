<!-- SPDX-License-Identifier: GPL-3.0-or-later -->
# REPORT-011 — TUI desktop fixes, isolated glibc and Brave Origin

- **Rama:** `feat/sprint3-desktop-and-glibc-ext`
- **Dominios:** C (`desktop/`) y D (`extensions/`)
- **Rol:** builder (`Agent-Role: builder`, `Agent-Model: deepseek`)
- **Fecha:** 2026-12-13
- **Base:** `main` @ `e832c3b`
- **Estado:** cambios de escritorio, entradas de launcher, extensión glibc
  aislada y receta Brave Origin entregados. Tests Rust, build musl, validación
  Docker del cargador glibc y build completo de Brave Origin ejecutados (ver
  §6). `shellcheck` no está disponible en el host.

---

## 1. Resumen ejecutivo

Este sprint corrige el bug de Caps Lock del launcher, expone las TUI del
sistema en el launcher a través de `foot`, y añade dos extensiones SquashFS:

1. `extensions/glibc-loader/` — un cargador glibc **autocontenido** bajo
   `/opt/glibc` dentro de la propia imagen. La base sigue siendo 100 % musl y
   no se copia nada a `/`. Sin demonios ni procesos de arranque: RSS en reposo
   0 B.
2. `extensions/brave-origin/` — Brave Origin oficial, recortado a locales
   ES/EN, con caché forzada a disco/USB y modos `ondemand`/`ephemeral` para
   equipos de 2 GB. El artefacto no se versiona; la receta fija SHA-256.

Todo el glue nuevo es GPL-3.0-or-later. Brave y glibc son componentes
separados que conservan sus licencias upstream.

---

## 2. Fix de Caps Lock (`desktop/tiny-ui/src/keymap.rs`)

El código anterior leía el bit de **Shift** (`1 << 0`) del mask `locked`:

```rust
self.caps = locked & Self::SHIFT != 0;   // bug
```

XKB asigna `Shift` al bit 0, **`Lock` al bit 1**, `Control` al bit 2 y `Mod1`
al bit 3. El fix declara las máscaras con desplazamientos explícitos y usa
`LOCK`:

```rust
pub const SHIFT: u32 = 1 << 0;
pub const LOCK: u32 = 1 << 1;
pub const CONTROL: u32 = 1 << 2;
pub const ALT: u32 = 1 << 3;

self.caps = locked & Self::LOCK != 0;
```

Tests nuevos:

- `modifiers_apply_reads_lock_bit_for_caps`: un Shift deprimido no activa
  Caps; el bit 1 bloqueado sí; el bit 0 bloqueado (el bug antiguo) no.
- `caps_lock_changes_only_letter_case`: Caps convierte letras (`A`) pero no
  dígitos, y Shift+Caps vuelve a minúscula.
- `letters_follow_shift_and_caps` ya cubría la interacción en `translate()`.

Resultado: `cargo test` → **15 pasaron, 0 fallaron** (7 `tiny-ui`, 6
`tiny-launcher`, 2 `tiny-panel`).

---

## 3. Entradas de launcher para las TUI del sistema

Se añadieron cuatro entradas en `desktop/applications/`:

| Archivo | `Exec` | Nombre |
|---|---|---|
| `tiny-apk.desktop` | `foot -e tiny-apk` | TinyAPK Package Manager |
| `tiny-persist.desktop` | `foot -e tiny-persist` | TinyPersist Backup |
| `tiny-net.desktop` | `foot -e tiny-net` | TinyNet Network Setup |
| `tiny-sys.desktop` | `foot -e tiny-sys` | TinySys System Monitor |

Decisiones:

- `Terminal=false` porque el propio `Exec` ya abre `foot`; con
  `Terminal=true` el launcher envolvería el comando en otra terminal.
- No se usa `TryExec`: la entrada debe verse aunque el binario de `core-rs`
  todavía no esté instalado; `foot` reporta el error al abrirla.
- `desktop/packaging/install-applications.sh` las instala en
  `/etc/tinyalpine/applications`, el primer directorio que escanea
  `tiny-launcher` (`Loader::from_environment`).
- `desktop/tiny-launcher/src/desktop.rs` se refactorizó para separar
  `parse_desktop(text, id)` de la lectura de archivo. Un test unitario parsea
  las cuatro entradas **reales** con `include_str!` y exige
  `argv == ["foot","-e",<id>]`, `terminal == false` y nombre no vacío.

No se implementaron los binarios `tiny-*`: pertenecen a `core-rs/` y a otra
rama. Esta entrega solo aporta las entradas válidas y su instalación.

---

## 4. Cargador glibc aislado (`extensions/glibc-loader/`)

### 4.1 Arquitectura

```text
tinyalpine-glibc-2.36.sqfs (SquashFS zstd, solo lectura)
├── opt/glibc/lib/ld-linux-x86-64.so.2      215,000 B (glibc 2.36)
├── opt/glibc/lib/libc.so.6 libm libpthread libdl librt …
├── opt/glibc/lib/libnss_{compat,dns,files,hesiod}.so.2
├── opt/glibc/lib/libgcc_s.so.1 libstdc++.so.6
├── usr/bin/glibc-exec                      wrapper GPL-3.0-or-later
├── etc/tinyalpine/extensions/glibc-loader.{env,version.env}
└── usr/share/licenses/glibc/*.copyright
```

`glibc-exec` resuelve la raíz de la extensión desde su propia ruta y ejecuta:

```sh
/opt/glibc/lib/ld-linux-x86-64.so.2 --library-path /opt/glibc/lib PROGRAMA ...
```

Por eso la imagen funciona igual si se superpone en `/`, si se monta por
loopback en `/run/tinyalpine/lower/glibc`, o si se descomprime en un directorio
de test. No modifica `PATH`, `/etc/ld.so.*` ni el loader del sistema.

### 4.2 Modelo perezoso

- La imagen **no contiene ningún proceso ni servicio de arranque**: montarla
  solo lectura no ejecuta nada; el RSS en reposo es 0 B.
- Solo se paga page cache (reclamable) cuando se invoca un binario glibc.
- Activación bajo demanda: `desktop/ext-toggle.sh glibc on <imagen>` monta la
  imagen en `/run/tinyalpine/lower/glibc` sin extraer a tmpfs; alternativamente
  se lista en `tinyalpine.ext=` y el init la monta al arrancar.
- No se copia ningún `.so` de glibc al upper ni a `/`.

### 4.3 Build reproducible

`build-glibc-loader.sh` descarga tres `.deb` de Debian bookworm pinneados por
SHA-256:

| Paquete | Versión | SHA-256 (prefijo) |
|---|---|---|
| `libc6` | 2.36-9+deb12u14 | `ba4f88f7…4fbedf` |
| `libgcc-s1` | 12.2.0-14+deb12u1 | `3016e62c…8a88f7` |
| `libstdc++6` | 12.2.0-14+deb12u1 | `5cd31712…51a24d` |

Solo se extrae el miembro `data.tar.xz`; los scripts de mantenimiento nunca se
ejecutan. El build falla cerrado si falta el loader, `libc.so.6`, `libm.so.6`,
`libpthread.so.0` o `libdl.so.2`. Reutiliza `extensions/lib/common.sh`
(`ta_fetch`, `ta_guard_scratch`, `ta_mksquashfs`, `ta_enforce_budget`,
`ta_write_manifest`).

### 4.4 Tamaño real

| Métrica | Valor |
|---|---|
| Imagen | **2,592,768 B (2.5 MiB)** |
| SHA-256 | `222a9ecd96271dac897029e20e22b3263d18a6f1dc16c362935f33dba96d6b2f` |
| Loader | 215,000 B, ELF 64-bit LSB, stripped |
| Compresión | zstd nivel 19, bloque 128 KiB, epoch fijo |

---

## 5. Brave Origin recortado (`extensions/brave-origin/`)

### 5.1 Pin upstream

Brave Origin es un build oficial de Brave (<https://brave.com/origin/>). La
receta fija:

| Campo | Valor |
|---|---|
| Versión | 1.101.63 |
| Asset | `brave-origin-1.101.63-linux-amd64.zip` |
| Bytes | 201,009,852 |
| SHA-256 | `b7548bab2bc0d191f11d6e5d6623e2005d35d21db791c4c851ae00815331941e` |
| `.sha256` upstream | SHA-256 `edcb764f…292ba226`, se verifica y debe listar el digest anterior |

El archivo se descarga a scratch y **nunca se commitea**. El build comprueba
que el binario usa `ld-linux-x86-64.so.2` y escribe la lista `NEEDED` en
`/etc/tinyalpine/extensions/brave-origin.needed.txt`.

### 5.2 Recorte

- Locales: solo `en-US`, `en-GB`, `es`, `es-419` (`.pak`/`.info` y los
  directorios `_locales` de la extensión embebida), el resto se elimina.
- No hay autostart ni proceso en reposo; se lanza desde el launcher o a mano.
- El perfil y la caché viven fuera de la imagen SquashFS (upper persistente).

### 5.3 Caché y modos

| Modo | Perfil | Caché | Uso |
|---|---|---|---|
| `ondemand` (defecto) | `/var/lib/brave-origin` | `/var/cache/brave-origin` | Arranque bajo demanda. |
| `persistent` | igual | igual | Alias explícito. |
| `ephemeral` | `mktemp -d /run/...`, se borra al salir | disco | Sesiones cortas; libera RAM del perfil. |

`TINYALPINE_BRAVE_CACHE` permite apuntar a un disco/USB persistente. El wrapper
**rechaza** rutas bajo `/tmp`, `/run` y `/dev/shm` (exit 2). La caché HTTP se
limita a 256 MiB (`--disk-cache-size`). `TINYALPINE_BRAVE_NO_SANDBOX=1` añade
`--no-sandbox` solo de forma explícita.

### 5.4 Dependencia del loader y límites reales

El wrapper busca el loader en `$ROOT/../glibc/opt/glibc/lib`, `/opt/glibc/lib`
o `TINYALPINE_GLIBC_LIBDIR`. La extensión glibc cubre libc/libm/libpthread/
libdl/librt, NSS y libstdc++/libgcc_s. Brave puede pedir además librerías de
Chromium (`libnss3`, `libcups`, `libatk`, `libgbm`, …); la lista exacta queda en
`needed.txt` y **no se empaqueta todavía**. Por eso la receta valida el ELF y el
empaquetado, pero no afirma que el navegador arranque en una base mínima sin
esas dependencias adicionales (ver §8).

### 5.5 Licencias

- Scripts, wrapper, `.desktop` y metadata: GPL-3.0-or-later.
- Brave Origin: componente separado, sin relicenciar. MPL-2.0 para el código
  abierto de Chromium/Brave y partes propietarias de Brave. Los `LICENSE*`,
  `NOTICE*` y `COPYING*` del archivo oficial se copian a
  `/usr/share/licenses/brave-origin/`; un README propio explica la agregación.

### 5.6 Tamaño real

| Métrica | Valor |
|---|---|
| Imagen | **167,346,176 B (159.6 MiB)** |
| SHA-256 | `74398f67685836da046b701b81766575eea6d6d987746a7220c53f87e0d16f85` |
| Binario upstream | 321,711,424 B, ELF 64-bit PIE, intérprete `/lib64/ld-linux-x86-64.so.2` |
| Locales conservados | 4 (`en-US`, `en-GB`, `es`, `es-419`) |
| Licencias upstream | 1 `LICENSE` (MPL-2.0) + README de agregación |

---

## 6. Tests y validación real

### 6.1 Rust (`desktop/`)

```sh
cd desktop
PATH=/home/usb/.cache/tinyalpine-rust/prefix-gnu/bin:$PATH \
  CARGO_BUILD_JOBS=1 cargo test --locked
PATH=/home/usb/.cache/tinyalpine-rust/prefix-gnu/bin:$PATH \
  CARGO_BUILD_JOBS=1 cargo build --release --locked \
  --target x86_64-unknown-linux-musl
```

| Elemento | Resultado |
|---|---|
| `cargo test` | **15 passed, 0 failed** |
| `tiny-launcher` release | 764,112 B, `static-pie linked`, `stripped` |
| `tiny-panel` release | 706,768 B, `static-pie linked`, `stripped` |
| `readelf -d` `NEEDED` | **0** en ambos |
| `readelf -l` interpreter | **0** en ambos |
| `file` | `ELF 64-bit LSB pie executable … static-pie linked` |

### 6.2 Scripts

- `bash -n` sobre los 6 scripts nuevos/modificados: **OK**.
- `extensions/tests/negative-guards.sh`: **14 passed, 0 failed**, incluyendo
  rechazo de `--scratch /` y `--scratch /etc` en las recetas nuevas.
- `shellcheck` **no está instalado en el host**; no se pudo ejecutar
  `shellcheck -S warning`. Queda pendiente en un entorno con shellcheck.

### 6.3 Glibc dentro de musl (Docker real)

```sh
extensions/tests/glibc-loader-smoke.sh \
  /tmp/opencode/sprint3-extensions-out/tinyalpine-glibc-2.36.sqfs
```

El script compila un probe glibc dinámico en el host, lo copia junto con la
imagen a `alpine:3.22`, descomprime la imagen con `unsquashfs` y ejecuta:

```sh
/ext/opt/glibc/lib/ld-linux-x86-64.so.2 \
  --library-path /ext/opt/glibc/lib /probe
```

Salida real: `GLIBC-IN-MUSL-OK`. El userland del contenedor sigue siendo musl;
solo el proceso hijo usa glibc. No se modificó la base.

### 6.4 Build de Brave Origin

```sh
docker run --rm -v "$PWD:/src:ro" -w /src \
  -v /home/usb/tmp/sprint3-brave-scratch:/tmp/scratch \
  -v /home/usb/tmp/sprint3-out:/out alpine:3.22 sh -c '
    apk add --no-cache bash curl unzip squashfs-tools binutils tar xz file coreutils &&
    TINYALPINE_EXT_OUT=/out TINYALPINE_EXT_SCRATCH=/tmp/scratch \
      extensions/brave-origin/build-brave-origin.sh'
```

Resultado real:

| Elemento | Resultado |
|---|---|
| Descarga | 201,009,852 B, SHA-256 `b7548bab…31941e` verificado |
| `.sha256` upstream | SHA-256 `edcb764f…292ba226` verificado y cruzado |
| Intérprete del binario | `/lib64/ld-linux-x86-64.so.2` (glibc) |
| Locales | 4 conservados de ~50 (`en-GB en-US es-419 es`) |
| Licencias | 1 `LICENSE` upstream (MPL-2.0) copiado |
| Imagen | **167,346,176 B (159.6 MiB)**, SHA-256 `74398f67685836da046b701b81766575eea6d6d987746a7220c53f87e0d16f85` |
| Entradas `NEEDED` | 32; el loader cubre `libc/libm/libpthread/libdl/librt/libgcc_s`, el resto son dependencias de Chromium que aún no se empaquetan |

La lista completa queda en `etc/tinyalpine/extensions/brave-origin.needed.txt`
dentro de la imagen. La imagen no se commitea (regla >1 MB).

---

## 7. Corrección documental (REPORT-007)

`docs/reports/REPORT-007-wayland-desktop.md:224` citaba una directiva
`layer_rule` que MangoWC no tiene. Se sustituyó por lo que realmente configura
`desktop/mangowc/config.conf`: `layer_animations=0`, `layer_shadows=0` y
`blur_layer=0` para `tiny-panel` y `tiny-launcher`. No se tocó ningún otro
contenido de REPORT-007.

---

## 8. Limitaciones honestas

1. **Cierre de librerías de Brave incompleto.** El paquete incluye el binario y
   el loader glibc, pero no todas las dependencias de Chromium. El navegador
   puede fallar al arrancar en una base mínima hasta añadir esos componentes.
   `needed.txt` documenta la lista exacta del build pinneado.
2. **Rutas de caché.** El wrapper rechaza `/tmp`, `/run` y `/dev/shm`, pero no
   puede saber si `/var/cache` está sobre el upper en RAM; para garantizar
   persistencia hay que exportar `TINYALPINE_BRAVE_CACHE` a un disco/USB.
3. **Sandbox.** En kernels sin user namespaces no privilegiados hace falta
   `--no-sandbox`; es opt-in porque reduce el aislamiento.
4. **glibc 2.36 fijo.** Programas que exijan símbolos más nuevos que bookworm
   no cargarán; habría que subir el pin de Debian.
5. **Solo x86_64.**
6. **Carga inicial.** El primer arranque de Brave tras el montaje lee cientos de
   MB desde SquashFS/USB; el page cache lo amortiza en aperturas posteriores.
7. **`shellcheck` pendiente** (§6.2).

---

## 9. Archivos entregados

```text
desktop/
├── applications/tiny-{apk,persist,net,sys}.desktop
├── packaging/install-applications.sh
├── tiny-ui/src/keymap.rs                 # fix Lock + tests
├── tiny-launcher/src/desktop.rs          # parse_desktop + test de entradas
└── README.md

extensions/
├── glibc-loader/{manifest.env,packages.txt,build-glibc-loader.sh,README.md}
├── glibc-loader/rootfs/usr/bin/glibc-exec
├── glibc-loader/rootfs/etc/tinyalpine/extensions/glibc-loader.env
├── brave-origin/{manifest.env,build-brave-origin.sh,README.md}
├── brave-origin/rootfs/usr/bin/brave-origin
├── brave-origin/rootfs/etc/tinyalpine/{applications,extensions}/*
├── brave-origin/rootfs/usr/share/licenses/brave-origin/README
├── tests/glibc-loader-smoke.sh
├── tests/negative-guards.sh               # +2 casos de scratch
└── README.md

docs/reports/REPORT-007-wayland-desktop.md  # corrección puntual de layer_rule
docs/reports/REPORT-011-tui-desktop-and-brave.md
```
