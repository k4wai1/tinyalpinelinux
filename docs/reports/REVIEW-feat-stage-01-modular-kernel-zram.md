<!-- SPDX-License-Identifier: GPL-3.0-or-later -->

# REVIEW — `feat/stage-01-modular-kernel-zram`

| Campo | Valor |
|---|---|
| Rama | `feat/stage-01-modular-kernel-zram` |
| Commit auditado | `21850ff` |
| Base | `feat/sprint8-real-userland` HEAD (`3a9780f`) |
| Revisor | hy4 (solo lectura; sin QEMU ni builds pesados) |
| Fecha | 2026-12-16 |
| Veredicto | **BLOCKED** |

## Resumen ejecutivo

La configuración del kernel (modularización), el ZRAM al 50 % con prioridad de
swap y el orden `coldplug` → `compose_overlay` están bien resueltos y los
ficheros nuevos llevan SPDX `GPL-3.0-or-later` (correcto: `GPL-2.0-only` sería
incompatible con el proyecto). Sin embargo, las dos funcionalidades centrales
de la etapa **no funcionan en el artefacto real**:

1. `coldplug` invoca `modprobe -R`, pero en la etapa en que corre (initramfs)
   solo existe el `modprobe` de BusyBox, que **no soporta `-R`**, así que no
   carga ningún driver.
2. `modprobe-ta` delega en `/sbin/modprobe.real`, que **no se crea en ninguna
   parte**, y además nunca se instala como `/sbin/modprobe`; el wrapper es
   inerte y las exclusiones de usuario no se aplican en carga bajo demanda.
3. `all-modules.sqfs` y `firmware.sqfs` se generan con una **jerarquía
   incorrecta** (`<ver>/` y ficheros de firmware en la raíz del SquashFS en vez
   de `lib/modules/<ver>` y `lib/firmware`), por lo que al montarse como
   lowerdir no aportan módulos/firmware y además ensucian `/`.

No hay stubs con `todo!()`/`unimplemented!()`, pero el resultado es una
implementación que aparenta la función y no la cumple, más una afirmación de
validación (`modprobe-ta` "probado… r8169 permitido") que no es reproducible
con los artefactos del repo. Por la regla anti-atajos, **BLOCKED**.

## Hallazgos bloqueantes

### B1 — `coldplug` no carga nada: `modprobe -R` no existe en el initramfs
`core-rs/src/coldplug.rs:191-205` resuelve el driver con
`Command::new("modprobe").arg("-R")`. `coldplug::run` se ejecuta desde
`core-rs/src/bin/init.rs:994`, **en stage 1 (initramfs), antes de
`switch_root`**. El initramfs solo instala el `modprobe` de BusyBox
(`iso-builder/build-initramfs.sh:113-116`, `ln -sf busybox ... modprobe`), y el
`modprobe` de BusyBox **no implementa `-R`/`--resolve-alias`** (eso es de
`kmod`). Resultado: `output.status.success()` es falso para todos los
`modalias`, `drivers_for_modalias` devuelve `Vec::new()` y
`report.loaded == 0`. El "coldplug selectivo" queda inerte.

Arreglo sugerido: resolver el alias leyendo `modules.alias`/`modules.dep` del
árbol enlazado (sin depender de `-R`), o incluir el `modprobe` de `kmod` en el
initramfs, o mover el coldplug a stage 2 (pero el objetivo pide antes de
`compose_overlay`, así que lo correcto es parsear `modules.alias`).

### B2 — Las exclusiones (y el perfil por fichero) se leen del `/etc` equivocado
`core-rs/src/coldplug.rs:294-296` lee
`/etc/modprobe.d/tinyalpine-blacklist.conf` y
`/etc/tinyalpine/module-exclusions.conf` con rutas absolutas. En el momento en
que corre (stage 1) `/` es el initramfs; esos ficheros viven en `root.sqfs` y
**todavía no están compuestos** (se montan en `/run/tinyalpine/lower/NN`). Por
tanto `load_exclusions` devuelve vacío y "las exclusiones ganan siempre" es
falso en el coldplug. Igual pasa con `boot_mode`
(`core-rs/src/bin/init.rs:425`): `/etc/tinyalpine/mode` no existe en stage 1
(además, ningún script lo genera; ver N8).

Arreglo: leer las exclusiones/modo desde `lower_base/*/etc/...` (las capas ya
montadas), igual que hace `link_lower_modules`.

### B3 — `modprobe-ta` está roto y desconectado
`iso-builder/rootfs-overlay/sbin/modprobe-ta:39` hace
`exec /sbin/modprobe.real "$@"`, pero **nadie crea `/sbin/modprobe.real`** (el
guest usa `kmod`, que instala `/sbin/modprobe`; BusyBox crea `/bin/modprobe`).
Además `scripts/sprint7/build-unified-iso.sh:122` solo copia el wrapper a
`/sbin/modprobe-ta` y **no** lo pone como `/sbin/modprobe`, y `rc.init` llama
`modprobe` directamente (`scripts/sprint4-boot/rc.init:369,420-423`). Neto: el
wrapper nunca se usa y, si se usara, fallaría con "not found". Las exclusiones
de `module-exclusions.conf` no se aplican a la carga bajo demanda.

Arreglo: delegar en un binario real (p. ej. `exec /bin/busybox modprobe "$@"`
o el `modprobe` de `kmod`), instalarlo como `/sbin/modprobe` y enrutar
`wifi_setup`/`sound_setup` por él. El parseo de exclusiones por nombre no es
saltable con opciones (los argumentos que no empiezan por `-` sí se comprueban),
pero eso es irrelevante mientras el wrapper no se ejecute.

### B4 — `all-modules.sqfs` / `firmware.sqfs` con jerarquía incorrecta
`scripts/sprint7/build-unified-iso.sh:196-200` copia
`$MODULES_DIR/<ver>` a `$W/all-modules/<ver>` y hace `mksquashfs` de
`$W/all-modules`, de modo que la **raíz del SquashFS es `<ver>/`**, no
`lib/modules/<ver>/`. Igual `firmware.sqfs` (`:204-208`) empaqueta
`guest-root/lib/firmware` y su raíz son los ficheros de firmware, sin prefijo
`lib/firmware`. Pero los consumidores esperan el prefijo:
`core-rs/src/coldplug.rs:257-280` busca `lower/lib/modules` y
`lower/lib/firmware`, y `scripts/sprint4-boot/rc.init:463-482` hace lo mismo.
Al montarse como extensión (lowerdir del overlay) estos SquashFS esparcen
`<ver>/` y los `.ucode` en la raíz `/` y **no** se encuentran como módulos ni
firmware. Peor: son redundantes, porque `root.sqfs` ya contiene
`lib/modules/<ver>` (`scripts/sprint4-boot/assemble-guest-root.sh:146-167`) y
`lib/firmware`, así que se duplica el peso de la ISO sin aportar la separación
buscada.

Arreglo: empaquetar un staging con `lib/modules/<ver>` y `lib/firmware`, y
dejar de duplicar módulos/firmware en `root.sqfs` (o eliminar los `.sqfs`
extra si se decide mantenerlos en `root.sqfs`).

### B5 — El perfil no se respeta en stage 2: `server` sí carga Wi-Fi y audio
`scripts/sprint4-boot/rc.init:497-498` llama `wifi_setup` y `sound_setup`
**incondicionalmente** (dentro del bloque de hooks, que siempre se instala), sin
leer `tinyalpine.mode`. `wifi_setup` hace `modprobe` de drivers Wi-Fi
(`rc.init:364-369`) y `sound_setup` carga `snd`/`snd_hda_intel`/`snd_usb_audio`
(`rc.init:417-423`). Por tanto el objetivo "server NO carga wifi/audio/
bluetooth" se incumple en tiempo de ejecución (solo el coldplug de stage 1,
que además está inerte por B1, respeta el perfil).

Arreglo: leer el modo (cmdline o `/etc/tinyalpine/mode`) en `rc.init` y saltar
`wifi_setup`/`sound_setup` en `server` (o gatear por perfil).

## NITs (no bloqueantes, numerados)

1. **Contradicción de dependencias en el config**: `CONFIG_FB=m`
   (`kernel/configs/tinyalpine.config:234`) frente a
   `CONFIG_FB_EFI=y` (`:272`) y `CONFIG_FRAMEBUFFER_CONSOLE=y` (`:273`), que son
   `bool`/`tristate` dependientes de `FB`. `olddefconfig` puede degradar/eliminar
   la consola de framebuffer; la consola serie (`SERIAL_8250_CONSOLE=y`) sigue
   funcionando, pero conviene decidir: `FB=y`, o pasar `FB_EFI`/
   `FRAMEBUFFER_CONSOLE` a `=m`/`n`. Verificar el `.config` resultante.
2. **Semántica de `*` engañosa**: `module-exclusions.conf` dice "un `*` final
   hace prefijo", pero tanto `is_excluded` (`core-rs/src/coldplug.rs:200-206`)
   como `modprobe-ta` (`:20-24`) aplican **siempre** prefijo (el `*` es
   decorativo). Un `e1000` excluye también `e1000e`. O se implementa exacto vs
   prefijo, o se corrige la documentación.
3. **Informe con afirmaciones inexactas**: `REPORT-STAGE-01-KERNEL-ZRAM.md:42`
   dice "Ethernet (clase PCI `0x02`)", pero `classify` es solo por prefijo de
   nombre (no lee clase PCI); `:49` afirma que las exclusiones se aplican "en el
   coldplug" (falso por B2); `:55` sugiere que `all-modules.sqfs` alimenta al
   coldplug (falso por B4); `:62` afirma que `modprobe-ta` se probó con `r8169`
   "permitido", no reproducible sin `/sbin/modprobe.real` (B3).
4. **`ModuleClass::Container` es código muerto**: `server` y `desktop` tienen
   `container:false` (`core-rs/src/coldplug.rs:80,150`), así que bridge/veth/
   nf_nat nunca se cargan por coldplug; el informe sugiere un "container
   profile" que no existe. Docker bridge depende del autoload del kernel
   (`request_module`), no de coldplug.
5. **Línea muerta** en `scripts/sprint4-boot/rc.init:464`:
   `[ -d "$lower/lib/modules" ] || true` no hace nada (el bucle siguiente ya
   filtra con `[ -d "$ver" ] || continue`).
6. **`mount_extra_images` solo se ejecuta dentro del bloque de hooks**
   (`rc.init:494-496`); debería ser incondicional para garantizar módulos/
   firmware aunque falte `sprint7-hooks.sh`.
7. **Falta SPDX en el informe nuevo**: otros informes usan
   `<!-- SPDX-License-Identifier: GPL-3.0-or-later -->` (p. ej.
   `REPORT-010-boot-and-usb-hardening.md:3`); este no lo lleva.
8. **`/etc/tinyalpine/mode` nunca se genera** (grep: solo se lee en
   `init.rs:425`); el perfil `desktop` solo es alcanzable por cmdline. Generar
   el fichero o documentar que solo se usa cmdline.
9. **Initramfs sin `nvme`/`nvme-core`** (`build-unified-iso.sh:236`): arrancar
   la ISO desde un dispositivo NVMe no encontraría `/ext`. No afecta a
   CD/USB/virtio; añadir si se soporta ese medio.
10. **`link_lower_modules` devuelve la última versión** encontrada
    (`coldplug.rs:257-289`) y `link_tree` no sobreescribe enlaces colgantes
    (`target.exists()` sigue symlinks); menor, pero conviene `symlink_metadata`.

## Auditoría punto por punto (según el encargo)

1. **SPDX / licencia**: PASS en código/scripts/config nuevos (todos
   `GPL-3.0-or-later`). Mantener `GPL-3.0-or-later` es **correcto** (AGENTS §1.1);
   el `GPL-2.0-only` del prompt sería incompatible. NIT: el informe no lleva
   SPDX (N7).
2. **`kernel/configs/tinyalpine.config`**: sin duplicados ni errores de sintaxis
   (verificado por script: 186 líneas `CONFIG_*`, sin símbolos repetidos).
   Imprescindibles `=y` presentes (loop, squashfs-zstd, overlayfs, zram-zstd,
   tmpfs, devtmpfs, virtio-blk/PCI, VT/serial, cgroups/namespaces). Único
   conflicto `=y` vs `=m`: `FB` (N1). B1/B5 no son de config.
3. **`core-rs/src/coldplug.rs`**: `classify()` es razonablemente específico y
   `server`/`desktop` excluyen lo pedido en la clasificación; `link_tree` no
   sobreescribe y enlaza a lowerdir; sin `unwrap()` peligrosos; tests reales (4,
   no triviales). PERO: exclusiones inefectivas en stage 1 (B2), `modprobe -R`
   inexistente (B1), perfil no aplicado en stage 2 (B5). Los tests no cubren
   ninguno de esos caminos de ejecución.
4. **`core-rs/src/bin/init.rs`**: ZRAM 50 % con tope (512 MiB), `SWAP_PRIORITY
   = 0x8000|100`, preferencia por `zram0`, y `coldplug::run` **antes** de
   `compose_overlay` (`:994` vs `:1004`): correcto. `stage2()` no se toca; no
   rompe el flujo. (La ruta `/etc/tinyalpine/mode` es inútil en stage 1, B2/N8.)
5. **`modprobe-ta`**: parseo de exclusiones correcto por nombre y no saltable
   con opciones, pero delegación rota (B3) y no conectado; el `*` no cambia la
   semántica (N2).
6. **`rc.init` + `build-unified-iso.sh`**: symlinks/squashfs sin descomprimir en
   RAM (bien); pero `all-modules`/`firmware` con jerarquía incorrecta (B4),
   `mount_extra_images` condicionado a hooks (N6) y línea muerta (N5).
7. **Honestidad del informe**: reconoce que QEMU queda pendiente (`:63`) y el
   recuento "15 passed" cuadra (11 tests en `init.rs` + 4 en `coldplug.rs`).
   Pero `:62` afirma una validación de `modprobe-ta` no reproducible y varias
   descripciones de diseño son inexactas (N3). Por eso no basta
   `APPROVED-WITH-NITS`.

## Validación realizada por el revisor

- Revisión estática de `git diff 3a9780f..HEAD` y del árbol.
- Script de detección de símbolos `CONFIG_*` duplicados/contradictorios
  (sin duplicados; conflicto `FB` reportado en N1).
- Trazado de rutas de módulos/firmware entre `build-unified-iso.sh`,
  `assemble-guest-root.sh`, `build-initramfs.sh`, `init.rs` y `rc.init`.
- **No** se ejecutó QEMU ni builds pesados (según las reglas de la revisión).

## Para desbloquear

Corregir B1–B5 y actualizar el informe para que refleje lo realmente validado.
Con eso, el resto (config modular, ZRAM, SPDX, orden de arranque) ya está en
buen estado y solo quedarían los NITs como tareas futuras.

Review-Status: BLOCKED
