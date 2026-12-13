# AGENTS.md — TinyAlpine Orchestration & Engineering Protocol

## 1. Misión y Restricciones Duras del Proyecto
**TinyAlpine** fusiona la arquitectura volátil en RAM y persistencia explícita de **Tiny Core Linux (CorePure64)** con el ecosistema binario de **Alpine Linux (`musl` + `apk`)**, reescribiendo las herramientas base y el entorno gráfico mínimo en **Rust** bajo licencia **GPLv2**.

Todo agente que opere en este repositorio debe respetar estas restricciones sin excepción:
1. **Licencia:** Todo código fuente, script y configuración debe incluir cabecera `SPDX-License-Identifier: GPL-2.0-only`. Prohibido incorporar dependencias incompatibles con GPLv2.
2. **Target Único Base:** Binarios Rust compilados estáticamente contra `x86_64-unknown-linux-musl` (`RUSTFLAGS="-C target-feature=+crt-static -C opt-level=z -C lto=yes -C strip=symbols"`).
3. **Presupuesto de Memoria (2 GB RAM total):**
   - Base completa (Kernel + Initramfs + MangoWC + Lanzador + Daemons base) $\le$ **130 MB RAM** en reposo.
   - ZRAM (`zstd`) obligatorio desde el arranque temprano.
   - **Prohibido** descomprimir paquetes `.apk` en `/` (`tmpfs`); toda extensión debe montarse en solo lectura vía SquashFS + *loopback* / `overlayfs`.
4. **Cero Bloatware:** Prohibido usar `glibc`, `systemd`, `GTK`, `Qt`, `Electron` o runtimes pesados en el sistema base. UIs en Rust puro sobre protocolos Wayland (`xdg-shell`, `wlr-layer-shell`) para **MangoWC**.

---

## 2. Topología del Monorepo y Propiedad de Rutas
Para evitar conflictos de fusión (*merge conflicts*) durante el trabajo paralelo, cada rama solo puede modificar las rutas asignadas a su dominio (además de su propio reporte en `docs/reports/`):

```text
tinyalpine/
├── AGENTS.md                 # Reglas globales (solo editable por Orquestador en main)
├── LICENSE                   # GNU General Public License v2.0
├── assets/                   # Identidad visual (logo.svg, iconos Wayland)
├── scripts/                  # Automatización de worktrees, CI local y QEMU test runner
├── kernel/                   # [Dominio A] Configs mínimos, parches, build.sh y grabador USB
├── core-rs/                  # [Dominio B] init, tiny-apk, tiny-persist (Rust + musl)
├── desktop/                  # [Dominio C] MangoWC config, tiny-launcher y panel Rust
├── extensions/               # [Dominio D] Recetas SquashFS para rustc/cargo, Docker y OpenCode
├── iso-builder/              # [Dominio E] Empaquetado ISO híbrida BIOS/UEFI
└── docs/reports/             # [Compartido - Solo creación] Reportes técnicos numerados
```
