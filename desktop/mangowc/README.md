<!-- SPDX-License-Identifier: GPL-2.0-only -->
# MangoWC en TinyAlpine

`config.conf` es la configuración mínima que TinyAlpine instala como
`/etc/tinyalpine/mango/config.conf`. MangoWC moderno no usa `config.def.h`:
lee `config.conf` (INI simple) o `config.toml` desde `-c`, `~/.config/mango/`
o `/etc/mango/`. Este archivo es el equivalente funcional de `config.def.h` y
se mantiene deliberadamente pequeño.

## Build

Dependencias de compilación (Alpine; los nombres exactos dependen de la rama):

```sh
apk add build-base meson ninja pkgconf \
    wayland-dev wayland-protocols wlroots-dev \
    libinput-dev libxkbcommon-dev pixman-dev libdrm-dev \
    pcre2-dev cjson-dev pango-dev cairo-dev mesa-dev \
    scenefx-dev
```

MangoWC 0.19.x exige `wlroots-0.20`, `scenefx-0.5`, `libinput >= 1.27.1` y
`wayland-server >= 1.23.1`. Si `scenefx-dev` no está en la rama estable de
Alpine, hay que compilar `scenefx` 0.5 desde fuente o usar una rama edge
fijada. No se permite instalar nada en el host con `sudo`; el build va en un
contenedor o en un chroot de la ISO.

```sh
git clone --depth=1 --branch v0.19.14 https://github.com/mangowm/mango.git
cd mango
meson setup build \
    --buildtype=release \
    -Db_lto=true \
    -Dstrip=true \
    -Dxwayland=disabled
ninja -C build
install -Dm755 build/mango /usr/bin/mango
```

Flags relevantes para el presupuesto de 2 GB:

- `-Dxwayland=disabled`: elimina Xwayland y las dependencias `xcb*`; ahorra
  ~20–30 MB de RSS y acelera el arranque. Los clientes deben ser Wayland.
- `-Dbuildtype=release -Db_lto=true -Dstrip=true`: binario más pequeño y sin
  símbolos de depuración.
- Sin wallpapers animados ni daemons de notificación/composición extra.
- `config.conf` desactiva blur, sombras, animaciones y `enable_hotarea`.

Si el equipo no tiene GPU con aceleración, `WLR_RENDERER=pixman` puede usarse
con wlroots, pero MangoWC/scenefx está desarrollado y probado sobre GLES2.
Trátese como experimental y mídase el RSS antes de adoptarlo.

## Instalación y validación

```sh
install -d /etc/tinyalpine/mango
install -m644 config.conf /etc/tinyalpine/mango/config.conf
mango -c /etc/tinyalpine/mango/config.conf -p   # valida y sale
```

Arranque sin systemd:

```sh
TINYALPINE_PRELOAD_LAUNCHER=0 /usr/bin/tinyalpine-session
```

`tinyalpine-session` lanza `mango`, espera el socket Wayland y arranca
`tiny-panel`. El launcher se abre bajo demanda con `SUPER+d`. No hay
`systemctl`, `logind`, `dbus-daemon` obligatorio ni display manager.

## Atajos orientados a terminal

| Atajo | Acción |
|---|---|
| `SUPER+Return` | `foot` |
| `SUPER+Shift+Return` | `foot -e tmux new -As main` |
| `SUPER+d` | `tiny-launcher` |
| `SUPER+Shift+r` | recargar configuración |
| `SUPER+Shift+q` | salir de MangoWC |
| `ALT+q` | cerrar ventana |
| `ALT+f` | pantalla completa |
| `ALT+\\` | flotante |
| `ALT+z` | scratchpad |
| `ALT+←/→/↑/↓` | foco direccional |
| `SUPER+Shift+←/→/↑/↓` | mover ventana |
| `Ctrl+1..9` | ver tag |
| `Alt+1..9` | mover ventana al tag |
| `SUPER+n` | cambiar layout |
| `SUPER+Tab` | overview de tags |
| `SUPER+botón izq./der.` | mover/redimensionar con ratón |

## Presupuesto de RAM

| Elemento | RSS estimado |
|---|---|
| `mango` (sin Xwayland, efectos off) | 20–32 MB |
| `tiny-panel` | 2–4 MB |
| `tiny-launcher` (solo al abrirse) | 3–6 MB |
| **Reposo sin launcher** | **22–36 MB** |

El objetivo ≤ 45 MB se cumple si no se abre el launcher de forma permanente y
no se ejecutan clientes pesados. `foot` u otro terminal suman su propio RSS
(≈ 8–15 MB) y quedan fuera de la cifra del compositor. Medir con
`/proc/<pid>/status` o `smem -tk` en el hardware real; las cifras son
estimaciones, no mediciones.

## Licencia (riesgo de integración)

El código de MangoWC upstream es **GPL-3.0**. Este repositorio es
`GPL-2.0-only`. La configuración de este directorio es obra independiente y
lleva SPDX `GPL-2.0-only`, pero **distribuir MangoWC junto con TinyAlpine en
una misma imagen** es una combinación GPL-2.0-only + GPL-3.0 que requiere
revisión legal del orquestador. Se documenta como riesgo abierto en
`docs/reports/REPORT-007-wayland-desktop.md`; no se copia código de MangoWC en
este repositorio.
