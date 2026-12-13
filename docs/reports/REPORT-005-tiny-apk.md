<!-- SPDX-License-Identifier: GPL-3.0-or-later -->
# REPORT-005 — `tiny-apk`: implementación de producción (Dominio B)

- **Rama:** `feat/tiny-apk`
- **Worktree:** `/home/usb/tinyalpine-worktrees/feat-tiny-apk`
- **Base:** `main` @ `b0d43fd`
- **Dominio:** B (`core-rs`)
- **Rol:** builder (`Agent-Role: builder`, `Agent-Model: deepseek`)
- **Estado:** código de producción escrito y validado estáticamente. **NO compilado**:
  el host no tiene `rustc`, `cargo`, target musl, `mksquashfs` ni `apk`.

---

## 1. Resumen ejecutivo

Se implementa el lado de producción de `tiny-apk` bajo `core-rs/src/apk/`:

| Archivo | Contenido |
|---|---|
| `core-rs/src/apk/mod.rs` | Módulo raíz y reexports. |
| `core-rs/src/apk/version.rs` | Puerto fiel de `apk-tools/src/version.c` + extensión `epoch:`. |
| `core-rs/src/apk/index.rs` | Parser `APKINDEX`/`.PKGINFO`, checksums, dependencias, `install_if`. |
| `core-rs/src/apk/container.rs` | Contenedor `.apk`/`APKINDEX.tar.gz`: gzip por miembros, tar, CRC, RSA/SHA-1, `datahash`. |
| `core-rs/src/apk/resolver.rs` | Resolución de grafo con prioridades, proveedores, conflictos e `install_if`. |
| `core-rs/src/apk/layer.rs` | Staging en disco, `mksquashfs` zstd, plan OverlayFS. |
| `core-rs/src/apk/mutable.rs` | Tabla de rutas mutables y clasificación. |
| `core-rs/src/bin/tiny-apk.rs` | CLI: `update`, `index`, `add`, `upgrade`, `del`. |

Todos los archivos nuevos llevan `SPDX-License-Identifier: GPL-3.0-or-later`.

No se modificó `core-rs/Cargo.toml`, `core-rs/src/bin/init.rs` ni
`tiny-persist.rs` (propiedad de otras ramas). El bloque de manifiesto necesario
está en §7.

---

## 2. Fidelidad con `apk-tools`

### 2.1 Versiones (`version.rs`)

Puerto directo del tokenizador y comparador de `apk-tools master`
(`src/version.c`, GPL-3.0-or-later):

- Tokens y orden: `INITIAL_DIGIT < DIGIT < LETTER < SUFFIX < SUFFIX_NO <
  COMMIT_HASH < REVISION_NO < END < INVALID`.
- Sufijos: `alpha < beta < pre < rc < (release) < cvs < svn < git < hg < p`.
- `~hash` hexadecimal, `-rN`, comparación de dígitos con cero inicial por
  cadena (regla Gentoo/Alpine).
- Los sufijos de pre-release (`_alpha`..`_rc`) ordenan antes del release; los
  de post-release (`_cvs`..`_p`) después.
- Coincidencia difusa (`~`): el requisito puede ser prefijo.

**Extensión TinyAlpine:** prefijo `epoch:` (`N:version`) comparado antes del
cuerpo. Es inerte para los repos v3.25 auditados, que no emiten epochs.

**Hallazgo de fidelidad:** `apk` considera `1.0.0 < 1.0.0-r0` (el token `END`
ordena después de `REVISION_NO`). Se ajustó el test para reflejar el
comportamiento real, no una intuición.

### 2.2 Checksums (`index.rs`)

Codificación de `apk blob.c`:

| Prefijo | Codificación | Algoritmo |
|---|---|---|
| `Q1` | base64 | SHA-1 (20 B) |
| `Q2` | base64 | SHA-256 (32 B) |
| `X1` | hex | SHA-1 (20 B) |
| `X2` | hex | SHA-256 (32 B) |

El marcador de longitud (`1`/`2`) es obligatorio y se valida contra el número
de bytes decodificados; no se ignora (NIT del revisor previo).

- `C:` = `sha1(miembro de control **comprimido**)`.
- `Z:` = `sha1(contenido del fichero)`.
- `.PKGINFO datahash` = `sha256(miembro de datos **comprimido**)`.

### 2.3 `APKINDEX` y `.PKGINFO`

Campos soportados: `C P V A S I T U L o m t c k D p i`. Campos desconocidos se
preservan en `IndexEntry::extra` en vez de descartarse. El parser tolera CRLF y
registros separados por línea en blanco.

`install_if` se modela como **conjunción de todos los tokens** del campo `i:`
(sin heurística de “trigger + condiciones”). Ejemplos reales verificados:
`i:docs 7zip=26.06-r0`, `i:cmd:muon=0.7.1-r1 abuild`.

### 2.4 Contenedor (`container.rs`)

- `.apk` = 3 miembros gzip: firma, control, datos.
- `APKINDEX.tar.gz` = 2 miembros: firma, datos.
- Se valida `CRC32` e `ISIZE` de cada miembro gzip al separarlo.
- Firma RSA PKCS#1 v1.5 + SHA-1 sobre los bytes **comprimidos** del control
  (`.apk`) o del miembro de datos (índice).
- El miembro de datos **no se descomprime en RAM**: se copia en streaming a un
  fichero temporal en disco y se recorre con un parser tar por posiciones.
- Tar: `ustar` + `prefix`, GNU `L`/`K`, PAX `x` (`path`, `linkpath`, `size`,
  `mode`, `uid`, `gid`).
- Extracción endurecida: `safe_join` rechaza `..`/absolutos; `parents_are_safe`
  rechaza symlinks intermedios; se eliminan symlinks/dirs previos antes de
  escribir; nodos especiales (`3`,`4`,`6`) se omiten y se reportan.
- Se aplican modo/uid/gid con `std::os::unix` (el `chown` de fichero es *best
  effort*: falla sin privilegios y no aborta).

---

## 3. Resolver (`resolver.rs`)

- Índices por nombre y por proveedor (`so:`, `cmd:`, `pc:`, rutas).
- Preferencia de candidato: **prioridad de repositorio → `k:` prioridad de
  proveedor → versión**. Los repositorios se numeran por orden de aparición
  (el primero gana).
- Conflictos: `!pkg` en world, en `D:`, o derivados de paquetes seleccionados.
  La detección usa coincidencia **positiva** contra el conjunto ya elegido
  (ignorando el flag `!`), de modo que el conflicto se detecta aunque el
  paquete vetado se haya seleccionado antes que el que lo prohíbe.
- DFS con backtracking acotado (`MAX_STEPS = 250_000`) y fixpoint de
  `install_if` acotado (`MAX_INSTALL_IF_ROUNDS = 16`).
- Salida en orden topológico (dependencias antes que dependientes).
- Política `StableOnly` filtra `edge`/`testing`; `AllowEdge` los permite.

Un test detecta y corrige un sesgo importante: los candidatos deben probarse de
**mayor a menor** prioridad/versión; de lo contrario se elegiría la peor versión.

---

## 4. Capas y rutas mutables (`layer.rs`, `mutable.rs`)

- `ensure_disk_staging` prohíbe `/tmp`, `/run`, `/dev/shm`, `/proc`, `/sys`
  salvo override explícito `TINYAPK_ALLOW_VOLATILE_STAGING=1`.
- `mksquashfs <staging> <imagen> -comp zstd -noappend -all-root -no-progress
  -quiet`.
- Overlay: `lowerdir` en orden de **mayor a menor** prioridad
  (`app : common : base`); `upperdir` persistente o volátil; `workdir` en el
  mismo sistema de ficheros que `upperdir`.
- `mutable.rs` clasifica con el prefijo más largo:
  `ReadOnly`, `Persistent`, `Volatile`, `Ephemeral`, `KernelMount`.
  Incluye `/etc/apk`, `/var/lib/docker`, `/run/docker.sock`, `/lib/apk/db`, etc.

---

## 5. CLI (`core-rs/src/bin/tiny-apk.rs`)

Autocontenida mediante `#[path = "../apk/mod.rs"] mod apk;`, por lo que no
depende del nombre del crate librería.

```text
tiny-apk update  [--root DIR] [--repo URL]... [--cache DIR] [--keys DIR] [--arch A]
tiny-apk index   <APKINDEX.tar.gz> [--verify] [--keys DIR] [--json] [--filter NOMBRE]
tiny-apk add     [--root DIR] [--repo URL]... [--cache DIR] [--keys DIR] [--arch A]
                 [--stage DIR] [--image PATH] [--name NOMBRE] [--allow-edge]
                 [--allow-unsigned] [PAQUETE]...
tiny-apk upgrade [mismas opciones que add; usa world]
tiny-apk del     [--root DIR] [--cache DIR] PAQUETE...
```

- Descarga con `curl` y fallback a `wget` (sin enlazar cliente HTTP).
- `update` guarda índices en `<cache>/<tag>/APKINDEX.tar.gz`, verifica firma y
  cuenta paquetes.
- `add` resuelve, descarga, verifica firma/`datahash`, comprueba que el
  checksum del control (`C:` del índice) coincide, extrae a staging de disco y
  construye la imagen; actualiza `/etc/apk/world`.
- `del` quita del `world`; recuerda que las capas son inmutables y deben
  reconstruirse.
- `index` imprime TSV o JSON (escapado a mano, sin `serde`).

---

## 6. Esquema de datos principal

```rust
pub struct IndexEntry {
    pub checksum: Checksum,          // C: Q1 + base64(sha1(control comprimido))
    pub name: String,                // P:
    pub version: AlpineVersion,      // V:
    pub arch: String,                // A:
    pub size: u64,                   // S: bytes del .apk
    pub installed_size: u64,         // I:
    pub description: String,         // T:
    pub url: String,                 // U:
    pub license: String,             // L:
    pub origin: String,              // o:
    pub maintainer: String,          // m:
    pub build_time: i64,             // t:
    pub commit: String,              // c:
    pub provider_priority: Option<u32>, // k:
    pub depends: Vec<Dependency>,    // D:
    pub provides: Vec<Provides>,     // p:
    pub install_if: Vec<InstallIf>,  // i: (conjunción)
    pub extra: BTreeMap<char, String>,
}
```

`Dependency` incluye `conflict` (`!`), `DepOp` (`= > >= < <= ~`) y nombres con
namespace (`DepName::{Package,Soname,Command,PkgConfig,Path}`).

---

## 7. Integración pendiente (la aplica el Orquestador)

`core-rs/Cargo.toml` es propiedad de `feat/core-rust-init`; **no se editó**.
Para compilar este dominio hay que añadir:

```toml
# core-rs/Cargo.toml
[dependencies]
flate2 = { version = "1", default-features = false, features = ["rust_backend"] }
sha1   = { version = "0.10", features = ["oid"] }
sha2   = { version = "0.10", features = ["oid"] }
rsa    = { version = "0.9", default-features = false, features = ["std", "pem"] }

[[bin]]
name = "tiny-apk"
path = "src/bin/tiny-apk.rs"
```

Y en `core-rs/src/lib.rs` (si se prefiere la librería en vez de `#[path]`):

```rust
pub mod apk;
```

Notas:

- `sha1`/`sha2` necesitan `features = ["oid"]` para que `Sha1`/`Sha256`
  implementen `AssociatedOid`, requisito de `Pkcs1v15Sign::new::<D>()`.
- `rsa` necesita `pem` para `from_public_key_pem`/`from_pkcs1_pem`.
- **Licencias:** `flate2`, `sha1`, `sha2` y `rsa` son duales `MIT OR
  Apache-2.0`. TinyAlpine toma la opción **MIT**, que es compatible con
  GPL-3.0-or-later (Apache-2.0 por sí sola no lo sería). No se añade ninguna
  dependencia GPL-incompatible.
- No se usan `tar`, `base64` ni `reqwest`: tar/base64 son propios y la
  descarga delega en `curl`/`wget`.
- Build previsto (no ejecutado aquí):

```bash
RUSTFLAGS="-C target-feature=+crt-static -C opt-level=z -C lto=yes -C strip=symbols" \
  cargo build --release --target x86_64-unknown-linux-musl --bin tiny-apk
```

---

## 8. Validación realizada (sin toolchain Rust)

1. **Espejo en Python** (`/tmp/opencode/sprint1-tiny-apk/verify.py`,
   GPL-3.0-or-later, no versionado) que replica el tokenizador/comparador de
   `version.c`, el parser de `APKINDEX`, la separación de miembros gzip y los
   checksums. Resultado:

   ```text
   OK: versiones, APKINDEX, checksums y firmas verificados contra artefactos reales
   ```

   Cubre 31 casos de versión (incluidos sufijos, `~hash`, `-rN`, ceros
   iniciales, epoch y fuzzy), 6 100+ registros de `APKINDEX main x86_64`,
   operadores de dependencia, conflictos, `provides` e `install_if`.

2. **Checksums reales** del paquete `zlib-1.4-r0.apk`:
   - `C:` = `Q1qDG2JUDatFRrLWszVx3sU+o38Qo=` (SHA-1 del control comprimido).
   - `datahash` = `770e5eadd4759c3a26aa8e5f55aa45084f435ce02ea3fbe7e3dbebb343c45533`
     (SHA-256 del miembro de datos comprimido).
   - El `.PKGINFO` real usa exactamente las claves que parsea `PkgInfo`.

3. **Firma RSA real** (`alpine-devel@lists.alpinelinux.org-6165ee59.rsa.pub`,
   4096 bits) sobre el control comprimido:

   ```text
   $ openssl dgst -sha1 -verify pub.pem -signature sig.bin ctrl_compressed.bin
   Verified OK
   ```

4. **Estructura real**: `.apk` con 3 miembros y `APKINDEX.tar.gz` con 2;
   `alpine-baselayout` con `.pre-install`, `.pre-upgrade`, `.post-upgrade`,
   `.post-install`; nombres exactos `.PKGINFO`/`.SIGN.RSA.*` (sin `./`).

Limitación: esto valida **algoritmos y formato**, no la compilación Rust.

---

## 9. Tests incluidos (`#[cfg(test)]`)

- `version.rs`: numéricos, revisión, letras, todos los sufijos, `~hash`,
  epoch, fuzzy, cero inicial, entradas inválidas.
- `index.rs`: registro real de `zlib`, validación del marcador `Q1/Q2/Q3`,
  hex `X1`, namespaces, operadores, `install_if` como conjunción, multi-registro,
  campos desconocidos.
- `container.rs`: gzip concatenado, CRC corrupto, `.PKGINFO` real,
  baselayout, tar en memoria, `safe_join` contra traversal, BD `installed`.
- `resolver.rs`: proveedores, prioridad de repo, prioridad de proveedor,
  conflictos (en ambos órdenes), fixpoint `install_if`, versión ausente, filtro
  `edge`.
- `layer.rs`: orden de `lowerdir`, upper persistente, argv de `mksquashfs`,
  rechazo de staging volátil, montaje `loop,ro`.
- `mutable.rs`: persistente/efímero, solo lectura, prefijo más largo, frontera
  de path, mapeo clase→política.

---

## 10. Limitaciones y riesgos

1. **Sin compilación**: no hay `rustc`/`cargo`/target musl en el host. Los tests
   no se ejecutaron; la validación es estática + espejo Python.
2. **`chown` de fichero** (`std::os::unix::fs::chown`) requiere Rust ≥ 1.73;
   fijar MSRV en el manifiesto si el orquestador usa una toolchain anterior.
3. **Separación de miembros gzip** carga el `.apk` completo en RAM para localizar
   fronteras. El tar de datos nunca se materializa; aun así, un `.apk` grande
   (p. ej. toolchains de 100+ MB) consume su tamaño comprimido en RAM. Mejora
   futura: splitter streaming.
4. **Sin cliente HTTP**: depende de `curl` o `wget` en el sistema. Aceptable en
   Alpine/busybox; documentado.
5. **`mksquashfs` es externo** (host de build). El binario no lo incluye.
6. **Scripts de paquete** se parsean y conservan, pero **no se ejecutan**; su
   ejecución contra el `upper` del overlay es una tarea del instalador/orquestador.
7. **apk v3 / ADB**: el código asume `.apk` v2 (v3.25 aún lo sirve). Un cambio a
   ADB requerirá un lector nuevo.
8. **OverlayFS**: requiere `CAP_SYS_ADMIN` + loop; whiteouts al “desinstalar” en
   caliente no se implementan (se reconstruye la capa offline).
9. **Resolución acotada**: grafos patológicos pueden devolver
   `TooComplex` en vez de agotar memoria; es intencional para el presupuesto de
   2 GB.
10. **Firmas SHA-1**: estándar de apk v2, criptográficamente débil, pero se
    verifica por compatibilidad. No se aceptan paquetes sin firma salvo
    `--allow-unsigned`.

---

## 11. Criterios de cierre

- [x] Parser `APKINDEX`/`.PKGINFO` con campos reales y checksums validados.
- [x] Comparación de versiones fiel a `version.c` (+ epoch).
- [x] Contenedor `.apk` v2: 3 miembros, CRC, firma RSA/SHA-1, `datahash`.
- [x] Resolver con proveedores, conflictos, prioridades e `install_if`.
- [x] Staging en disco + `mksquashfs -comp zstd` + plan OverlayFS.
- [x] Tabla de rutas mutables reutilizable.
- [x] CLI `update/index/add/upgrade/del`.
- [x] Tests unitarios en todos los módulos.
- [x] `REPORT-005` con bloque de manifiesto e instrucciones de integración.
- [ ] Compilación musl y `cargo test` (pendiente de host con toolchain).

---

## 12. Referencias

- `apk-tools/src/version.c` (master), `src/blob.c`, `src/package.c` — GPL-3.0-or-later.
- `docs/reports/REPORT-002-alpine-apk-bridge.md` — formato verificado y riesgos.
- `core-rs/tiny-apk/DESIGN.md` — arquitectura y pipeline.
- Artefactos reales en `/tmp/opencode/alpine-audit` (no versionados).
