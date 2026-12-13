<!-- SPDX-License-Identifier: GPL-3.0-or-later -->
# TinyAlpine — Dominio C: escritorio Wayland

Este directorio contiene la pila de escritorio mínima del Sprint 2. Todo el
código nuevo es `GPL-3.0-or-later`, se compila para `x86_64-unknown-linux-musl` y
no enlaza GTK, Qt, Electron, glibc ni systemd.

## Contenido

```text
desktop/
├── Cargo.toml                     # workspace: tiny-ui, tiny-launcher, tiny-panel
├── Cargo.lock                     # versiones fijadas (MSRV y build reproducible)
├── .cargo/config.toml             # target musl + crt-static/opt-level/strip
├── mangowc/config.conf            # configuración mínima (equivalente a config.def.h)
├── mangowc/README.md              # build de MangoWC, flags y presupuesto
├── tiny-ui/                       # canvas software, fuente 8x8, wl_shm, keymap, logo
├── tiny-launcher/                 # lanzador layer-shell (wl_shm + wlr-layer-shell)
├── tiny-panel/                    # barra layer-shell de extensiones/persistencia
├── applications/                  # entradas .desktop de las TUI (se abren en foot)
├── session.sh                     # arranque sin systemd
├── ext-toggle.sh                  # hook por defecto del panel (SquashFS)
├── tinyalpine-desktop.conf        # ejemplo /etc/tinyalpine/desktop.conf
├── tinyalpine-launcher.conf       # ejemplo /etc/tinyalpine/launcher.conf
├── extensions.conf                # ejemplo /etc/tinyalpine/extensions.conf
└── packaging/                     # .desktop, icono e instalación de entradas
```

## Compilación

Requisitos: Rust ≥ 1.71 (probado con 1.85.0) con el target musl y `cargo`.
No se necesita `libwayland` en tiempo de compilación: `wayland-client` 0.31
usa el backend Rust puro por defecto. La fuente bitmap va compilada en el
binario. El `Cargo.lock` incluido fija las versiones (p. ej.
`wayland-protocols` 0.32.12, porque la 0.32.13 exige rustc 1.86).

```sh
rustup target add x86_64-unknown-linux-musl
cd desktop
cargo test
cargo build --release --locked --target x86_64-unknown-linux-musl
```

Los binarios quedan en `desktop/target/x86_64-unknown-linux-musl/release/`.
`desktop/.cargo/config.toml` fija el target y `crt-static`, `opt-level=z` y
`strip`; `[profile.release]` añade `lto`, `codegen-units=1` y `panic=abort`.
El resultado es un ejecutable musl estático (`static-pie`, 0 entradas
`NEEDED`), sin dependencias de `libwayland-client.so`, `libxkbcommon.so` ni
fuentes externas.

## Dependencias y licencias (todas compatibles GPL-3.0-or-later)

| Crate | Versión | Licencia | Por qué |
|---|---|---|---|
| `wayland-client` | 0.31 | MIT | Cliente de protocolos; el backend por defecto es Rust puro. |
| `wayland-protocols-wlr` | 0.3 | MIT | XML y bindings de `zwlr_layer_shell_v1`. |
| `memmap2` | 0.9 | MIT OR Apache-2.0 | Mapear los buffers `wl_shm` en memoria. |
| `libc` | 0.2 | MIT OR Apache-2.0 | `memfd_create(2)` y `geteuid(2)`; no enlaza glibc. |
| `font8x8` | 0.3 | MIT | Fuente bitmap 8x8 para dibujar texto sin FreeType/Pango. |

Dependencias transitivas: `wayland-backend`, `wayland-scanner`, `rustix`,
`bitflags`, `downcast-rs`, `smallvec`, `memoffset` (MIT/Apache-2.0). No hay
ningún crate GPLv3 ni biblioteca de toolkit gráfico.

## Uso

```sh
# como root, instalar binarios y configuración
install -Dm755 target/x86_64-unknown-linux-musl/release/tiny-launcher /usr/bin/tiny-launcher
install -Dm755 target/x86_64-unknown-linux-musl/release/tiny-panel    /usr/bin/tiny-panel
install -Dm755 desktop/session.sh    /usr/bin/tinyalpine-session
install -Dm755 desktop/ext-toggle.sh /usr/lib/tinyalpine/ext-toggle
install -d /etc/tinyalpine/mango
install -m644 desktop/mangowc/config.conf        /etc/tinyalpine/mango/config.conf
install -m644 desktop/tinyalpine-desktop.conf    /etc/tinyalpine/desktop.conf
install -m644 desktop/tinyalpine-launcher.conf   /etc/tinyalpine/launcher.conf
install -m644 desktop/extensions.conf            /etc/tinyalpine/extensions.conf
# entradas de las TUI del sistema (tiny-apk, tiny-persist, tiny-net, tiny-sys)
desktop/packaging/install-applications.sh
# icono: assets/icon.svg es la fuente canónica, no se modifica
desktop/packaging/install-icon.sh assets/icon.svg
```

Las cuatro entradas `desktop/applications/*.desktop` se instalan en
`/etc/tinyalpine/applications` (el primer directorio que escanea el launcher).
Todas usan `Exec=foot -e <binario>` y `Terminal=false`: `tiny-launcher` ya no
envolvería el comando en otra terminal. Los binarios `tiny-apk`, `tiny-persist`,
`tiny-net` y `tiny-sys` los construye `core-rs/`; si todavía no están en `PATH`,
la entrada aparece igualmente y `foot` informa del error al abrirla.

`tinyalpine-session` arranca MangoWC, espera el socket `wayland-*` y lanza el
panel. El launcher se abre con `SUPER+d` (bajo demanda) o se precarga con
`TINYALPINE_PRELOAD_LAUNCHER=1`. No hay systemd, logind ni D-Bus.

## Icono

`assets/icon.svg` es de solo lectura y sigue siendo la fuente canónica.
`packaging/install-icon.sh` lo copia a
`/usr/share/icons/hicolor/scalable/apps/tinyalpine.svg` (y genera un PNG de
128×128 si existe `rsvg-convert`). El launcher no rasteriza SVG: dibuja una
réplica procedural de la geometría y colores del isotipo en `tiny-ui/src/logo.rs`
para no añadir un rasterizador ni embeber un asset derivado.

## Presupuesto de RAM (objetivo ≤ 45 MB en reposo)

| Componente | RSS esperado | Nota |
|---|---|---|
| MangoWC (sin Xwayland, sin blur/sombras/animaciones) | 20–32 MB | depende del driver GPU y de wlroots |
| `tiny-panel` | 2–4 MB | un buffer de 32 px de alto |
| `tiny-launcher` | 3–6 MB **solo al abrirse** | sale al lanzar o con Esc |
| `ext-toggle` / helpers | 0 en reposo | procesos efímeros |
| **Total sin launcher residente** | **22–36 MB** | objetivo ≤ 45 MB |

Estas cifras son estimaciones de ingeniería; deben confirmarse con
`/proc/<pid>/status` (`VmRSS`) o `smem -tk` en el hardware objetivo. Ver
`docs/reports/REPORT-007-wayland-desktop.md` para el desglose y los riesgos.

## Pruebas

```sh
cd desktop
cargo test          # canvas, keymap, parser .desktop, fuzzy, config del panel
cargo clippy --all-targets
```

`cargo test` no necesita compositor: los binarios solo se conectan a Wayland en
`main`. Para una prueba de humo real hace falta MangoWC (o cualquier compositor
con `zwlr_layer_shell_v1`) y `WAYLAND_DISPLAY`.

## Limitaciones conocidas

- El launcher usa un mapa de teclado US; no hay IME, composición Unicode ni
  repetición de teclas gestionada por el cliente.
- Solo se renderiza Latin básico (fuente 8x8); nombres no ASCII muestran `?`.
- `tiny-panel` escribe `extensions.conf` y llama a un hook; un `lowerdir` de
  overlay ya montado no puede cambiarse en caliente. El arranque siguiente
  aplica la selección completa.
- `tiny-persist` requiere root; el panel lo comprueba y reporta el error sin
  elevar privilegios.
