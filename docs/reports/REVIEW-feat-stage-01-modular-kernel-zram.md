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

## Re-revisión ef2d0a7

| Campo | Valor |
|---|---|
| Rama | `feat/stage-01-modular-kernel-zram` |
| Commit auditado | `ef2d0a7` (diff `21850ff..ef2d0a7`) |
| Base de la revisión anterior | `21850ff` |
| Revisor | hy4 (solo lectura; sin QEMU ni builds) |
| Fecha | 2026-12-17 |
| Veredicto | **BLOCKED** (regresión nueva R1; B1–B3/B5 cerrados, B4 parcial) |

### Estado de los bloqueantes anteriores

- **B1 — CERRADO.** `core-rs/src/coldplug.rs:229-260` resuelve el modalias
  parseando `modules.alias` (texto) con `alias_matches`/`resolve_modalias`, sin
  `modprobe -R`; `run()` pasa el nombre de driver explícito a `modprobe`
  (`coldplug.rs:375-387`), que en el initramfs es el `modprobe` de BusyBox y
  sabe cargar por nombre desde `modules.dep`. Tests nuevos
  `alias_matching_handles_wildcards` y
  `modalias_resolves_to_drivers_from_modules_alias` (`coldplug.rs:470-490`).
  Evidencia QEMU: `coldplug: loaded ahci …` y `3144 aliases`. Nota menor:
  `alias_matches` (`coldplug.rs:200-224`) asume que el patrón no empieza por
  `*` (el primer fragmento se exige como prefijo); los `modules.alias` reales
  no suelen empezar por `*`, así que no bloquea.
- **B2 — CERRADO.** `load_exclusions(&[PathBuf])` (`coldplug.rs:184-197`) y
  `read_modules_alias` (`coldplug.rs:250-260`) recorren `/` + capas
  `lower_base/*`; `run()` construye `roots` con `/` y
  `read_dir_sorted(lower_base)` (`coldplug.rs:352-355`). `boot_mode` en
  `core-rs/src/bin/init.rs:422-441` hace lo mismo con
  `/run/tinyalpine/lower`. `prepare_lowers` monta cada extensión en
  `/run/tinyalpine/lower/NN-nombre` (`init.rs:600-614`), donde está
  `root.sqfs` con `etc/...`. El log QEMU muestra `0 exclusions` porque los
  ficheros por defecto solo tienen comentarios; el smoke de stage 2 prueba el
  bloqueo con `r8169` (`EXCLUSION_BLOCKED`).
- **B3 — CERRADO en instalación, pero introduce R1.** `modprobe-ta:39` hace
  `exec /bin/busybox modprobe "$@"` y `assemble-guest-root.sh:180-185` lo
  instala como `/sbin/modprobe` (mueve el de kmod a `/sbin/modprobe.kmod`).
  `/bin/busybox` existe en el guest (`assemble-guest-root.sh:170-176`), y el
  smoke de QEMU demuestra `EXCLUSION_BLOCKED` a través del wrapper. Ver R1 por
  la pérdida de opciones de kmod.
- **B4 — PARCIAL.** Jerarquía corregida:
  `scripts/sprint7/build-unified-iso.sh:197-214` empaqueta
  `lib/modules/<ver>` y `lib/firmware`, y `assemble-guest-root.sh:180-185`
  conserva la ruta estándar. Evidencia QEMU:
  `coldplug: firmware from /run/tinyalpine/lower/01-root/lib/firmware` y
  `module tree: /lib/modules/6.18.67-tinyalpine/`. **Pero no se eliminó la
  duplicación** que pedía el arreglo: `assemble-guest-root.sh:146-167` sigue
  copiando el árbol completo (`.ko.zst` descomprimidos) a `root.sqfs` y
  `apk` ya deja `/lib/firmware` en `root.sqfs`; por tanto
  `all-modules.sqfs` y `firmware.sqfs` son extensiones redundantes que
  duplican peso en la ISO (el log QEMU ni siquiera los usa: enlaza desde
  `01-root`). No rompe el arranque, pero B4 no está cerrado del todo.
- **B5 — CERRADO.** `scripts/sprint4-boot/rc.init:497-510` lee
  `tinyalpine.mode=` de `/proc/cmdline` (o `/etc/tinyalpine/mode`) y solo
  llama `wifi_setup` en `desktop` y `sound_setup` en `desktop` o con
  `tinyalpine.audio=1`. Evidencia QEMU: `WIFI_DISABLED: mode=server` y
  `SOUND_DISABLED: mode=server`, `LSDMOD_ABSENT: snd/bluetooth/drm/bridge`.
  `wifi_setup`/`sound_setup` no se invocan en ningún otro punto del árbol.

### Regresión nueva (bloqueante)

**R1 — `/sbin/modprobe` pasa a BusyBox y rompe `modprobe -R` (Wi-Fi de
escritorio) y opciones de kmod.**
`scripts/sprint4-boot/assemble-guest-root.sh:180-185` reemplaza el
`/sbin/modprobe` de kmod por un symlink a `modprobe-ta`, que termina en
`exec /bin/busybox modprobe "$@"` (`iso-builder/rootfs-overlay/sbin/modprobe-ta:39`).
BusyBox `modprobe` **no soporta** `-R`/`--resolve-alias` (ni las directivas
`install`/`remove`/`softdep` de `modprobe.d`, ni opciones como `-d`/`-C` de
kmod). Sin embargo `scripts/sprint4-boot/rc.init:367` (introducido en sprint8)
sigue haciendo:

```sh
for drv in $(modprobe -R "$m" 2>/dev/null); do
```

Al resolver `modprobe` por `PATH` (`/sbin` antes que `/bin`), ahora se ejecuta
`modprobe-ta` → BusyBox `modprobe -R`, que falla y no devuelve drivers; la
autodetección Wi-Fi de `desktop` (`wifi_setup`) deja de cargar el driver por
modalias. El `/sbin/modprobe.kmod` movido en `assemble-guest-root.sh:182`
queda sin usar. Antes de esta rama ese camino usaba el `modprobe` de kmod
(el paquete `kmod` está instalado en `assemble-guest-root.sh:40`) y sí
funcionaba. Es una regresión funcional respecto a sprint8, además de perder
la semántica de kmod para `install`/`remove`.

Arreglo sugerido: que `modprobe-ta` delegue en `/sbin/modprobe.kmod` (kmod)
en lugar de BusyBox, o al menos reconozca las opciones de consulta (`-R`,
`-D`/`--show-depends`, etc.) y las pase a `modprobe.kmod`; alternativamente,
sustituir `modprobe -R` en `rc.init:367` por resolución directa de
`modules.alias` como ya hace Rust. Si se mantiene BusyBox como backend, hay
que eliminar el uso de `-R` en `rc.init`.

### NITs: estado

- **N1 CERRADO:** `CONFIG_FB=y` (`kernel/configs/tinyalpine.config:234`).
- **N7 CERRADO:** SPDX en `REPORT-STAGE-01-KERNEL-ZRAM.md:3`.
- **N2 PARCIAL:** Rust distingue exacto vs prefijo `*`
  (`coldplug.rs:172-179`), pero `modprobe-ta:18-24` sigue haciendo
  `sub(/\*$/,"",e)` + `index(n,e)==1` (siempre prefijo), de modo que una
  entrada plana `e1000` bloquea también `e1000e` en carga bajo demanda y no
  coincide con `module-exclusions.conf:3` ni con el coldplug. Además el
  comentario del test `coldplug.rs:451` menciona `r8169_foo` pero no lo
  asevera.
- **N3 PARCIAL:** el informe sigue afirmando `modprobe -R` en
  `REPORT-STAGE-01-KERNEL-ZRAM.md:42-43`, "Ethernet (clase PCI `0x02`)"
  (`:44`, la clasificación es por prefijo de nombre) y "15 tests OK"
  (`:38`, son 17: 11 en `init.rs` + 6 en `coldplug.rs`, como sí dice `:62`).
- **N4:** `ModuleClass::Container` se usa en `classify`/tests, pero
  `Profile::server`/`desktop` mantienen `container:false`
  (`coldplug.rs:67-78`), así que coldplug nunca carga bridge/veth.
- **N5:** sigue la línea muerta `[ -d "$lower/lib/modules" ] || true`
  (`rc.init:464`).
- **N6:** `mount_extra_images` sigue dentro del bloque de hooks
  (`rc.init:494-496`).
- **N8:** `/etc/tinyalpine/mode` sigue sin generarse en ningún script; el
  perfil solo es alcanzable por `tinyalpine.mode=`. `boot_mode` de Rust y el
  gate de `rc.init` mantienen ese fallback inútil.
- **N9/N10:** sin cambios (initramfs sin `nvme`; `link_tree` usa
  `target.exists()`).

### Validación de esta re-revisión

- Revisión estática de `git diff 21850ff..ef2d0a7` y de los ficheros
  completos afectados.
- `sh -n` de `modprobe-ta`, `rc.init`, `assemble-guest-root.sh`; `bash -n` de
  `build-unified-iso.sh` y `kernel/build.sh`: OK.
- Recuento de tests: `core-rs/src/bin/init.rs` 11 + `coldplug.rs` 6 = 17.
- Trazado de `modprobe`/`modprobe.kmod`/`-R` en todo el árbol (único uso de
  `-R` en `rc.init:367`).
- **No** se ejecutó QEMU ni builds (reglas del encargo).

### Veredicto

B1, B2, B3 (instalación), B5 y los NITs N1/N7 están resueltos; la evidencia
QEMU+KVM de `ef2d0a7` es coherente con el código para el modo `server`. Sin
embargo, R1 es una regresión funcional nueva (Wi-Fi de `desktop` vía
`modprobe -R` y pérdida de kmod tras el wrapper) y B4 dejó pendiente la
eliminación de la duplicación de módulos/firmware. Por ello no es apta para
merge todavía.

Review-Status: BLOCKED

## Re-revisión 8665b4a

| Campo | Valor |
|---|---|
| Rama | `feat/stage-01-modular-kernel-zram` |
| Commit auditado | `8665b4a` (diff `ef2d0a7..8665b4a`) |
| Revisor | hy4 (solo lectura; sin QEMU ni builds) |
| Fecha | 2026-12-17 |
| Veredicto | **BLOCKED** (R1 cerrado; B4-firmware sigue sin ejecutarse y el informe/commit afirman lo contrario) |

### R1 — CERRADO (camino normal)

- `iso-builder/rootfs-overlay/sbin/modprobe-ta:44-47` delega ahora en
  `/sbin/modprobe.kmod` (kmod real, conserva `-R`/`install`/`softdep`) y solo
  cae a `/bin/busybox modprobe` si no existe.
- `scripts/sprint4-boot/assemble-guest-root.sh:157-163` mueve el `modprobe` de
  kmod a `modprobe.kmod` y deja `/sbin/modprobe -> modprobe-ta`.
- Verificado en el artefacto real del CI (`iso-ci2`, construido tras `8665b4a`):
  `/sbin/modprobe -> modprobe-ta`, `/sbin/modprobe.kmod -> ../bin/kmod`,
  `/bin/kmod` presente (133320 B) y `/sbin/modprobe-ta` con la versión nueva
  (1589 B, delega en `modprobe.kmod`). `modprobe -R` de `rc.init:367` vuelve a
  usar kmod.
- **NIT de robustez (no bloqueante):** `assemble-guest-root.sh:160` hace
  `mv ... 2>/dev/null || true` y `:162` ejecuta
  `ln -sfn modprobe-ta "$GR/sbin/modprobe"` sin comprobar que el `mv` funcionó.
  Si el `mv` fallara, se sobrescribe el `modprobe` original con el symlink y no
  queda `modprobe.kmod`, con lo que el wrapper cae silenciosamente a BusyBox y
  se pierden `-R`/`install`/`softdep`. Conviene abortar si el `mv` falla (o
  verificar `[ -x "$GR/sbin/modprobe.kmod" ]` antes de sobrescribir).

### B4 — PARCIAL: módulos sí, firmware NO (bloqueante)

- **Módulos: CERRADO.** `assemble-guest-root.sh:141-143` ya no copia el árbol
  a `root.sqfs`. En el artefacto `iso-ci2`, `root.sqfs` **no tiene
  `lib/modules`** y `/ext/all-modules.sqfs` (6 258 688 B) contiene
  `lib/modules/6.18.67-tinyalpine/modules.alias` y `modules.dep`. Sin
  duplicación y con jerarquía correcta.
- **Firmware: NO CORREGIDO en el camino real de build.** En
  `scripts/sprint7/build-unified-iso.sh:207-217` el bloque de firmware lee
  `FIRMWARE_DIR="$W/guest-root/lib/firmware"` y hace el `rm -rf` **antes** de
  invocar `assemble-guest-root.sh` (`:232-235`). En un scratch limpio (CI,
  `--kernel-tarball`/`--core-dir`/`--desktop-dir`, `.github/workflows/build-artifacts.yml:211-220`)
  `$W/guest-root` todavía no existe en `:207`, así que:
  1. no se genera `firmware.sqfs` (el `if` es falso);
  2. el `rm -rf` no borra nada;
  3. `assemble-guest-root.sh` instala `sof-firmware`/`wireless-regdb` y
     `mksquashfs "$W/guest-root"` (`:238`) mete `/lib/firmware` en `root.sqfs`.
  Además, con `--root-dir` (`:221-225`) `FIRMWARE_DIR` apunta a `$W/guest-root`
  y no a `$ROOT_DIR`, por lo que tampoco se genera `firmware.sqfs` ni se quita
  de `root.sqfs`.
- **Evidencia empírica** (`/home/usb/tmp/stage01/iso-ci2/tinyalpine-tinyalpine.iso`,
  posterior a `8665b4a`):
  - `tinyalpine-tinyalpine.manifest.txt:7,16`: entre las extensiones solo está
    `all-modules.sqfs`; **no hay `firmware.sqfs`**.
  - `root.sqfs`: 761 entradas y **57 MB en `lib/firmware`** (`intel/`,
    `regulatory.db`, ...). La ISO sigue dependiendo de `/lib/firmware` dentro
    de `root.sqfs`.
- **Informe no veraz:** `docs/reports/REPORT-STAGE-01-KERNEL-ZRAM.md:59-60`
  afirma que `build-unified-iso.sh` «genera `all-modules.sqfs` (...) y
  `firmware.sqfs` (`/lib/firmware`) y los añade a `/ext` de la ISO», y el
  mensaje de `8665b4a` afirma que el firmware se borra de `root.sqfs`. Ambas
  cosas son falsas en el camino de build que usa el CI.
- Arreglo: mover el bloque de firmware **después** de `assemble-guest-root.sh`
  (o usar `$ROOT_DIR` en la rama `--root-dir`) y actualizar el informe y el
  commit; idealmente verificar tras el `mksquashfs` que `root.sqfs` no contiene
  `lib/firmware` y que `/ext/firmware.sqfs` existe.

### NITs: estado

- **N2 CERRADO:** `modprobe-ta:23-26` distingue exacto vs prefijo `*`, igual
  que `core-rs/src/coldplug.rs:174-179` y `module-exclusions.conf:3`
  (`r8169_foo` permitido; `r8169`/`snd_hda_intel` bloqueados).
- **N3 PARCIAL:** corregidos `resolve_modalias` (`REPORT:42-44`), familias
  Ethernet (`:45-47`) y 17 tests (`:38,64` = 11 en `init.rs` + 6 en
  `coldplug.rs`). Pero `:59-60` (`firmware.sqfs`) sigue siendo falso (ver B4).
- **N7 CERRADO:** SPDX en `REPORT-STAGE-01-KERNEL-ZRAM.md:3`.
- **N4 abierto:** `coldplug.rs:58,62` mantienen `container: false` en ambos
  perfiles (coldplug nunca carga bridge/veth/nf_nat).
- **N5 abierto:** línea muerta `[ -d "$lower/lib/modules" ] || true` en
  `scripts/sprint4-boot/rc.init:464`.
- **N6 abierto:** `mount_extra_images` sigue dentro del bloque de hooks
  (`rc.init:494-496`).
- **N8 abierto:** `scripts/` no genera `/etc/tinyalpine/mode`; solo se lee
  (`rc.init:499`, `core-rs/src/bin/init.rs:434`).
- **N9 abierto:** initramfs sin `nvme` (`build-unified-iso.sh` no lo incluye).
- **N10 abierto:** `coldplug.rs:299` sigue usando `target.exists()` en
  `link_tree`.
- Ninguno de N4–N6/N8–N10 es bloqueante por sí solo; se mantienen como deuda
  menor.

### Validación de esta re-revisión

- `git show 8665b4a` y lectura completa de `modprobe-ta`,
  `assemble-guest-root.sh`, `build-unified-iso.sh`, `rc.init`,
  `REPORT-STAGE-01-KERNEL-ZRAM.md` y `coldplug.rs`.
- Inspección solo lectura del artefacto `iso-ci2` (manifest + extracción de
  `root.sqfs`/`all-modules.sqfs` y `unsquashfs -l`) sin ejecutar QEMU ni
  builds.
- Trazado del orden `firmware` → `assemble-guest-root` → `mksquashfs` en el
  script `INNER` y en `.github/workflows/build-artifacts.yml`.
- **No** se ejecutó QEMU ni se construyó nada (reglas del encargo).

### Veredicto

R1 queda cerrado en el camino normal, los módulos ya no se duplican en
`root.sqfs` y N2/N3(parcial)/N7 están atendidos. Sin embargo, el bloque de
firmware de `8665b4a` no se ejecuta en el build real (orden y ruta
incorrectos), la ISO final sigue dependiendo de `/lib/firmware` en `root.sqfs`
y tanto el commit como el informe afirman lo contrario. Al ser la corrección
central de B4 inexistente en el artefacto y el informe no veraz, el veredicto
es **BLOCKED** hasta mover el bloque tras el ensamblado del guest root y
corregir el informe.

## Re-revisión 9a3dea2

| Campo | Valor |
|---|---|
| Rama | `feat/stage-01-modular-kernel-zram` |
| Commit auditado | `9a3dea2` (cambios `8665b4a..9a3dea2`, fix en `78cf761`) |
| Revisor | hy4 (solo lectura; sin QEMU ni builds) |
| Fecha | 2026-12-17 |
| Veredicto | **APPROVED-WITH-NITS** |

### B4 — CERRADO

- `78cf761` mueve el split de firmware a justo después de
  `assemble-guest-root.sh` y antes de `mksquashfs "$W/guest-root"` en
  `scripts/sprint7/build-unified-iso.sh:226-246` (rama estándar del build/CI).
  El `rm -rf "$W/guest-root/lib/firmware"` sí se ejecuta antes de crear
  `root.sqfs`, y se elimina el `TINYALPINE_MODULES_DIR` ya innecesario para
  `assemble-guest-root.sh` (no se usa en ese script).
- Verificado de forma independiente sobre el artefacto del CI `iso-ci3`
  (`/home/usb/tmp/stage01/iso-ci3/tinyalpine-tinyalpine.iso`, manifest con
  `firmware.sqfs` 15 159 296 B, `all-modules.sqfs` 6 258 688 B, `root.sqfs`
  110 489 600 B):
  - `unsquashfs -ll ext/root.sqfs`: **0 entradas** en `lib/firmware` y **0**
    en `lib/modules/<ver>` (solo `lib/modules-load.d` y
    `usr/lib/modules-load.d`).
  - `firmware.sqfs` contiene `lib/firmware/...` (p. ej. `intel/sof/...`).
  - `all-modules.sqfs` contiene `lib/modules/6.18.67-tinyalpine/` con
    `build`, `kernel`, etc.
  - `root.sqfs`: `sbin/modprobe -> modprobe-ta`, `modprobe-ta` 1589 B,
    `sbin/modprobe.kmod -> ../bin/kmod`.
- `serial.log` de `qemu3` confirma `firmware from .../01-firmware/lib/firmware`,
  overlay con `00-all-modules`/`01-firmware` como lowerdirs, `zram0 zstd`,
  `LSDMOD_ABSENT: snd/bluetooth/drm/bridge`, `LSDMOD_ETHERNET_OK`,
  `EXCLUSION_BLOCKED`, `SMOKE_DONE`. Coherente con `9a3dea2` en
  `REPORT-STAGE-01-KERNEL-ZRAM.md` (sin afirmaciones falsas ya sobre
  `firmware.sqfs`).

### NIT de modprobe — CERRADO

`scripts/sprint4-boot/assemble-guest-root.sh:157-168` solo crea
`/sbin/modprobe -> modprobe-ta` si el `mv` a `modprobe.kmod` tuvo éxito y
`modprobe.kmod` es ejecutable; si falla avisa y conserva kmod. Ya no puede
quedar el wrapper sin backend kmod.

### NITs abiertos (no bloqueantes)

- **Nuevo (menor):** con `--root-dir DIR` o `--root FILE`
  (`build-unified-iso.sh:208-214`) no se hace el split de firmware ni se
  genera `firmware.sqfs`; el usuario que use esas ramas debe aportar su
  `--root` sin firmware o añadir el `--ext` a mano. No afecta al build de CI.
- **N4, N5, N6, N8, N9, N10:** siguen abiertos como deuda menor, tal cual la
  re-revisión anterior (deuda documentada; ninguno rompe arranque, GPL, musl
  ni RAM).

### Validación de esta re-revisión

- `git show 78cf761` / `9a3dea2`, lectura de los scripts afectados y de
  `modprobe-ta`.
- Extracción y listado solo lectura de `iso-ci3` (`xorriso` + `unsquashfs -ll`)
  y lectura de `qemu3/serial.log`. Sin QEMU ni builds.

### Veredicto

**APPROVED-WITH-NITS.** B4 queda cerrado en el camino real de build y en el
artefacto del CI; no hay issues de GPL, musl, arranque/panic ni RAM grave. Los
NITs restantes (N4–N6, N8–N10 y el caso `--root-dir`/`--root`) son deuda menor
y no bloquean el merge.

Review-Status: APPROVED-WITH-NITS
