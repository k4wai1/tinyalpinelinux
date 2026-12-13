<!-- SPDX-License-Identifier: GPL-3.0-or-later -->
# REPORT-007 — Escritorio Wayland mínimo (MangoWC + launcher + panel)

- **Rama:** `feat/desktop-mangowc`
- **Dominio:** C (`desktop/`)
- **Rol:** builder (`Agent-Role: builder`, `Agent-Model: deepseek`)
- **Fecha:** 2026-12-13
- **Base:** `main` @ `f0c42a4` (Sprint 1 mergeado)
- **Ámbito tocado:** `desktop/**` y este informe. No se modificó `assets/`,
  `core-rs/`, `kernel/`, `extensions/`, `iso-builder/` ni `README.md`.
- **Estado de compilación:** ver §10.

---

## 1. Objetivo y decisiones de diseño

El Sprint 2 pide una pila de escritorio para 2 GB de RAM, sin systemd, sin
toolkit y con protocolos Wayland puros. Se tomaron estas decisiones:

1. **MangoWC como compositor** (requisito del Sprint) con una configuración
   mínima: sin Xwayland, sin blur, sin sombras, sin animaciones y sin
   wallpapers animados.
2. **Launcher y panel propios en Rust**, hablando `wl_shm` + `wl_seat` +
   `zwlr_layer_shell_v1` directamente. No se usa `smithay-client-toolkit`,
   GTK, Qt, Electron ni xdg-shell.
3. **Renderizado por software** en un canvas propio sobre `wl_shm` ARGB8888.
   Texto con la fuente bitmap `font8x8` (MIT, 8×8) embebida en el binario.
4. **Icono sin asset derivado**: el launcher dibuja una réplica procedural de
   `assets/icon.svg`; el SVG canónico se instala tal cual con un script de
   empaquetado. `assets/` no se edita.
5. **Core-rs desacoplado**: el panel invoca `tiny-persist`, `tiny-apk` y el
   hook de extensiones por rutas absolutas configurables. No enlaza ni asume
   el árbol de compilación de `core-rs/`.
6. **Launcher bajo demanda**: se lanza con `SUPER+d` y sale al abrir una
   aplicación o con `Esc`. Así no ocupa RAM en reposo. `session.sh` permite
   precargarlo con `TINYALPINE_PRELOAD_LAUNCHER=1`.

---

## 2. Arquitectura

```text
                    ┌──────────────────────────────┐
                    │  init (core-rs, PID 1)        │
                    │  ext.list -> SquashFS/overlay │
                    └──────────────┬───────────────┘
                                   │ exec /sbin/init -> login -> session
                                   ▼
                    ┌──────────────────────────────┐
                    │ desktop/session.sh           │
                    │  env Wayland + socket wait   │
                    └───────┬───────────────┬──────┘
                            │               │
                  exec mango -c ...         │ spawn panel (WAYLAND_DISPLAY)
                            │               │
             ┌──────────────▼──────┐   ┌────▼─────────────────────────┐
             │ MangoWC             │   │ tiny-panel (layer top)       │
             │ wlroots + scenefx   │   │  chips ext / [Persist]       │
             │ tags, tiles, binds  │   │  [Apps]                      │
             └──────┬──────────────┘   └────┬─────────────────────────┘
                    │ SUPER+d               │ spawn (rutas de config)
                    ▼                       ├─ tiny-persist backup DEV
             ┌──────────────────────┐       ├─ tiny-apk add/del PKG
             │ tiny-launcher        │       └─ ext-toggle.sh ID on|off IMG
             │ layer overlay        │
             │ .desktop + fuzzy     │
             └──────┬───────────────┘
                    │ spawn (fork/exec, sin shell)
                    ▼
             aplicaciones Wayland (foot, etc.)
```

Todos los procesos de UI son clientes Wayland normales. No hay bus de sistema
ni D-Bus obligatorio: el panel escribe `extensions.conf` de forma atómica
(tmp + rename) y lanza helpers efímeros.

### 2.1 `tiny-ui` (biblioteca compartida)

| Módulo | Responsabilidad |
|---|---|
| `canvas.rs` | Relleno, rectángulos, línea, polígono even-odd, círculo, texto recortado. Escribe `u32` `0xAARRGGBB` como bytes LE (ARGB8888). |
| `font.rs` | Acceso a `font8x8::BASIC_FONTS`; fallback `?` para no-ASCII. |
| `keymap.rs` | Traducción de keycodes evdev a un subconjunto US: letras, dígitos, puntuación, navegación, Enter/Esc/Tab/Backspace/Delete, Shift/Ctrl/Alt/CapsLock. |
| `shm.rs` | `memfd_create(2)` + `mmap` + `wl_shm.create_pool` + `create_buffer`; libera el buffer en `Drop`. Fallback a fichero temporal no enlazado si `memfd_create` falla. |
| `logo.rs` | Réplica procedural del isotipo (hexágono `#0D597F`, “A” blanca, pierna `#7DD3FC`, círculo blanco) escalada desde el viewBox 128×128 de `assets/icon.svg`. |

---

## 3. Protocolos Wayland utilizados

| Interfaz | Uso | Versión bindeada |
|---|---|---|
| `wl_display` / `wl_registry` | Conexión y descubrimiento de globals. | core |
| `wl_compositor` / `wl_surface` | Superficie de la capa. | 4 |
| `wl_shm` / `wl_shm_pool` / `wl_buffer` | Píxeles ARGB8888 y liberación (`wl_buffer.release`). | 1 |
| `wl_seat` | Capacidades de teclado/ratón. | 4..=7 |
| `wl_keyboard` | Keymap (se cierra el fd), `key`, `modifiers`. | — |
| `wl_pointer` | `enter`, `motion`, `button` para chips/botones. | — |
| `zwlr_layer_shell_v1` | Rol de capa. | 1..=4 |
| `zwlr_layer_surface_v1` | `set_anchor`, `set_size`, `set_exclusive_zone`, `set_keyboard_interactivity`, `configure`, `closed`. | — |

No se usa `xdg-shell`: una capa `overlay`/`top` es exactamente el rol que
necesitan un launcher y una barra. El launcher pide
`KeyboardInteractivity::Exclusive`; el panel `None` y `exclusive_zone = 32`.

### 3.1 Ciclo de un frame

1. El compositor envía `configure` con ancho/alto.
2. Se hace `ack_configure(serial)`.
3. Se crea un `wl_buffer` nuevo en `memfd`, se pinta el canvas y se hace
   `attach` + `damage_buffer` + `commit`.
4. El buffer queda en `Vec<ShmBuffer>` hasta `wl_buffer.release`; entonces se
   elimina y se desmapea. Esto evita reescribir un buffer todavía en uso.

---

## 4. `tiny-launcher`

### 4.1 Descubrimiento y parseo `.desktop`

Orden de directorios (el primero gana en duplicados por *stem*):

1. `applications_dirs` de `launcher.conf` (por defecto
   `/etc/tinyalpine/applications`).
2. `$XDG_DATA_HOME/applications` o `~/.local/share/applications`.
3. `/etc/tinyalpine/applications`.
4. `$XDG_DATA_DIRS/applications` (por defecto `/usr/local/share:/usr/share`).

Se recorren hasta 2 niveles de subdirectorio, sin seguir symlinks. Se acepta
solo el grupo `[Desktop Entry]` y `Type=Application`. Se respetan
`Hidden=true`, `NoDisplay=true` y `TryExec` (comprobado en `PATH`). Se ignoran
claves localizadas, `Actions`, `DBusActivatable` y `OnlyShowIn`/`NotShowIn`.

`Exec=` se tokeniza con comillas simples/dobles y escapes; se eliminan los
códigos de campo `%f %F %u %U %d %D %n %N %i %c %k %v %m` y `%%` se convierte
en `%`. No se invoca un shell: `Command::new(argv[0]).args(argv[1..])`, con
`stdin/stdout/stderr` en `/dev/null`. Si `Terminal=true`, se antepone el
comando configurado (`terminal=foot -e` por defecto).

### 4.2 Filtro/fuzzy

Sin dependencias. La consulta debe ser una subsecuencia del nombre o del texto
de búsqueda (`nombre + generic + keywords + id`). Puntuación:

- +10 por carácter; +25 si cae en inicio o frontera (`espacio - _ . / : ( [`);
- +15 si es consecutivo al anterior; −1 por carácter saltado (máx. 10);
- +40 si el nombre empieza por la consulta; −longitud/8.

Se ordena por puntuación y luego por nombre. Con consulta vacía se listan todas
las entradas en orden alfabético.

### 4.3 UI

- Cabecera de 64 px: isotipo procedural 36×36, campo de búsqueda con cursor,
  contador de aplicaciones.
- Lista de filas de 36 px: chip de color determinista por `id`, nombre
  recortado con `..`, etiqueta `term` para `Terminal=true`.
- Barra de desplazamiento proporcional si hay más resultados que filas.
- Pie de 28 px: ayuda o error de lanzamiento.
- Teclado: `Enter`, `Esc`, `↑/↓`, `Tab`, `PgUp/PgDn`, `Home/End`, `Backspace`,
  `Ctrl+U` (limpiar), `Ctrl+W` (borrar palabra), `Ctrl+N/P`.
- Ratón: hover selecciona, clic izquierdo lanza.

### 4.4 Icono

`assets/icon.svg` sigue siendo la fuente canónica y no se modifica.
`desktop/packaging/install-icon.sh` lo copia a
`/usr/share/icons/hicolor/scalable/apps/tinyalpine.svg`, instala
`tinyalpine-launcher.desktop` y, si existe `rsvg-convert`, genera un PNG
128×128. El launcher no rasteriza SVG: `tiny-ui/src/logo.rs` reproduce la
geometría del isotipo para mantener el binario pequeño y sin dependencias.

---

## 5. `tiny-panel`

Configuración (`/etc/tinyalpine/desktop.conf`):

| Clave | Significado |
|---|---|
| `tiny_persist` | Ruta absoluta a `tiny-persist` (core-rs). |
| `tiny_apk` | Ruta absoluta a `tiny-apk` (core-rs), opcional. |
| `backup_target` | Destino pasado a `tiny-persist backup`. |
| `extensions_conf` | Fichero `nombre|imagen|activa`. |
| `extension_mode` | `list` (hook) o `apk` (`tiny-apk add/del`). |
| `ext_toggle_hook` | Hook por defecto `ext-toggle.sh`. |
| `launcher` | Ruta a `tiny-launcher` para el botón **Apps**. |
| `log_file` | Log de los procesos lanzados. |
| `height` | Altura de la barra (24–64 px). |

Al pulsar un chip:

1. Invierte `enabled` y reescribe `extensions.conf` de forma atómica.
2. En modo `list`, ejecuta `hook <id> <on|off> <imagen>`.
3. En modo `apk`, ejecuta `tiny-apk add <id> --image <imagen>` o
   `tiny-apk del <id>`.

El hook incluido `ext-toggle.sh` monta la imagen SquashFS en
`/run/tinyalpine/lower/<id>` con loopback de solo lectura. **No puede cambiar
un `lowerdir` de overlay ya montado**; la selección se aplica completa en el
siguiente arranque. El panel no eleva privilegios: si `tiny-persist` necesita
root y el panel no lo es, muestra `persist: requiere root` y no continúa.

Los procesos se lanzan con `stdin=/dev/null` y `stdout/stderr` al log
configurado; el panel no espera a que terminen (un backup largo no congela la
UI). Un botón **Apps** abre el launcher.

---

## 6. MangoWC

`desktop/mangowc/config.conf` es el equivalente moderno de `config.def.h`
(MangoWC actual lee `config.conf`/`config.toml`, no un header C). Incluye:

- Efectos a cero (`animations`, `blur`, `shadows`, `border_radius`).
- 9 tags, layout `tile`, gaps pequeños, borde de 2 px.
- Atajos de terminal: `SUPER+Return` (`foot`), `SUPER+Shift+Return`
  (`tmux new -As main`), `SUPER+d` (launcher).
- Atajos de gestión: foco `ALT+flechas`, mover `SUPER+Shift+flechas`,
  tags `Ctrl+1..9` / `Alt+1..9`, fullscreen `ALT+f`, flotante `ALT+\\`,
  scratchpad `ALT+z`, overview `SUPER+Tab`, salir `SUPER+Shift+q`.
- Variables de entorno Wayland para clientes (`MOZ_ENABLE_WAYLAND`,
  `QT_QPA_PLATFORM=wayland`, etc.).
- `layer_animations=0` y `layer_shadows=0` (además de `blur_layer=0`) para
  `tiny-panel` y `tiny-launcher`; MangoWC no usa una directiva `layer_rule`.

Build recomendado (detalle en `desktop/mangowc/README.md`):

```sh
meson setup build --buildtype=release -Db_lto=true -Dstrip=true -Dxwayland=disabled
ninja -C build
install -Dm755 build/mango /usr/bin/mango
mango -c /etc/tinyalpine/mango/config.conf -p   # validación
```

`-Dxwayland=disabled` elimina Xwayland y las dependencias `xcb*`, ahorrando
RSS y tiempo de arranque. Sin blur/sombras/animaciones se evita trabajo GPU y
buffers extra.

---

## 7. Arranque sin systemd

`desktop/session.sh` (POSIX `sh`, SPDX) hace:

1. Ajusta `PATH`, `umask 077` y crea `XDG_RUNTIME_DIR` si no existe.
2. Exporta `XDG_SESSION_TYPE=wayland`, `XDG_CURRENT_DESKTOP=MangoWC`,
   `WAYLAND_DISPLAY` se descubre tras arrancar el compositor.
3. Localiza `config.conf`, `desktop.conf` y `launcher.conf` (rutas de
   instalación o del repo).
4. Arranca `mango -c <config>` en segundo plano.
5. Espera un socket `wayland-*` nuevo en `XDG_RUNTIME_DIR` (hasta 10 s;
   fallback `wayland-0`).
6. Arranca `tiny-panel --config <desktop.conf>`.
7. Opcionalmente precarga el launcher.
8. `trap` limpia panel/launcher al salir; espera al compositor y propaga su
   código de salida.

No usa `systemctl`, `logind`, `dbus-daemon`, `elogind` ni un display manager.
El log va a `/var/log/tinyalpine/session.log` o, si no es escribible, a
`$XDG_RUNTIME_DIR/tinyalpine/session.log`.

---

## 8. Presupuesto de RAM

### 8.1 Buffers `wl_shm`

| UI | Tamaño | Bytes por buffer |
|---|---|---|
| Launcher por defecto | 760×440 | 760·440·4 = **1.34 MB** |
| Panel por defecto | ancho de salida × 32 | p. ej. 1024·32·4 = **128 KB** |

Solo hay 1–2 buffers vivos por UI (se liberan con `wl_buffer.release`). No se
reserva memoria para fuentes ni para un toolkit.

### 8.2 RSS estimado en reposo

| Componente | RSS | Comentario |
|---|---|---|
| MangoWC (sin Xwayland, efectos off) | 20–32 MB | wlroots + scenefx + driver GPU; varía por hardware |
| `tiny-panel` | 2–4 MB | binario musl estático + 1 buffer de 128 KB |
| `tiny-launcher` | 3–6 MB **solo abierto** | ~1.34 MB de buffer + heap de entradas |
| `session.sh` | <1 MB | shell mínimo |
| **Total sin launcher** | **22–36 MB** | objetivo ≤ 45 MB |
| Terminal `foot` (referencia) | 8–15 MB | cliente de usuario, fuera del presupuesto del escritorio |

Metodología: leer `VmRSS` de `/proc/<pid>/status` o `smem -tk` con el
compositor, panel y terminal abiertos; repetir sin Xwayland y con efectos
desactivados. Las cifras son estimaciones de ingeniería hasta medir en QEMU o
hardware real (§12, riesgo R2).

### 8.3 Tamaños esperados de artefactos

| Artefacto | Tamaño estimado (stripped, musl) |
|---|---|
| `tiny-launcher` | 350–600 KB |
| `tiny-panel` | 350–600 KB |
| `mango` | 1.5–3 MB (depende de LTO/strip y scenefx) |
| Fuente bitmap embebida | ~4 KB |
| Configs + scripts | <40 KB |

No se commitean binarios ni `target/`; `.gitignore` excluye `target/`.

---

## 9. Dependencias y licencias

| Crate | Licencia | Justificación |
|---|---|---|
| `wayland-client` 0.31 | MIT | Cliente Wayland; backend Rust puro por defecto, sin `libwayland-client.so`. |
| `wayland-protocols-wlr` 0.3 | MIT | XML y bindings de `wlr-layer-shell-unstable-v1`. |
| `memmap2` 0.9 | MIT OR Apache-2.0 | `mmap` de buffers `wl_shm`. |
| `libc` 0.2 | MIT OR Apache-2.0 | `memfd_create`, `geteuid`; no enlaza glibc. |
| `font8x8` 0.3 | MIT | Fuente bitmap, sin FreeType/Pango/Cairo. |

Transitivas: `wayland-backend`, `wayland-scanner`, `rustix`, `bitflags`,
`downcast-rs`, `smallvec`, `memoffset` (MIT/Apache-2.0). Versiones exactas
fijadas en `desktop/Cargo.lock` (por ejemplo `wayland-protocols` 0.32.12, que
mantiene el MSRV en 1.71; la 0.32.13 exige rustc 1.86). Ninguna GPLv3.
MangoWC upstream es GPL-3.0-or-later, compatible con la licencia del proyecto (GPL-3.0-or-later).

---

## 10. Build y validación

### 10.1 Toolchain

El host de trabajo **no tiene** `cargo`, `rustc` ni `rustup`. La validación se
hizo con la distribución oficial de Rust **1.85.0** para host glibc
(`x86_64-unknown-linux-gnu`) y el componente
`rust-std-x86_64-unknown-linux-musl`, instalados en un prefijo local sin root.
El backend de `wayland-client` es el Rust puro y el enlazado es musl
`self-contained`; no se instaló nada en el host ni se enlazó `libwayland`.

### 10.2 Comandos

```sh
cd desktop
cargo test
cargo build --release --target x86_64-unknown-linux-musl
```

`.cargo/config.toml` fija el target y aplica:

```text
-C target-feature=+crt-static -C opt-level=z -C strip=symbols
```

`lto = true`, `codegen-units = 1` y `panic = "abort"` viven en
`[profile.release]`. LTO no se pone en `RUSTFLAGS` global porque entra en
conflicto con `-C embed-bitcode=no` que Cargo usa al compilar tests y
dependencias.

### 10.3 Resultado

- Parseo TOML de los cinco `Cargo.toml`/`.cargo/config.toml`: **OK**
  (`python3 -m tomllib`).
- Sintaxis POSIX de `session.sh`, `ext-toggle.sh`, `install-icon.sh`: **OK**
  (`sh -n`).
- Cabeceras SPDX en todos los archivos nuevos: **OK**.
- `cargo test` (target musl): **OK**, 12/12 pruebas pasan (5 launcher,
  5 `tiny-ui`, 2 panel).
- `cargo build --release --target x86_64-unknown-linux-musl`: **OK**.
  `tiny-launcher` = 764.112 B y `tiny-panel` = 706.768 B; `file(1)` los
  reporta como `static-pie linked`, `stripped`, y `readelf -d` no muestra
  ninguna entrada `NEEDED` (sin `libwayland-client.so`, `libc.so` ni
  `libxkbcommon.so`). Ambos binarios responden a `--help`.
- Correcciones aplicadas durante la compilación: features `unicode` de
  `font8x8` y `client` de `wayland-protocols-wlr`, un movimiento de `Vec`
  corregido en `fuzzy::score`, LTO movido a `[profile.release]` y avisos de
  imports/campos no usados silenciados.
- `Cargo.lock` fija `wayland-protocols` 0.32.12: la 0.32.13 exige rustc 1.86
  y el resto del árbol admite 1.71. Se commitea el lock para reproducibilidad.

### 10.4 Pruebas unitarias incluidas

| Archivo | Tests |
|---|---|
| `tiny-ui/src/canvas.rs` | recorte sin pánico; orden de bytes ARGB. |
| `tiny-ui/src/keymap.rs` | Shift/CapsLock; dígitos/puntuación; navegación. |
| `tiny-launcher/src/desktop.rs` | códigos de campo `%`; comillas; Exec vacío. |
| `tiny-launcher/src/fuzzy.rs` | subsecuencia; prefijo mejor que disperso. |
| `tiny-panel/src/config.rs` | round-trip de `extensions.conf`; parseo de config. |

No requieren compositor: solo los `main` se conectan a Wayland.

---

## 11. Riesgos y limitaciones

| ID | Riesgo | Impacto | Mitigación |
|---|---|---|---|
| R1 | ~~MangoWC upstream GPL-3.0 vs repo GPLv2~~ **Resuelto**. | — | El proyecto migró a `GPL-3.0-or-later`; MangoWC (GPL-3.0-or-later) es compatible y queda como compositor oficial. |
| R2 | MangoWC moderno exige wlroots 0.20 + scenefx + Pango/Cairo; el RSS real puede superar 45 MB en GPUs sin aceleración. | Presupuesto de RAM. | `-Dxwayland=disabled`, efectos off, medir RSS; evaluar un compositor alternativo si el presupuesto no se cumple. |
| R3 | Sin `libxkbcommon`: mapa US fijo, sin IME ni repetición de teclas de cliente. | Usuarios con otra distribución de teclado. | Documentado; se puede añadir `xkbcommon` (MIT) en una fase futura, aceptando la dependencia C. |
| R4 | `wlr-layer-shell` no es protocolo estándar de `wayland-protocols`. | Solo funciona en compositores que lo implementen. | MangoWC lo implementa; se detecta al bindear y se sale con mensaje claro. |
| R5 | Toggle de extensión no cambia el overlay ya montado. | “Activar” no surte efecto hasta reiniciar. | `ext-toggle.sh` monta la imagen para inspección; `init` aplica la lista al arrancar. Documentado en la UI/log. |
| R6 | `tiny-persist` requiere root; el panel no escala privilegios. | Botón Persist falla como usuario normal. | Se comprueba `geteuid()` y se muestra el error; el operador puede lanzar el panel con un wrapper privilegiado. |
| R7 | Compilación validada en host glibc con std musl, pero **sin** compositor Wayland real. | Deriva de API detectada; falta prueba de humo en pantalla. | `cargo test` (12/12) y binarios `static-pie` sin `NEEDED` (§10.3); ejecutar la prueba de humo con MangoWC antes del merge. |
| R8 | Fuente 8×8 solo Latin básico; nombres no ASCII muestran `?`. | Cosmético. | Fallback explícito; se puede ampliar a `font8x8::LATIN_FONTS` o embeber otra fuente. |
| R9 | Descubrimiento del socket en `session.sh` por diferencia de ficheros. | Carrera si otro compositor crea un socket a la vez. | Espera acotada a 10 s y fallback `wayland-0`; ejecutar una sesión por usuario. |
| R10 | Un buffer nuevo por frame puede generar churn si el compositor no libera. | Picos breves de memoria. | Se conservan hasta `release` y se descartan; el launcher/panel son de baja frecuencia. |
| R11 | `create_temp_file` fallback usa `/tmp` si no hay `memfd_create`. | Nombres predecibles. | `O_CREAT|O_EXCL`, modo 0600, unlink inmediato; solo en kernels antiguos. |
| R12 | No hay cursor propio, notificaciones, clipboard ni portal XDG. | Funcionalidad mínima. | Fuera de alcance del Sprint 2; el cursor lo pinta el compositor. |
| R13 | `wayland-protocols` 0.32.13+ exige rustc 1.86; el resto del árbol admite 1.71. | Un `cargo update` sin lock rompería builds con Rust < 1.86. | `desktop/Cargo.lock` fija 0.32.12; compilar con `--locked` o usar Rust ≥ 1.86 si se actualiza. |

---

## 12. Próximos pasos

1. Prueba de humo en MangoWC real (panel, `SUPER+d`, toggle de extensión) con
   `WAYLAND_DISPLAY`; la compilación y los tests ya están verificados (§10.3).
2. Medir RSS real en QEMU con `-m 2048` y GPU virtual/llvmpipe; registrar
   `VmRSS` de `mango`, `tiny-panel` y `tiny-launcher`.
3. Validar `config.conf` contra la versión exacta de MangoWC empaquetada
   (`mango -c ... -p`).
4. Decidir la licencia del compositor (R1) antes de construir la ISO.
5. Evaluar `xkbcommon` opcional para layouts no-US e IME (R3).
6. Añadir un wrapper privilegiado mínimo para `tiny-persist` si el panel debe
   funcionar como usuario no-root (R6).
7. Integrar el icono en la extensión/ISO mediante `packaging/install-icon.sh`.

---

## 13. Archivos entregados

```text
desktop/.cargo/config.toml
desktop/.gitignore
desktop/Cargo.toml
desktop/Cargo.lock
desktop/README.md
desktop/mangowc/config.conf
desktop/mangowc/README.md
desktop/tiny-ui/Cargo.toml
desktop/tiny-ui/src/{lib,canvas,font,keymap,logo,shm}.rs
desktop/tiny-launcher/Cargo.toml
desktop/tiny-launcher/src/{main,desktop,fuzzy}.rs
desktop/tiny-panel/Cargo.toml
desktop/tiny-panel/src/{main,config}.rs
desktop/session.sh
desktop/ext-toggle.sh
desktop/tinyalpine-desktop.conf
desktop/tinyalpine-launcher.conf
desktop/extensions.conf
desktop/packaging/install-icon.sh
desktop/packaging/tinyalpine-launcher.desktop
docs/reports/REPORT-007-wayland-desktop.md
```

No se modificaron `assets/`, `core-rs/`, `kernel/`, `extensions/`,
`iso-builder/`, `README.md` ni `AGENTS.md`.
