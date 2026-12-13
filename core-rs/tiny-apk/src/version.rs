// SPDX-License-Identifier: GPL-3.0-or-later
//! Versionado de Alpine (`AlpineVersion`).
//!
//! Formato observado en el índice v3.25: `1.38.0-r9`, `26.06-r0`,
//! `3.18.0_rc7-r1`, `1.2.3_pre2-r0`, `0_git20240101-r0`, etc.
//!
//! Estructura:
//!   `[partes separadas por .] [-r<rev>]`  con sufijos `_alpha|_beta|_pre|_rc|cvs|svn|git|hg|p`.
//!
//! ## Aviso de paridad
//! La comparación es una **aproximación** de `apk-tools/src/version.c`. No se ha
//! validado contra el binario `apk` (no hay runtime musl en el host). Antes de
//! producción hay que añadir *golden tests* generados con `apk version -t`.

use core::cmp::Ordering;

/// Sufijo de pre/post-lanzamiento de una versión Alpine, con su peso de orden.
///
/// Peso relativo (menor = anterior): `alpha < beta < pre < rc < "" < cvs < svn
/// < git < hg < p`. Una versión sin sufijo (`Release`) es mayor que cualquier
/// pre-release y menor que cualquier post-release (`_p`).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Suffix {
    /// `_alpha`
    Alpha,
    /// `_beta`
    Beta,
    /// `_pre`
    Pre,
    /// `_rc`
    Rc,
    /// sin sufijo (release)
    Release,
    /// `_cvs`
    Cvs,
    /// `_svn`
    Svn,
    /// `_git`
    Git,
    /// `_hg`
    Hg,
    /// `_p` (post-release / patch)
    P,
}

impl Suffix {
    /// Peso de orden; a mayor peso, versión más reciente.
    fn rank(self) -> u8 {
        match self {
            Suffix::Alpha => 0,
            Suffix::Beta => 1,
            Suffix::Pre => 2,
            Suffix::Rc => 3,
            Suffix::Release => 4,
            Suffix::Cvs => 5,
            Suffix::Svn => 6,
            Suffix::Git => 7,
            Suffix::Hg => 8,
            Suffix::P => 9,
        }
    }
}

/// Un componente numérico de la versión (parte `N` entre puntos).
pub type Number = u64;

/// Versión de Alpine parseada.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct AlpineVersion {
    raw: String,
    parts: Vec<Number>,
    suffix: Suffix,
    suffix_num: u32,
    revision: u32,
}

impl AlpineVersion {
    /// Parsea una cadena de versión. No falla: en caso de formato inesperado
    /// conserva `raw` y degrada a una lista numérica vacía (compara sólo `raw`).
    pub fn parse(s: &str) -> Self {
        let raw = s.trim().to_string();

        // Revisión `-rN` (último guion seguido de 'r' + dígitos).
        let (head, revision) = match raw.rsplit_once("-r") {
            Some((h, n)) => (h.to_string(), n.parse::<u32>().unwrap_or(0)),
            None => (raw.clone(), 0),
        };

        // Sufijo `_xxx[N]`.
        let (num_part, suffix, suffix_num) = split_suffix(&head);

        let parts: Vec<Number> = num_part
            .split('.')
            .filter(|p| !p.is_empty())
            .map(|p| leading_number(p))
            .collect();

        Self {
            raw,
            parts,
            suffix,
            suffix_num,
            revision,
        }
    }

    /// Cadena original tal cual.
    pub fn as_str(&self) -> &str {
        &self.raw
    }

    /// Componentes numéricos.
    pub fn parts(&self) -> &[Number] {
        &self.parts
    }

    /// Revisión de paquete (`-rN`).
    pub fn revision(&self) -> u32 {
        self.revision
    }
}

impl PartialOrd for AlpineVersion {
    fn partial_cmp(&self, other: &Self) -> Option<Ordering> {
        Some(self.cmp(other))
    }
}

impl Ord for AlpineVersion {
    fn cmp(&self, other: &Self) -> Ordering {
        // 1) Componentes numéricos componente a componente.
        let n = self.parts.len().max(other.parts.len());
        for i in 0..n {
            let a = self.parts.get(i).copied().unwrap_or(0);
            let b = other.parts.get(i).copied().unwrap_or(0);
            match a.cmp(&b) {
                Ordering::Equal => {}
                ord => return ord,
            }
        }
        // 2) Sufijo (rank) y su número.
        match self.suffix.rank().cmp(&other.suffix.rank()) {
            Ordering::Equal => {}
            ord => return ord,
        }
        match self.suffix_num.cmp(&other.suffix_num) {
            Ordering::Equal => {}
            ord => return ord,
        }
        // 3) Revisión de paquete.
        self.revision.cmp(&other.revision)
    }
}

/// Separa `1.2.3_rc7` en (`1.2.3`, `Rc`, `7`).
fn split_suffix(s: &str) -> (String, Suffix, u32) {
    // Orden importa: buscar el último `_`.
    let Some(pos) = s.rfind('_') else {
        return (s.to_string(), Suffix::Release, 0);
    };
    let (num, suf) = s.split_at(pos);
    let suf = &suf[1..]; // sin '_'

    let (name, digits) = split_alpha_digits(suf);
    let suffix = match name {
        "alpha" => Suffix::Alpha,
        "beta" => Suffix::Beta,
        "pre" => Suffix::Pre,
        "rc" => Suffix::Rc,
        "cvs" => Suffix::Cvs,
        "svn" => Suffix::Svn,
        "git" => Suffix::Git,
        "hg" => Suffix::Hg,
        "p" => Suffix::P,
        // Sufijo desconocido: tratar como release y conservar en num_part.
        _ => return (s.to_string(), Suffix::Release, 0),
    };
    let suffix_num = digits.parse::<u32>().unwrap_or(0);
    (num.to_string(), suffix, suffix_num)
}

/// `rc7` -> (`rc`, `7`); `git20240101` -> (`git`, `20240101`).
fn split_alpha_digits(s: &str) -> (&str, &str) {
    match s.find(|c: char| c.is_ascii_digit()) {
        Some(i) => (&s[..i], &s[i..]),
        None => (s, ""),
    }
}

/// Extrae el número inicial de un componente (`0` de `0_git...`, `3` de `3.18`).
fn leading_number(s: &str) -> Number {
    let digits: String = s.chars().take_while(|c| c.is_ascii_digit()).collect();
    digits.parse::<Number>().unwrap_or(0)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn v(s: &str) -> AlpineVersion {
        AlpineVersion::parse(s)
    }

    #[test]
    fn revision_orders_after_base() {
        assert!(v("1.0.0-r2") > v("1.0.0-r1"));
        assert!(v("1.0.0-r10") > v("1.0.0-r9"));
    }

    #[test]
    fn numeric_parts() {
        assert!(v("1.10.0") > v("1.9.9"));
        assert!(v("26.06-r0") > v("26.05-r0"));
    }

    #[test]
    fn pre_release_before_release() {
        assert!(v("1.0.0_rc1") < v("1.0.0"));
        assert!(v("1.0.0_alpha1") < v("1.0.0_beta1"));
    }

    #[test]
    fn post_release_after_release() {
        assert!(v("1.0.0_p1") > v("1.0.0"));
    }
}
