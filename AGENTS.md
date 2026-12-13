# AGENTS.md — TinyAlpine Orchestration & Engineering Protocol

## 1. Misión y Restricciones Duras del Proyecto
**TinyAlpine** fusiona la arquitectura volátil en RAM y persistencia explícita de **Tiny Core Linux (CorePure64)** con el ecosistema binario de **Alpine Linux (`musl` + `apk`)**, reescribiendo las herramientas base y el entorno gráfico mínimo en **Rust** bajo licencia **GPL-3.0-or-later**.

Todo agente que opere en este repositorio debe respetar estas restricciones sin excepción:
1. **Licencia:** Todo código fuente, script y configuración debe incluir cabecera `SPDX-License-Identifier: GPL-3.0-or-later`. Prohibido incorporar dependencias incompatibles con GPL-3.0-or-later.
2. **Target Único Base:** Binarios Rust compilados estáticamente contra `x86_64-unknown-linux-musl` (`RUSTFLAGS="-C target-feature=+crt-static -C opt-level=z -C lto=yes -C strip=symbols"`).
3. **Presupuesto de Memoria (2 GB RAM total):**
   - Base completa (Kernel + Initramfs + MangoWC + Lanzador + Daemons base) $\le$ **130 MB RAM** en reposo.
   - ZRAM (`zstd`) obligatorio desde el arranque temprano.
   - **Prohibido** descomprimir paquetes `.apk` en `/` (`tmpfs`); toda extensión debe montarse en solo lectura vía SquashFS + *loopback* / `overlayfs`.
4. **Cero Bloatware:** Prohibido usar `glibc`, `systemd`, `GTK`, `Qt`, `Electron` o runtimes pesados en el sistema base. UIs en Rust puro sobre protocolos Wayland (`xdg-shell`, `wlr-layer-shell`) para **MangoWC**, compositor Wayland oficial del proyecto.

---

## 2. Topología del Monorepo y Propiedad de Rutas
Para evitar conflictos de fusión (*merge conflicts*) durante el trabajo paralelo, cada rama solo puede modificar las rutas asignadas a su dominio (además de su propio reporte en `docs/reports/`):

```text
tinyalpine/
├── AGENTS.md                 # Reglas globales (solo editable por Orquestador en main)
├── LICENSE                   # GNU General Public License v3.0 or later
├── assets/                   # Identidad visual (logo.svg, iconos Wayland)
├── scripts/                  # Automatización de worktrees, CI local y QEMU test runner
├── kernel/                   # [Dominio A] Configs mínimos, parches, build.sh y grabador USB
├── core-rs/                  # [Dominio B] init, tiny-apk, tiny-persist (Rust + musl)
├── desktop/                  # [Dominio C] MangoWC config, tiny-launcher y panel Rust
├── extensions/               # [Dominio D] Recetas SquashFS para rustc/cargo, Docker y OpenCode
├── iso-builder/              # [Dominio E] Empaquetado ISO híbrida BIOS/UEFI
└── docs/reports/             # [Compartido - Solo creación] Reportes técnicos numerados
```

## 3. Arquitectura de Ejecución Paralela (Orquestador + Subagentes)

### Roles
* **Agente Orquestador (Principal):** Descompone objetivos en tareas atómicas, crea los `git worktree` por rama, asigna parejas (Builder + Reviewer), monitoriza el estado de las ramas y ejecuta la integración final hacia `integration` y `main`. Nunca bloquea su ciclo esperando una revisión.
* **Subagente Constructor (DeepSeek):** Implementa código, scripts o investigaciones dentro de su rama y worktree asignado. Realiza commits atómicos, verifica compilación/tests locales y emite un reporte de hallazgos.
* **Subagente Revisor (hy4):** Audita cada commit de su rama asignada en paralelo. Evalúa: (1) cumplimiento GPL-3.0-or-later, (2) compilación limpia musl, (3) impacto en RAM/tamaño y (4) ausencia de regresiones.

### Protocolo de Ramas y Semáforo No Bloqueante
* **Aislamiento físico:** Cada tarea paralela se ejecuta en `../tinyalpine-worktrees/<nombre-rama>` asociado a la rama `research/<tema>` o `feat/<modulo>`.
* **Flujo continuo:**
  * En cuanto DeepSeek hace push/commit en `feat/X`, hy4 inicia la auditoría sobre ese commit.
  * Si la rama no tiene dependencias bloqueantes, el Orquestador lanza inmediatamente a otro DeepSeek en `feat/Y` (en otro worktree).
* **Veredictos de hy4** (escritos en `docs/reports/REVIEW-<rama>.md` y en el último commit trailer):
  * `Review-Status: APPROVED` $\rightarrow$ Rama lista para que el Orquestador la fusione en `integration`.
  * `Review-Status: APPROVED-WITH-NITS` $\rightarrow$ Rama apta para merge; las mejoras menores se encolan como tarea futura sin frenar el avance.
  * `Review-Status: BLOCKED` $\rightarrow$ Única señal que detiene el merge. Se dispara solo por: violación GPL-3.0-or-later, fallo de compilación musl, kernel panic / fallo de arranque en QEMU, o exceso grave de RAM. DeepSeek corrige sobre la misma rama mientras las demás ramas paralelas siguen trabajando.

### Convención de Commits
```text
<tipo>(<ámbito>): <descripción imperativa breve>

Agent-Role: builder|reviewer|orchestrator
Agent-Model: deepseek|hy4
Review-Status: PENDING|APPROVED|APPROVED-WITH-NITS|BLOCKED
```

## 4. Cola Inicial — Sprint 0: Investigación Paralela Upstream
El Agente Orquestador debe lanzar simultáneamente estas dos líneas de investigación antes de escribir código de producción:

### Tarea Paralela 1 — Rama `research/tinycore-corepure64`
* **Asignación:** Constructor DeepSeek-A + Revisor hy4-A
* **Ámbito exclusivo:** `kernel/`, `docs/reports/REPORT-001-tinycore-audit.md`
* **Objetivos:**
  * Descargar e inspeccionar las ISOs oficiales de Tiny Core Linux CorePure64 v16.x y v17.x.
  * Extraer y comparar sus archivos `.config` del kernel (`scripts/extract-ikconfig`), tamaño de `vmlinuz`, compresión usada (xz/zstd/gzip), módulos empaquetados en `modules64.gz` y estructura de `rootfs64.gz`.
  * Diagnosticar técnicamente el incremento de tamaño y latencia de arranque/respuesta entre v16 y v17 (reportado por la comunidad, ej. Locos por Linux).
  * Documentar el ciclo exacto de arranque (`init` $\rightarrow$ `/etc/init.d/tc-config` $\rightarrow$ `tce-load` $\rightarrow$ `filetool.sh`) para replicar su modelo volátil en Rust.
* **Criterio de cierre (hy4-A):** `REPORT-001-tinycore-audit.md` incluye tabla comparativa exacta (bytes, opciones de kernel activadas/desactivadas, tiempos en QEMU) y propuesta de `.config` base mínimo.

### Tarea Paralela 2 — Rama `research/alpine-musl-apk`
* **Asignación:** Constructor DeepSeek-B + Revisor hy4-B
* **Ámbito exclusivo:** `core-rs/`, `docs/reports/REPORT-002-alpine-apk-bridge.md`
* **Objetivos:**
  * Descargar e inspeccionar `alpine-minirootfs` (x86_64, última rama estable y edge).
  * Documentar la estructura interna de los paquetes `.apk` (formato `APKINDEX.tar.gz`, firmas criptográficas, metadatos `.PKGINFO`, triggers y scripts `.pre-install`/`.post-install`).
  * Diseñar la arquitectura de `tiny-apk` en Rust: cómo resolver el grafo de dependencias de Alpine, descargar los `.apk`, convertir cada paquete (o grupo lógico) en imágenes `.sqfs` (SquashFS zstd) y montarlas dinámicamente en `/` sin consumir RAM en extracción.
  * Identificar qué paquetes de Alpine requieren manejo especial de estado mutable (`/var`, `/etc`, sockets de `dockerd`) al vivir sobre un sistema de solo lectura.
* **Criterio de cierre (hy4-B):** `REPORT-002-alpine-apk-bridge.md` especifica el esquema de datos del parser de `APKINDEX`, estrategia de montaje SquashFS/OverlayFS y lista de rutas mutables persistentes.

## 5. Protocolo de Integración (Merge a `integration` / `main`)
* Cuando `research/tinycore-corepure64` y `research/alpine-musl-apk` tengan `Review-Status: APPROVED`:
* El Orquestador ejecuta `git merge --no-ff` de ambas ramas hacia `integration` (al tocar rutas disjuntas, el merge será limpio sin conflictos).
* A partir de los hallazgos consolidados en `REPORT-001` y `REPORT-002`, el Orquestador abre el Sprint 1 con tres ramas en paralelo:
  * `feat/kernel-builder` (scripts y CLI de compilación de kernel + creador USB)
  * `feat/core-rust-init` (init mínimo + `tiny-persist` en Rust/musl)
  * `feat/tiny-apk` (gestor de paquetes Alpine $\rightarrow$ SquashFS en Rust)

---

## Script de Arranque para el Espacio de Trabajo Paralelo

Para que tu agente orquestador pueda ejecutar exactamente esta topología desde el primer minuto sin colisiones en Git, guarda este script en `scripts/spawn-parallel.sh`:

```bash
#!/usr/bin/env bash
# SPDX-License-Identifier: GPL-3.0-or-later
set -euo pipefail

WORKTREE_BASE="../tinyalpine-worktrees"
mkdir -p "$WORKTREE_BASE"

# Asegura rama integration actualizada desde main
git checkout main
git branch -f integration main

# Crea ramas y worktrees aislados para las investigaciones paralelas
BRANCHES=(
  "research/tinycore-corepure64"
  "research/alpine-musl-apk"
)

for branch in "${BRANCHES[@]}"; do
  wt_dir="$WORKTREE_BASE/${branch//\//-}"
  if [ ! -d "$wt_dir" ]; then
    git worktree add -b "$branch" "$wt_dir" main
    echo "[OK] Worktree listo: $wt_dir -> rama $branch"
  else
    echo "[SKIP] Worktree ya existe: $wt_dir"
  fi
done

git worktree list
```

---

## 6. Operación con OpenCode (V2)

En OpenCode V2 la herramienta para despachar subagentes es `subagent` (no `Task`), y la configuración de agentes usa `permissions` (no `tools:`). Los agentes viven en `.opencode/agents/` y las reglas de directorios en `opencode.json`.

| Rol en OpenCode | Modelo asignado | Permisos | Función en TinyAlpine |
|---|---|---|---|
| `build` (Orquestador) | DeepSeek V4.1 Flash (free) | Total | Crea `git worktree`, lanza subagentes en paralelo con `subagent`, integra ramas aprobadas en `integration`. |
| `builder` (Subagente) | `opencode/deepseek-v4.1-flash-free` | Escritura + Shell en su worktree | Investiga upstream, escribe Rust (musl), scripts de kernel y genera `REPORT-XXX.md`. |
| `reviewer` (Subagente) | `opencode/hy4-flash-free` | Escritura solo en `docs/reports/` + Shell | Audita commits en paralelo (GPL-3.0-or-later, tamaño, RAM, musl) y escribe `REVIEW-<rama>.md`. |
| `context-auditor` (Subagente) | Hereda del padre (no hay modelo de 4M en `opencode models`) | Solo lectura (`edit: deny`) | Analiza en una pasada configs del kernel, `APKINDEX` o el monorepo completo para detectar conflictos antes del merge. |

### Despacho paralelo (Turno 1)
```text
Lee AGENTS.md. Verifica que existen los worktrees:
1) ../tinyalpine-worktrees/research-tinycore-corepure64 (rama research/tinycore-corepure64)
2) ../tinyalpine-worktrees/research-alpine-musl-apk (rama research/alpine-musl-apk)

Lanza EN PARALELO con la herramienta `subagent` dos subagentes `builder` independientes (uno por cada worktree):
- Subagente 1 (en ../tinyalpine-worktrees/research-tinycore-corepure64): Ejecuta la Tarea Paralela 1 de AGENTS.md (auditoría técnica de Tiny Core CorePure64 v16 vs v17, extracción de .config del kernel, análisis de peso/latencia y ciclo de arranque), guarda scripts de inspección en kernel/ y el informe completo en docs/reports/REPORT-001-tinycore-audit.md, y haz commit.
- Subagente 2 (en ../tinyalpine-worktrees/research-alpine-musl-apk): Ejecuta la Tarea Paralela 2 de AGENTS.md (auditoría de alpine-minirootfs, estructura de APKINDEX y .apk, diseño de tiny-apk en Rust hacia SquashFS/OverlayFS y rutas mutables persistentes), guarda prototipos/esquemas en core-rs/ y el informe completo en docs/reports/REPORT-002-alpine-apk-bridge.md, y haz commit.

Cuando ambos terminen sus commits, lanza en paralelo dos subagentes `reviewer` (uno por cada worktree) para auditar ambas ramas y generar sus archivos REVIEW-*.md.
```

### Ciclo continuo sin tiempos muertos
* **Turno 1 (Paralelo):** Builder-A y Builder-B investigan o programan en ramas disjuntas (`kernel/` vs. `core-rs/`).
* **Turno 2 (Paralelo cruzado):** Mientras Reviewer-A y Reviewer-B auditan los commits recién hechos en `research/*`, el Orquestador ya puede abrir los worktrees del Sprint 1 (`feat/kernel-builder` y `feat/tiny-apk`) para que los constructores sigan avanzando sin esperar.
* **Antes de cada merge a `integration`:** Invocas a `context-auditor` para pasarle de golpe todos los archivos nuevos y validar coherencia global antes de consolidar.
