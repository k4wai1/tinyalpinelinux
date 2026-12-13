// SPDX-License-Identifier: GPL-3.0-or-later
//! Esquema del parser de `APKINDEX` y `.PKGINFO`.
//!
//! # Formato de `APKINDEX`
//!
//! `APKINDEX` es texto plano: un registro por paquete, campos con el formato
//! `X:valor`, registros separados por una línea en blanco (`\n\n`). Los códigos
//! observados en `main`/x86_64 de v3.25 (6100 paquetes) son:
//!
//! | Código | Significado                         | Tipo                     |
//! |--------|-------------------------------------|--------------------------|
//! | `C`    | checksum identidad del paquete      | [`Checksum`] (`Q1`+b64)  |
//! | `P`    | nombre del paquete                  | `String`                 |
//! | `V`    | versión                             | [`AlpineVersion`]        |
//! | `A`    | arquitectura (`x86_64`,`noarch`,…)  | `String`                 |
//! | `S`    | tamaño del `.apk` (bytes)           | `u64`                    |
//! | `I`    | tamaño instalado (bytes)            | `u64`                    |
//! | `T`    | descripción                         | `String`                 |
//! | `U`    | URL                                 | `String`                 |
//! | `L`    | licencia                            | `String`                 |
//! | `o`    | paquete origen (fuente)             | `String`                 |
//! | `m`    | maintainer                          | `String`                 |
//! | `t`    | fecha de build (unix)               | `i64`                    |
//! | `c`    | commit de aports                    | `String`                 |
//! | `k`    | prioridad de proveedor              | `Option<u32>`            |
//! | `D`    | dependencias                        | `Vec<Dependency>`        |
//! | `p`    | provides                            | `Vec<Provides>`          |
//! | `i`    | install_if (instalación condicional)| `Vec<InstallIf>`         |
//!
//! La base de datos **instalada** (`/lib/apk/db/installed`) añade además:
//! `q` (replaces_priority), `r` (replaces), `F` (directorio), `R` (fichero
//! dentro del directorio actual), `Z` (checksum de fichero), `a` (metadatos de
//! fichero `uid:gid:modo`), `M` (metadatos de directorio `uid:gid:modo`).
//! Este crate modela la BD instalada con [`InstalledEntry`] (ver `container.rs`).

use crate::version::AlpineVersion;

/// Algoritmo de checksum de Alpine. Sólo SHA-1 (`Q1`) en el formato v2.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ChecksumAlgo {
    /// SHA-1, codificado como `Q1` + base64(digest).
    Sha1,
}

/// Checksum codificado de Alpine (`Q1` + base64).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Checksum {
    /// Algoritmo.
    pub algo: ChecksumAlgo,
    /// Digest binario (20 bytes para SHA-1).
    pub digest: [u8; 20],
}

impl Checksum {
    /// Parsea una cadena `Q1<base64>` o `X1<base64>`.
    ///
    /// Devuelve `None` si la marca no es reconocida o la longitud no cuadra.
    pub fn parse(s: &str) -> Option<Self> {
        let mut chars = s.chars();
        let marker = chars.next()?;
        let _len_marker = chars.next()?; // '1' => 20 bytes (SHA-1)
        if marker != 'Q' {
            return None; // sólo SHA-1 soportado
        }
        let digest = base64_decode_20(chars.as_str())?;
        Some(Self {
            algo: ChecksumAlgo::Sha1,
            digest,
        })
    }

    /// Representación hexadecimal del digest.
    pub fn hex(&self) -> String {
        let mut out = String::with_capacity(40);
        for b in self.digest {
            out.push(char::from_digit((b >> 4) as u32, 16).unwrap_or('0'));
            out.push(char::from_digit((b & 0xf) as u32, 16).unwrap_or('0'));
        }
        out
    }
}

/// Nombre de una dependencia, con su espacio de nombres (`so:`, `cmd:`, `pc:`).
#[derive(Debug, Clone, PartialEq, Eq, Hash)]
pub enum DepName {
    /// Paquete normal (`alpine-baselayout`, `musl`, …).
    Package(String),
    /// SONAME (`so:libc.musl-x86_64.so.1`).
    Soname(String),
    /// Comando (`cmd:busybox`).
    Command(String),
    /// Fichero pkg-config (`pc:openssl`).
    PkgConfig(String),
}

impl DepName {
    /// Parsea un token de dependencia/provide (sin operador de versión).
    pub fn parse(token: &str) -> Self {
        if let Some(rest) = token.strip_prefix("so:") {
            DepName::Soname(rest.to_string())
        } else if let Some(rest) = token.strip_prefix("cmd:") {
            DepName::Command(rest.to_string())
        } else if let Some(rest) = token.strip_prefix("pc:") {
            DepName::PkgConfig(rest.to_string())
        } else {
            DepName::Package(token.to_string())
        }
    }

    /// Espacio de nombres como cadena (`package`, `so`, `cmd`, `pc`).
    pub fn namespace(&self) -> &'static str {
        match self {
            DepName::Package(_) => "package",
            DepName::Soname(_) => "so",
            DepName::Command(_) => "cmd",
            DepName::PkgConfig(_) => "pc",
        }
    }
}

/// Operador de comparación de versión en una dependencia.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum DepOp {
    /// `=`
    Eq,
    /// `>`
    Gt,
    /// `>=`
    Ge,
    /// `<`
    Lt,
    /// `<=`
    Le,
    /// `~` (compatible / mismo prefijo)
    Fuzzy,
}

/// Una dependencia: nombre + operador/versión opcionales + posible conflicto.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Dependency {
    /// Nombre (con espacio de nombres).
    pub name: DepName,
    /// Operador de versión, si lo hay.
    pub op: Option<DepOp>,
    /// Versión objetivo, si la hay.
    pub version: Option<AlpineVersion>,
    /// `!nombre` → conflicto explícito.
    pub conflict: bool,
}

impl Dependency {
    /// Parsea un token como `musl>=1.2`, `!busybox`, `so:libz.so.1`.
    pub fn parse(token: &str) -> Option<Self> {
        let (conflict, token) = match token.strip_prefix('!') {
            Some(t) => (true, t),
            None => (false, token),
        };
        if token.is_empty() {
            return None;
        }
        // Localiza el operador (>=, <=, =, >, <, ~) tras el nombre.
        let op_pos = token.find(['=', '>', '<', '~']);
        match op_pos {
            None => Some(Self {
                name: DepName::parse(token),
                op: None,
                version: None,
                conflict,
            }),
            Some(i) => {
                let (name, rest) = token.split_at(i);
                let (op, ver) = if let Some(r) = rest.strip_prefix(">=") {
                    (DepOp::Ge, r)
                } else if let Some(r) = rest.strip_prefix("<=") {
                    (DepOp::Le, r)
                } else if let Some(r) = rest.strip_prefix('=') {
                    (DepOp::Eq, r)
                } else if let Some(r) = rest.strip_prefix('>') {
                    (DepOp::Gt, r)
                } else if let Some(r) = rest.strip_prefix('<') {
                    (DepOp::Lt, r)
                } else if let Some(r) = rest.strip_prefix('~') {
                    (DepOp::Fuzzy, r)
                } else {
                    (DepOp::Eq, "")
                };
                Some(Self {
                    name: DepName::parse(name),
                    op: Some(op),
                    version: Some(AlpineVersion::parse(ver)),
                    conflict,
                })
            }
        }
    }
}

/// Un `provide`: nombre virtual + versión opcional (`so:libz.so.1=1.4`).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Provides {
    /// Nombre proporcionado (con espacio de nombres).
    pub name: DepName,
    /// Versión ofrecida, si la hay.
    pub version: Option<AlpineVersion>,
}

impl Provides {
    /// Parsea un token de `p:`.
    pub fn parse(token: &str) -> Option<Self> {
        match token.split_once('=') {
            Some((name, ver)) => Some(Self {
                name: DepName::parse(name),
                version: Some(AlpineVersion::parse(ver)),
            }),
            None => Some(Self {
                name: DepName::parse(token),
                version: None,
            }),
        }
    }
}

/// Condición `install_if`: un disparador y las dependencias que la activan.
///
/// Ejemplo real: `i:docs abuild=3.18.0-r0` → se instala si existe el "mundo"
/// `docs` (paquete virtual) y `abuild=3.18.0-r0`.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct InstallIf {
    /// Nombre del grupo/disparador.
    pub trigger: String,
    /// Condiciones (paquetes/versiones) que deben cumplirse.
    pub conditions: Vec<Dependency>,
}

/// Entrada de `APKINDEX` (un paquete disponible en un repositorio).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct IndexEntry {
    /// `C:`
    pub checksum: Checksum,
    /// `P:`
    pub name: String,
    /// `V:`
    pub version: AlpineVersion,
    /// `A:`
    pub arch: String,
    /// `S:` tamaño del paquete comprimido.
    pub size: u64,
    /// `I:` tamaño instalado.
    pub installed_size: u64,
    /// `T:`
    pub description: String,
    /// `U:`
    pub url: String,
    /// `L:`
    pub license: String,
    /// `o:`
    pub origin: String,
    /// `m:`
    pub maintainer: String,
    /// `t:`
    pub build_time: i64,
    /// `c:`
    pub commit: String,
    /// `k:`
    pub provider_priority: Option<u32>,
    /// `D:`
    pub depends: Vec<Dependency>,
    /// `p:`
    pub provides: Vec<Provides>,
    /// `i:`
    pub install_if: Vec<InstallIf>,
}

impl IndexEntry {
    /// Parsea un registro (bloque de líneas `X:valor`, sin línea en blanco).
    ///
    /// Devuelve `None` si faltan campos obligatorios (`C`, `P`, `V`).
    pub fn parse_record(record: &str) -> Option<Self> {
        let mut checksum = None;
        let mut name = None;
        let mut version = None;
        let mut arch = String::new();
        let mut size = 0u64;
        let mut installed_size = 0u64;
        let mut description = String::new();
        let mut url = String::new();
        let mut license = String::new();
        let mut origin = String::new();
        let mut maintainer = String::new();
        let mut build_time = 0i64;
        let mut commit = String::new();
        let mut provider_priority = None;
        let mut depends = Vec::new();
        let mut provides = Vec::new();
        let mut install_if = Vec::new();

        for line in record.lines() {
            let (code, value) = match line.split_once(':') {
                Some(pair) => pair,
                None => continue,
            };
            match code {
                "C" => checksum = Checksum::parse(value),
                "P" => name = Some(value.to_string()),
                "V" => version = Some(AlpineVersion::parse(value)),
                "A" => arch = value.to_string(),
                "S" => size = value.parse().unwrap_or(0),
                "I" => installed_size = value.parse().unwrap_or(0),
                "T" => description = value.to_string(),
                "U" => url = value.to_string(),
                "L" => license = value.to_string(),
                "o" => origin = value.to_string(),
                "m" => maintainer = value.to_string(),
                "t" => build_time = value.parse().unwrap_or(0),
                "c" => commit = value.to_string(),
                "k" => provider_priority = value.parse().ok(),
                "D" => depends = parse_deps(value),
                "p" => provides = parse_provides(value),
                "i" => install_if = parse_install_if(value),
                _ => {} // campos de BD instalada (F,R,Z,a,M,q,r) u otros
            }
        }

        Some(Self {
            checksum: checksum?,
            name: name?,
            version: version?,
            arch,
            size,
            installed_size,
            description,
            url,
            license,
            origin,
            maintainer,
            build_time,
            commit,
            provider_priority,
            depends,
            provides,
            install_if,
        })
    }
}

/// Parsea un `APKINDEX` completo (registros separados por línea en blanco).
pub fn parse_apkindex(text: &str) -> Vec<IndexEntry> {
    text.split("\n\n")
        .filter(|r| !r.trim().is_empty())
        .filter_map(IndexEntry::parse_record)
        .collect()
}

fn parse_deps(value: &str) -> Vec<Dependency> {
    value
        .split_whitespace()
        .filter_map(Dependency::parse)
        .collect()
}

fn parse_provides(value: &str) -> Vec<Provides> {
    value
        .split_whitespace()
        .filter_map(Provides::parse)
        .collect()
}

fn parse_install_if(value: &str) -> Vec<InstallIf> {
    // Heurística: un bloque `i:` por paquete; el primer token es el disparador.
    let mut tokens = value.split_whitespace();
    let Some(trigger) = tokens.next() else {
        return Vec::new();
    };
    let conditions = tokens.filter_map(Dependency::parse).collect();
    vec![InstallIf {
        trigger: trigger.to_string(),
        conditions,
    }]
}

/// Decodifica base64 estándar esperando exactamente 20 bytes.
fn base64_decode_20(s: &str) -> Option<[u8; 20]> {
    const TABLE: &[u8; 64] =
        b"ABCDEFGHIJKLMNOPQRSTUVWXYZabcdefghijklmnopqrstuvwxyz0123456789+/";
    let mut out = [0u8; 20];
    let mut acc = 0u32;
    let mut bits = 0u32;
    let mut idx = 0usize;
    for c in s.bytes() {
        if c == b'=' {
            break;
        }
        let val = TABLE.iter().position(|&t| t == c)? as u32;
        acc = (acc << 6) | val;
        bits += 6;
        if bits >= 8 {
            bits -= 8;
            if idx < 20 {
                out[idx] = ((acc >> bits) & 0xff) as u8;
                idx += 1;
            }
        }
    }
    if idx == 20 {
        Some(out)
    } else {
        None
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn parses_real_record() {
        let rec = "C:Q1qDG2JUDatFRrLWszVx3sU+o38Qo=\n\
                   P:zlib\n\
                   V:1.4-r0\n\
                   A:x86_64\n\
                   S:56759\n\
                   I:108376\n\
                   T:A compression/decompression Library\n\
                   U:https://zlib.net/\n\
                   L:Zlib\n\
                   o:zlib\n\
                   m:Natanael Copa <ncopa@alpinelinux.org>\n\
                   t:1793920514\n\
                   c:b2950bb0ed4be3c96c018350a4d1848316bf211c\n\
                   D:so:libc.musl-x86_64.so.1\n\
                   p:so:libz.so.1=1.4";
        let e = IndexEntry::parse_record(rec).expect("record");
        assert_eq!(e.name, "zlib");
        assert_eq!(e.version.as_str(), "1.4-r0");
        assert_eq!(e.size, 56759);
        assert_eq!(e.provides.len(), 1);
        assert_eq!(e.depends.len(), 1);
        assert_eq!(e.depends[0].name, DepName::Soname("libc.musl-x86_64.so.1".into()));
        assert_eq!(e.checksum.hex().len(), 40);
    }

    #[test]
    fn parses_provides_with_version() {
        let p = Provides::parse("so:libz.so.1=1.4").unwrap();
        assert!(p.version.is_some());
    }
}
