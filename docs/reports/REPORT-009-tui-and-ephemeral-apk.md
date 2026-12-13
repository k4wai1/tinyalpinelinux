<!-- SPDX-License-Identifier: GPL-3.0-or-later -->
# REPORT-009 — TUI unificada y modos de ciclo de vida de paquetes

- **Rama:** `feat/sprint3-tui-apk-modes`
- **Dominio:** B (`core-rs/`)
- **Rol:** builder (`Agent-Role: builder`, `Agent-Model: deepseek`)
- **Fecha:** 2026-12-13
- **Base:** `main` @ `e832c3b`
- **Estado:** implementado y validado con toolchain local `rustc 1.85.0`
  (`x86_64-unknown-linux-musl`). Tests y builds estáticos reales ejecutados en
  este host. Sin instalaciones en el host.
- **Licencia:** GPL-3.0-or-later (`SPDX-License-Identifier: GPL-3.0-or-later`
  en todos los ficheros nuevos).

---

## 1. Resumen ejecutivo

Sprint 3 convierte las tres herramientas de `core-rs` en binarios **TUI + CLI**
con el mismo contrato, añade cuatro **modos de ciclo de vida** a `tiny-apk` y
dos binarios nuevos, `tiny-net` y `tiny-sys`:

| Binario        | Cambio principal |
|----------------|------------------|
| `tiny-persist` | Política configurable (`/etc/tinyalpine/persist.conf`), subcomandos `list/add/remove/save/restore/tui`, autocompletado y previsualización de tamaño. |
| `tiny-apk`     | Modos `onboot`/`ondemand`/`ephemeral`/`offline`, contador de referencias de montajes, búsqueda difusa y TUI. |
| `tiny-net`     | **Nuevo**: escaneo/conexión/estado/desconexión Wi-Fi sobre `iw`/`wpa_supplicant`/`wpa_cli`/`ip`/`udhcpc`. |
| `tiny-sys`     | **Nuevo**: apagado/reinicio con persistencia previa, estado de ZRAM y control de `rc-service`/Docker. |

Se corrige además el NIT **M-1** de `REVIEW-feat-sprint2-hardening.md`:
`etc/ld.so.preload` queda bloqueado de forma incondicional (backup, restore,
configuración y manifiestos).

Todo se valida con `cargo test` sobre musl y builds `--release` que producen
ELF estáticos sin `NEEDED`, ver §8.

---

## 2. Contrato TUI + CLI

Las tres herramientas siguen el mismo patrón:

- **CLI** es la interfaz primaria y completa: cada operación del TUI tiene su
  subcomando equivalente, por lo que todo es automatizable y auditable.
- **TUI** es una capa fina sobre la CLI: lee líneas de `stdin`, imprime
  candidatos numerados y reutiliza exactamente las mismas funciones
  (`backup`, `restore`, `add_path`, `cmd_scan`, `cmd_power`, …). No hay estado
  duplicado ni dos rutas de código divergentes.
- **Sin raw-mode ni dependencias**: entrada/salida por líneas, sin `crossterm`,
  `termion` ni `ncurses`. El binario sigue siendo pequeño y estático.
- Toda acción destructiva o de energía exige confirmación explícita
  (`save` interactivo, `--yes` para apagar/reiniciar).
- `--dry-run` imprime los comandos (`mount`, `wpa_supplicant`, `poweroff`, …)
  sin ejecutarlos; es la ruta que usan los tests para no tocar hardware.

---

## 3. `tiny-persist`: política configurable y TUI

### 3.1 Modelo de política

Se añade `PersistConfig { include, exclude }`, cargado de
`/etc/tinyalpine/persist.conf` (override con `--config` o
`TINYALPINE_PERSIST_CONFIG`). Formato:

```text
# include/exclude <ruta relativa o absoluta>
include opt/app
include var/lib/extra
exclude var/log
```

Conjunto efectivo:

```text
roots = MUTABLE_PATHS ∪ include \ exclude
```

- `include`/`exclude` se validan con `normalize_rel_path` (sin `..`, sin
  rutas absolutas tras normalizar, sin caracteres de control) y **no pueden**
  promover raíces protegidas (`PROTECTED_ROOTS`: `/usr`, `/bin`, `/lib`, …).
- `exclude` se aplica tanto al backup como al restore y a la validación del
  manifiesto, de modo que un manifiesto manipulado no puede reinstalar rutas
  excluidas.
- `PersistConfig::save` escribe de forma atómica (`tmp` + `rename`).

### 3.2 Subcomandos

| Comando | Efecto |
|---|---|
| `tiny-persist list` | Tabla por raíz: ficheros, dirs, symlinks, bytes y estado (`ok`/`missing`), más totales. |
| `tiny-persist add <ruta>` | Añade `include` (rechaza protegidas y excluidas), muestra tamaño y persiste la config. |
| `tiny-persist remove <ruta>` | Quita `include` o añade `exclude` si la ruta pertenece al dominio mutable. |
| `tiny-persist save <destino>` (`backup`) | Backup atómico con generaciones y manifiesto verificado. |
| `tiny-persist restore <destino>` | Restore verificado del `CURRENT`. |
| `tiny-persist tui [destino]` | Bucle interactivo: listar/añadir/quitar/guardar. |

El TUI:

1. Pide la ruta y muestra candidatos numerados (`complete_paths`) mientras se
   escribe, incluyendo `/` final para directorios.
2. Tras `add`, calcula y muestra **tamaño y número de entradas antes** de
   guardar la configuración.
3. Antes de `save`, imprime la tabla completa y el total a persistir, y pide
   confirmación `[s/N]`.

---

## 4. Corrección M-1: `etc/ld.so.preload`

`etc` es mutable, por lo que sin una regla explícita un backup podría capturar
`etc/ld.so.preload` y un restore podría reintroducir una lista de precarga de
ELF en un arranque de confianza. Ahora:

- `EXCLUDED_PATHS` incluye `etc/ld.so.preload`.
- `should_persist` / `validate_mutable_rel` lo rechazan siempre.
- `add_path` lo rechaza aunque el usuario lo pida.
- `parse_manifest` rechaza un manifiesto que lo contenga (fail-closed).
- `PersistConfig` no puede re-incluirlo (se comprueba `is_excluded`).

Cubierto por el test `ld_so_preload_is_always_blocked`.

---

## 5. `tiny-apk`: modos de ciclo de vida

### 5.1 Tabla de modos

| Modo | Red | Montaje | Desmontaje |
|------|-----|---------|------------|
| `onboot` | sí | disponible desde el arranque | nunca automático |
| `ondemand` | sí | al primer uso | al liberar explícitamente |
| `ephemeral` | sí | al usar | automático al llegar a 0 referencias |
| `offline` | **no** | no aplica (política de resolución) | — |

`LifecycleMode::parse` acepta `onboot`/`on-boot`/`boot`,
`ondemand`/`on-demand`/`demand`, `ephemeral`/`eph` y `offline`
(case-insensitive). `offline` es una política de resolución, no de montaje:
`EphemeralSession::run` la rechaza y `tiny-apk offline`/`--offline` prohíben
toda operación de red.

### 5.2 Contador de referencias

`MountRefs` es un `BTreeMap<String, usize>` claveado por *mount point*:

- `acquire(key)` incrementa y devuelve el nuevo contador.
- `release(key)` decrementa; al llegar a 0 elimina la entrada. Liberar una
  clave desconocida devuelve 0 y **no** hace underflow (un proceso caído no
  puede corromper el contador).
- `is_mounted`, `refs` y `mounted()` exponen el estado.

`EphemeralSession::run`:

1. Si `key` no está montada, `MountOps::mount` (una sola vez por montaje).
2. `acquire`.
3. `MountOps::run` (la orden del paquete).
4. `ephemeral`: `release`; si llega a 0, `MountOps::unmount`. Si la orden falló
   se propaga el error **pero el montaje se libera igualmente** (fail-safe).
5. `ondemand`/`onboot`: **no** se libera; el montaje permanece y `release`
   explícito lo retira.

`MountOps` permite inyectar un fake en tests, de modo que la semántica de
refcount se prueba sin root ni loop devices.

### 5.3 Comandos

| Comando | Efecto |
|---|---|
| `tiny-apk search <consulta>` | Búsqueda difusa sobre los índices cacheados (top 20). |
| `tiny-apk mode set <modo> PKG...` | Asigna modo en `/var/lib/tinyapk/modes`. |
| `tiny-apk mode list` / `mode remove PKG` | Lista / elimina asignaciones. |
| `tiny-apk onboot [PKG...]` | Lista o marca paquetes `onboot`. |
| `tiny-apk ondemand PKG [--image] [--mount] [--state] [--dry-run] [-- CMD...]` | Monta y ejecuta sin desmontar. |
| `tiny-apk ephemeral PKG [...]` | Monta, ejecuta y desmonta al salir. |
| `tiny-apk offline [opciones de add] PKG...` | `add` sin red; falla si falta índice o `.apk`. |
| `tiny-apk tui` | Búsqueda difusa + asignación de modo. |

El fichero de modos (`ModeTable`) es texto plano ordenado
(`<modo> <paquete>`), con validación de nombres (sin `/`, `\` ni controles),
parseo tolerante al orden inverso y guardado atómico.

### 5.4 `offline`: fail-closed

- `update` se rechaza (`no se actualizan índices`).
- `load_repo_index_at` falla con mensaje específico si falta el índice local.
- `add` falla si un `.apk` no está ya en la caché; nunca descarga.
- La verificación de firma se mantiene activa (misma política
  `require_signature`; `--allow-unsigned` sigue siendo explícito).

---

## 6. `tiny-net`

Envuelve herramientas del sistema, sin enlazar stack inalámbrico:

| Subcomando | Comandos |
|---|---|
| `scan` | `iw dev <if> scan` (parser de `BSS`/`SSID`/`signal`/`freq`/`RSN`/`WPA`) |
| `connect <ssid> [--password P]` | escribe config WPA, `ip link set <if> up`, `wpa_supplicant -B`, `udhcpc` |
| `status` | `iw dev <if> link` |
| `disconnect` | `wpa_cli -i <if> disconnect` |
| `tui` | menú 1–4 sobre los anteriores |

Seguridad: el nombre de interfaz se valida (alfanumérico, `-_.`, ≤32), los
valores de `ssid`/`psk` se escapan para el fichero de `wpa_supplicant`, y la
configuración se escribe en `/run/tiny-net` (tmpfs) solo si no es `--dry-run`.
Los tests cubren el parser con salida real de `iw`, el escapado y la
construcción de `argv`.

---

## 7. `tiny-sys`

| Subcomando | Efecto |
|---|---|
| `zram` | Lee `/sys/block/zram0/{disksize,mem_used_total,comp_algorithm,mm_stat}` y muestra tamaño, uso y ratio. |
| `service <nombre> <acción>` | `rc-service <nombre> <start|stop|restart|status|reload>` (acción y nombre validados). |
| `docker <acción>` | alias de `service docker`. |
| `shutdown` / `reboot` | Ejecuta **primero** `tiny-persist save <destino>`; si falla, aborta. |
| `tui` | menú de las operaciones anteriores. |

Reglas de seguridad:

- `shutdown`/`reboot` reales exigen `--yes`; sin él solo imprimen el plan y
  devuelven error.
- `--dry-run` **solo** imprime comandos (`tiny-persist save …`, `poweroff` /
  `reboot`); nunca se invoca energía real desde tests ni desde el TUI sin
  `--yes`.
- El orden persistencia → energía es explícito en `cmd_power` y está cubierto
  por `persist_runs_before_power`.
- `TINYALPINE_PERSIST_DEST` y `TINY_SYS_PERSIST_BIN` permiten redirigir el
  destino y el binario de persistencia sin recompilar.

---

## 8. Validación real

### 8.1 Entorno

| Elemento | Valor |
|---|---|
| Toolchain | `rustc 1.85.0` local en `/home/usb/.cache/tinyalpine-rust/prefix-gnu` |
| Target | `x86_64-unknown-linux-musl` |
| `CARGO_BUILD_JOBS` | `1` (host ~1.70 GiB RAM) |
| Crate registry | `CARGO_HOME=/home/usb/.cache/tinyalpine-rust/cargo` |
| Artefactos | `CARGO_TARGET_DIR=/home/usb/.cache/tinyalpine-rust/target-s3` |

Para tests se usa `RUSTFLAGS='-C target-feature=+crt-static'` (el
`lto=yes` de `.cargo/config.toml` es incompatible con `embed-bitcode=no` en
perfil dev); para `--release` se deja actuar la configuración (`lto=yes`).

### 8.2 Tests (`cargo test --target x86_64-unknown-linux-musl`)

| Binario | Tests | Resultado |
|---|---:|---|
| `init` | 8 | ok |
| `tiny-apk` | 66 | ok |
| `tiny-persist` | 14 | ok |
| `tiny-net` | 6 | ok |
| `tiny-sys` | 5 | ok |
| **Total** | **99** | **99 passed, 0 failed** |

Cobertura relevante:

- `ld_so_preload_is_always_blocked`, `manifest_rejects_paths_outside_mutable_domain`.
- `config_roundtrip_and_policy`, `add_and_remove_update_effective_set`,
  `completion_matches_prefix`, `command_parsing_roundtrip`,
  `config_flag_is_extracted`.
- `parses_every_mode`, `mode_table_roundtrip`, `mode_table_rejects_bad_input`,
  `mount_refs_count_users`, `ephemeral_mounts_once_and_unmounts_at_zero`,
  `ondemand_keeps_mount_until_released`, `offline_is_not_a_mount_mode`,
  `failed_run_still_releases_ephemeral_mount`, `argv_builders_are_read_only_loop`.
- OR/`><` y versiones existentes (`apk::version`, `apk::index`) siguen verdes.
- `offline_flag_parses_and_defaults_off`, `lifecycle_args_parse_dry_run_and_command`.
- `scan_parser_reads_real_output`, `wpa_config_escapes_values`,
  `cli_parses_safety_flags`, `persist_runs_before_power`, `zram_status_parses_sysfs`.

### 8.3 Binarios `--release`

Medido con `stat`, `file` y `readelf -d` sobre
`target-s3/x86_64-unknown-linux-musl/release/`:

| Binario | Bytes | KiB (aprox.) | `file` | `NEEDED` |
|---|---:|---:|---|---:|
| `init` | 461,040 | 450 | `static-pie linked`, stripped | **0** |
| `tiny-apk` | 878,808 | 858 | `static-pie linked`, stripped | **0** |
| `tiny-persist` | 530,640 | 518 | `static-pie linked`, stripped | **0** |
| `tiny-net` | 526,552 | 514 | `static-pie linked`, stripped | **0** |
| `tiny-sys` | 510,168 | 498 | `static-pie linked`, stripped | **0** |

Todos son `ELF 64-bit LSB pie executable, x86-64`, `static-pie linked`,
`stripped`, sin ninguna entrada `NEEDED` (`readelf -d`), por tanto sin
dependencia de glibc/GTK/Qt/systemd. `tiny-net` y `tiny-sys` quedan muy por
debajo del límite de 2 MB.

---

## 9. Limitaciones honestas

- **TUI de líneas, no de pantalla completa.** No hay raw-mode ni redibujado;
  es deliberado para evitar dependencias y mantener el binario mínimo. Un TUI
  de pantalla completa queda como mejora futura.
- **`ondemand`/`onboot` y persistencia entre procesos.** El contador de
  referencias vive en memoria del proceso. El CLI de un solo uso monta y deja
  montado (`ondemand`) o registra el modo (`onboot`); no hay demonio que
  supervise montajes entre ejecuciones. La liberación explícita está expuesta
  en la API (`EphemeralSession::release`) y documentada.
- **Montajes reales no probados en este host.** `ephemeral`/`ondemand` reales
  requieren root, `mount`/`umount` y una imagen SquashFS; los tests usan
  `MountOps` falso y el CLI expone `--dry-run`. No se ejecutó `mount` real.
- **`tiny-net` no se probó con hardware Wi-Fi.** El parser se validó con salida
  de `iw` sintética/realista y los `argv` con `--dry-run`; no hay tarjeta en el
  host. `wpa_supplicant`/`udhcpc` deben existir en la imagen final.
- **`tiny-sys` nunca apagó ni reinició el host.** Toda la ruta de energía se
  validó con `--dry-run`, `--help` y tests de plan; `poweroff`/`reboot` reales
  no se invocaron.
- **`ModeTable` y `PersistConfig`** se guardan con `rename` atómico pero sin
  `fsync` del directorio; suficiente para el caso de uso, no para tolerancia a
  cortes de energía extremos.
- **Tests en musl local**, no dentro de `alpine:3.22`; el toolchain enlaza
  contra musl estático, que es el criterio relevante. La ejecución en
  contenedor queda como verificación adicional opcional.

---

## 10. Ficheros y commits

Nuevos:

- `core-rs/src/apk/modes.rs` — modos, `ModeTable`, `MountRefs`,
  `EphemeralSession`.
- `core-rs/src/apk/search.rs` — puntuación difusa y ranking.
- `core-rs/src/bin/tiny-net.rs`, `core-rs/src/bin/tiny-sys.rs`.
- `core-rs/.gitignore`, `core-rs/Cargo.lock`.

Modificados:

- `core-rs/src/bin/tiny-persist.rs`, `core-rs/src/bin/tiny-apk.rs`,
  `core-rs/src/apk/mod.rs`, `core-rs/Cargo.toml`.

Commits atómicos con trailers `Agent-Role: builder`, `Agent-Model: deepseek`,
`Review-Status: PENDING` (ver `git log` de la rama).
