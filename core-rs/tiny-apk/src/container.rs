// SPDX-License-Identifier: GPL-3.0-or-later
//! Contenedor `.apk` v2 y verificación.
//!
//! # Layout verificado (zlib-1.4-r0.apk, alpine-baselayout-3.8.0-r0.apk)
//!
//! Un `.apk` es la **concatenación de 3 miembros gzip** independientes:
//!
//! 1. **firma**  — tar con un único `.SIGN.RSA.<keyname>` (RSA-4096 = 512 B).
//!    La firma es `RSA PKCS#1 v1.5` + `SHA-1` sobre los **bytes comprimidos**
//!    del miembro de control (stream 2). Verificado con `openssl dgst -sha1`.
//! 2. **control** — tar con `.PKGINFO` + scripts opcionales
//!    (`.pre-install`, `.post-install`, `.pre-upgrade`, `.post-upgrade`,
//!    `.trigger`). La firma del punto 1 cubre este stream.
//! 3. **datos**  — tar con el árbol de ficheros. Su integridad se comprueba con
//!    `datahash = SHA-256` sobre los **bytes comprimidos** de este miembro.
//!
//! `APKINDEX.tar.gz` sigue el mismo esquema pero con **2 miembros**: firma +
//! datos (`DESCRIPTION`, `APKINDEX`).

use crate::index::{Checksum, Dependency, Provides};
use crate::version::AlpineVersion;

/// Firma RSA de un `.apk`/`APKINDEX`.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ApkSignature {
    /// Nombre de la clave, p. ej. `alpine-devel@lists.alpinelinux.org-6165ee59`.
    pub key_name: String,
    /// Bytes de la firma (512 para RSA-4096).
    pub signature: Vec<u8>,
}

/// Scripts de instalación/actualización incluidos en el stream de control.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct Scripts {
    /// `.pre-install`
    pub pre_install: Option<Vec<u8>>,
    /// `.post-install`
    pub post_install: Option<Vec<u8>>,
    /// `.pre-upgrade`
    pub pre_upgrade: Option<Vec<u8>>,
    /// `.post-upgrade`
    pub post_upgrade: Option<Vec<u8>>,
    /// `.trigger` (se ejecuta cuando cambian las rutas del trigger de la BD).
    pub trigger: Option<Vec<u8>>,
}

/// Contenido de `.PKGINFO` (clave = valor).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct PkgInfo {
    /// `pkgname`
    pub pkgname: String,
    /// `pkgver`
    pub pkgver: AlpineVersion,
    /// `pkgdesc`
    pub pkgdesc: String,
    /// `url`
    pub url: String,
    /// `builddate`
    pub builddate: i64,
    /// `packager`
    pub packager: String,
    /// `size` (tamaño instalado)
    pub size: u64,
    /// `arch`
    pub arch: String,
    /// `origin`
    pub origin: String,
    /// `commit`
    pub commit: String,
    /// `maintainer`
    pub maintainer: String,
    /// `license`
    pub license: String,
    /// `provides`
    pub provides: Vec<Provides>,
    /// `depend`
    pub depend: Vec<Dependency>,
    /// `replaces`
    pub replaces: Vec<String>,
    /// `replaces_priority`
    pub replaces_priority: Option<u32>,
    /// `datahash` = SHA-256 de los bytes **comprimidos** del stream de datos.
    pub datahash: [u8; 32],
}

impl PkgInfo {
    /// Parsea el contenido de `.PKGINFO`.
    ///
    /// Devuelve `None` si falta `pkgname`, `pkgver` o `datahash`.
    pub fn parse(text: &str) -> Option<Self> {
        let mut pkgname = None;
        let mut pkgver = None;
        let mut pkgdesc = String::new();
        let mut url = String::new();
        let mut builddate = 0i64;
        let mut packager = String::new();
        let mut size = 0u64;
        let mut arch = String::new();
        let mut origin = String::new();
        let mut commit = String::new();
        let mut maintainer = String::new();
        let mut license = String::new();
        let mut provides = Vec::new();
        let mut depend = Vec::new();
        let mut replaces = Vec::new();
        let mut replaces_priority = None;
        let mut datahash = None;

        for line in text.lines() {
            let line = line.trim();
            if line.is_empty() || line.starts_with('#') {
                continue;
            }
            let Some((key, value)) = line.split_once('=') else {
                continue;
            };
            let key = key.trim();
            let value = value.trim();
            match key {
                "pkgname" => pkgname = Some(value.to_string()),
                "pkgver" => pkgver = Some(AlpineVersion::parse(value)),
                "pkgdesc" => pkgdesc = value.to_string(),
                "url" => url = value.to_string(),
                "builddate" => builddate = value.parse().unwrap_or(0),
                "packager" => packager = value.to_string(),
                "size" => size = value.parse().unwrap_or(0),
                "arch" => arch = value.to_string(),
                "origin" => origin = value.to_string(),
                "commit" => commit = value.to_string(),
                "maintainer" => maintainer = value.to_string(),
                "license" => license = value.to_string(),
                "provides" => provides.extend(Provides::parse(value)),
                "depend" => depend.extend(Dependency::parse(value)),
                "replaces" => replaces.push(value.to_string()),
                "replaces_priority" => replaces_priority = value.parse().ok(),
                "datahash" => datahash = parse_sha256_hex(value),
                _ => {}
            }
        }

        Some(Self {
            pkgname: pkgname?,
            pkgver: pkgver?,
            pkgdesc,
            url,
            builddate,
            packager,
            size,
            arch,
            origin,
            commit,
            maintainer,
            license,
            provides,
            depend,
            replaces,
            replaces_priority,
            datahash: datahash?,
        })
    }
}

/// Descriptor de un `.apk` ya separado en sus tres streams.
///
/// Guarda *rangos* (offsets en el fichero original) en lugar de los bytes
/// descomprimidos, para no cargar paquetes grandes en RAM (presupuesto 2 GB).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ApkContainer {
    /// Firma (stream 1).
    pub signature: ApkSignature,
    /// Metadatos del control (stream 2).
    pub control: ControlSection,
    /// Rango `[start, end)` del stream de datos **comprimido** dentro del `.apk`.
    pub data_range: (u64, u64),
}

/// Sección de control (stream 2): `.PKGINFO` + scripts.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ControlSection {
    /// `.PKGINFO`
    pub pkginfo: PkgInfo,
    /// Scripts opcionales.
    pub scripts: Scripts,
}

/// Divide un `.apk` v2 en sus tres miembros gzip.
///
/// Implementación pendiente: requiere un descompresor gzip *streaming*
/// (`flate2`) que exponga el offset de fin de cada miembro. Se deja como
/// contrato documentado; **no compilado** por falta de toolchain.
///
/// ```text
/// fn split_members(bytes: &[u8]) -> [Range<usize>; 3]
/// ```
pub fn split_apk_members(_bytes: &[u8]) -> [core::ops::Range<usize>; 3] {
    unimplemented!("requiere flate2: separar 3 miembros gzip; ver DESIGN.md §4")
}

/// Verifica la firma RSA-4096/SHA-1 de un `.apk` sobre el stream de control
/// **comprimido**, con la clave pública `key_name` de `/etc/apk/keys`.
///
/// Pendiente: requiere las crates `rsa` + `sha1` (o `ring`). No compilado.
pub fn verify_signature(_control_compressed: &[u8], _sig: &ApkSignature) -> bool {
    unimplemented!("requiere rsa+sha1; verificado externamente con openssl en la auditoría")
}

/// Verifica `datahash` contra los bytes **comprimidos** del stream de datos.
///
/// Contrato: `sha256(data_compressed) == pkginfo.datahash`.
pub fn verify_datahash(_data_compressed: &[u8], _expected: &[u8; 32]) -> bool {
    unimplemented!("requiere sha2; verificado externamente en la auditoría")
}

/// Entrada de la base de datos instalada (`/lib/apk/db/installed`).
///
/// Reutiliza los campos de [`crate::index::IndexEntry`] más los específicos de
/// la BD instalada: `q`, `r`, y el árbol de ficheros (`F`/`R`/`Z`/`a`/`M`).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct InstalledEntry {
    /// `C:`
    pub checksum: Checksum,
    /// `P:`
    pub name: String,
    /// `V:`
    pub version: AlpineVersion,
    /// `S:`
    pub size: u64,
    /// `I:`
    pub installed_size: u64,
    /// `q:` prioridad de replaces.
    pub replaces_priority: Option<u32>,
    /// `r:` paquetes reemplazados.
    pub replaces: Vec<String>,
    /// Ficheros instalados (aplanado de `F`/`R`/`Z`/`a`/`M`).
    pub files: Vec<InstalledFile>,
}

/// Un fichero/directorio dentro de [`InstalledEntry`].
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct InstalledFile {
    /// Ruta absoluta (unión de `F:` + `R:`).
    pub path: String,
    /// `true` si es directorio (`F:` sin `R:`).
    pub is_dir: bool,
    /// `Z:` checksum de fichero (sólo ficheros).
    pub checksum: Option<Checksum>,
    /// `a:`/`M:` metadatos `uid:gid:modo`.
    pub mode: Option<FileMode>,
}

/// Metadatos de modo de fichero/directorio de Alpine (`uid:gid:modo`).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct FileMode {
    /// UID.
    pub uid: u32,
    /// GID.
    pub gid: u32,
    /// Modo octal.
    pub mode: u32,
}

impl FileMode {
    /// Parsea `uid:gid:modo` (modo en octal).
    pub fn parse(s: &str) -> Option<Self> {
        let mut it = s.split(':');
        let uid = it.next()?.parse().ok()?;
        let gid = it.next()?.parse().ok()?;
        let mode = u32::from_str_radix(it.next()?.trim(), 8).ok()?;
        Some(Self { uid, gid, mode })
    }
}

fn parse_sha256_hex(s: &str) -> Option<[u8; 32]> {
    if s.len() != 64 {
        return None;
    }
    let mut out = [0u8; 32];
    for (i, chunk) in s.as_bytes().chunks(2).enumerate() {
        let hi = (chunk[0] as char).to_digit(16)?;
        let lo = (chunk[1] as char).to_digit(16)?;
        out[i] = ((hi << 4) | lo) as u8;
    }
    Some(out)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn parses_real_pkginfo() {
        let text = "# Generated by abuild 3.18.0_rc7-r1\n\
                    pkgname = zlib\n\
                    pkgver = 1.4-r0\n\
                    pkgdesc = A compression/decompression Library\n\
                    url = https://zlib.net/\n\
                    size = 108376\n\
                    arch = x86_64\n\
                    origin = zlib\n\
                    commit = b2950bb0ed4be3c96c018350a4d1848316bf211c\n\
                    maintainer = Natanael Copa <ncopa@alpinelinux.org>\n\
                    license = Zlib\n\
                    provides = so:libz.so.1=1.4\n\
                    depend = so:libc.musl-x86_64.so.1\n\
                    datahash = 770e5eadd4759c3a26aa8e5f55aa45084f435ce02ea3fbe7e3dbebb343c45533";
        let p = PkgInfo::parse(text).expect("pkginfo");
        assert_eq!(p.pkgname, "zlib");
        assert_eq!(p.pkgver.as_str(), "1.4-r0");
        assert_eq!(p.provides.len(), 1);
        assert_eq!(p.depend.len(), 1);
        assert_eq!(p.replaces_priority, None);
    }

    #[test]
    fn parses_file_mode() {
        let m = FileMode::parse("0:0:755").unwrap();
        assert_eq!(m.uid, 0);
        assert_eq!(m.gid, 0);
        assert_eq!(m.mode, 0o755);
    }
}
