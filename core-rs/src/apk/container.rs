// SPDX-License-Identifier: GPL-3.0-or-later
//! `.apk` v2 container reader, gzip/tar framing, checksums and signatures.
//!
//! # Verified layout (REPORT-002, re-checked against real v3.25 packages)
//!
//! A `.apk` is three concatenated gzip members:
//!
//! 1. **signature** — tar containing `.SIGN.RSA.<keyname>` (RSA-4096 = 512 B).
//!    The signature is RSA PKCS#1 v1.5 + SHA-1 over the **compressed** control
//!    member bytes.
//! 2. **control** — tar with `.PKGINFO` and optional scripts
//!    (`.pre-install`, `.post-install`, `.pre-deinstall`, `.post-deinstall`,
//!    `.pre-upgrade`, `.post-upgrade`, `.trigger`).
//! 3. **data** — tar with the filesystem tree.
//!
//! `APKINDEX.tar.gz` has two members: signature + data (`DESCRIPTION`,
//! `APKINDEX`). Its signature also covers the **compressed** data member.
//!
//! # Checksums
//!
//! * `C:` / `Z:` — `Q1` + base64(SHA-1) of the compressed control member or of
//!   a file's contents respectively. `X1` (hex) and SHA-256 (`2`) are parsed
//!   too.
//! * `.PKGINFO datahash` — SHA-256 of the **compressed** data member, *not* the
//!   decompressed tar. This was a key finding in REPORT-002 and is enforced
//!   here.
//!
//! # Memory policy
//!
//! [`ApkContainer::open`] splits a package straight from its file on disk in
//! streaming mode: gzip members are located by decoding DEFLATE chunk by
//! chunk, signature/control metadata are decompressed in memory under
//! [`MAX_METADATA_BYTES`], and the (potentially large) data member is **never**
//! read into RAM here — its compressed range and SHA-256 are computed by
//! reading the file in chunks. Extraction decompresses the data member as a
//! stream and copies entries one by one into the staging tree (no temporary
//! copy of the package), so package size does not translate into RAM usage.

use crate::apk::index::{Checksum, Dependency, Provides};
use crate::apk::version::AlpineVersion;
use flate2::read::GzDecoder;
use flate2::{Decompress, FlushDecompress, Status};
use rsa::pkcs1::DecodeRsaPublicKey;
use rsa::pkcs8::DecodePublicKey;
use rsa::{Pkcs1v15Sign, RsaPublicKey};
use sha1::{Digest, Sha1};
use sha2::Sha256;
use std::collections::BTreeMap;
use std::fs::{self, File};
use std::io::{self, Read, Seek, SeekFrom, Write};
use std::ops::Range;
use std::path::{Component, Path, PathBuf};

/// Error type for container parsing, verification and extraction.
#[derive(Debug)]
pub enum ApkError {
    /// Underlying I/O failure.
    Io(io::Error),
    /// Malformed container / tar / gzip data.
    Format(String),
    /// A checksum mismatch.
    Checksum(String),
    /// Signature parsing or verification failure.
    Signature(String),
    /// A feature that is recognised but not supported.
    Unsupported(String),
}

impl From<io::Error> for ApkError {
    fn from(value: io::Error) -> Self {
        ApkError::Io(value)
    }
}

impl core::fmt::Display for ApkError {
    fn fmt(&self, f: &mut core::fmt::Formatter<'_>) -> core::fmt::Result {
        match self {
            ApkError::Io(e) => write!(f, "E/S: {e}"),
            ApkError::Format(m) => write!(f, "formato inválido: {m}"),
            ApkError::Checksum(m) => write!(f, "checksum: {m}"),
            ApkError::Signature(m) => write!(f, "firma: {m}"),
            ApkError::Unsupported(m) => write!(f, "no soportado: {m}"),
        }
    }
}

impl std::error::Error for ApkError {}

/// Convenience result alias.
pub type Result<T> = std::result::Result<T, ApkError>;

const GZIP_MAGIC: [u8; 2] = [0x1f, 0x8b];
/// Upper bound on decompressed signature/control metadata (guards zip bombs).
const MAX_METADATA_BYTES: usize = 16 * 1024 * 1024;

/// One gzip member found in a byte stream.
#[derive(Debug, Clone)]
pub struct GzipMember {
    /// Compressed byte range in the source buffer (including header/trailer).
    pub compressed: Range<usize>,
    /// Decompressed payload.
    pub data: Vec<u8>,
}

/// Parsed member ranges of a `.apk`.
#[derive(Debug, Clone)]
pub struct ApkMembers {
    /// Compressed signature member.
    pub signature_compressed: Range<usize>,
    /// Decompressed signature tar.
    pub signature_tar: Vec<u8>,
    /// Compressed control member.
    pub control_compressed: Range<usize>,
    /// Decompressed control tar.
    pub control_tar: Vec<u8>,
    /// Compressed data member (not decompressed here).
    pub data_compressed: Range<usize>,
}

/// Parsed member ranges of an `APKINDEX.tar.gz`.
#[derive(Debug, Clone)]
pub struct IndexMembers {
    /// Compressed signature member.
    pub signature_compressed: Range<usize>,
    /// Decompressed signature tar.
    pub signature_tar: Vec<u8>,
    /// Compressed data member.
    pub data_compressed: Range<usize>,
    /// Decompressed data tar.
    pub data_tar: Vec<u8>,
}

/// Split an `APKINDEX.tar.gz` into its two gzip members.
pub fn split_index_members(raw: &[u8]) -> Result<IndexMembers> {
    let signature = decode_gzip_member(raw, 0)?;
    let data = decode_gzip_member(raw, signature.compressed.end)?;
    Ok(IndexMembers {
        signature_compressed: signature.compressed,
        signature_tar: signature.data,
        data_compressed: data.compressed,
        data_tar: data.data,
    })
}

/// Split a `.apk` into signature + control + data members.
///
/// The data member is only boundary-checked; it is not decompressed so that
/// large packages do not consume RAM during parsing.
pub fn split_apk_members(raw: &[u8]) -> Result<ApkMembers> {
    let signature = decode_gzip_member(raw, 0)?;
    let control = decode_gzip_member(raw, signature.compressed.end)?;
    let data_start = control.compressed.end;
    if data_start + 2 > raw.len() {
        return Err(ApkError::Format("falta el miembro de datos".into()));
    }
    if raw[data_start..data_start + 2] != GZIP_MAGIC {
        return Err(ApkError::Format(
            "el miembro de datos no empieza con cabecera gzip".into(),
        ));
    }
    Ok(ApkMembers {
        signature_compressed: signature.compressed,
        signature_tar: signature.data,
        control_compressed: control.compressed,
        control_tar: control.data,
        data_compressed: data_start..raw.len(),
    })
}

/// Decode a single gzip member starting at `start`.
///
/// Returns the exact compressed range (header + DEFLATE + 8-byte trailer) and
/// the decompressed payload. CRC32 and ISIZE from the trailer are verified.
pub fn decode_gzip_member(raw: &[u8], start: usize) -> Result<GzipMember> {
    if start + 18 > raw.len() {
        return Err(ApkError::Format("miembro gzip truncado".into()));
    }
    if raw[start..start + 2] != GZIP_MAGIC {
        return Err(ApkError::Format("magic gzip inválido".into()));
    }
    if raw[start + 2] != 8 {
        return Err(ApkError::Unsupported(format!(
            "método de compresión gzip {}",
            raw[start + 2]
        )));
    }
    let flags = raw[start + 3];
    let mut cursor = start + 10;

    if flags & 0x04 != 0 {
        if cursor + 2 > raw.len() {
            return Err(ApkError::Format("FEXTRA truncado".into()));
        }
        let xlen = usize::from(u16::from_le_bytes([raw[cursor], raw[cursor + 1]]));
        cursor += 2 + xlen;
        if cursor > raw.len() {
            return Err(ApkError::Format("FEXTRA fuera de rango".into()));
        }
    }
    if flags & 0x08 != 0 {
        cursor = skip_nul(raw, cursor)?;
    }
    if flags & 0x10 != 0 {
        cursor = skip_nul(raw, cursor)?;
    }
    if flags & 0x02 != 0 {
        cursor += 2;
        if cursor > raw.len() {
            return Err(ApkError::Format("FHCRC truncado".into()));
        }
    }
    if cursor >= raw.len() {
        return Err(ApkError::Format("DEFLATE vacío".into()));
    }

    let mut decoder = Decompress::new(false);
    let mut out = Vec::new();
    let mut buffer = [0u8; 64 * 1024];
    let mut input = cursor;

    loop {
        let before_in = decoder.total_in();
        let before_out = decoder.total_out();
        let status = decoder
            .decompress(&raw[input..], &mut buffer, FlushDecompress::None)
            .map_err(|e| ApkError::Format(format!("DEFLATE: {e}")))?;
        let consumed = (decoder.total_in() - before_in) as usize;
        let produced = (decoder.total_out() - before_out) as usize;
        input += consumed;
        out.extend_from_slice(&buffer[..produced]);

        match status {
            Status::StreamEnd => break,
            Status::Ok | Status::BufError => {
                if consumed == 0 && produced == 0 {
                    return Err(ApkError::Format("DEFLATE truncado".into()));
                }
            }
        }
        if input > raw.len() {
            return Err(ApkError::Format("DEFLATE fuera de rango".into()));
        }
    }

    let trailer = input;
    if trailer + 8 > raw.len() {
        return Err(ApkError::Format("trailer gzip truncado".into()));
    }
    let expected_crc = u32::from_le_bytes([
        raw[trailer],
        raw[trailer + 1],
        raw[trailer + 2],
        raw[trailer + 3],
    ]);
    let expected_size = u32::from_le_bytes([
        raw[trailer + 4],
        raw[trailer + 5],
        raw[trailer + 6],
        raw[trailer + 7],
    ]);
    if crc32(&out) != expected_crc {
        return Err(ApkError::Checksum("CRC32 gzip no coincide".into()));
    }
    if (out.len() as u32) != expected_size {
        return Err(ApkError::Checksum("ISIZE gzip no coincide".into()));
    }

    Ok(GzipMember {
        compressed: start..trailer + 8,
        data: out,
    })
}

/// Read one gzip member from `file` starting at byte `start` without loading
/// the whole container into memory.
///
/// Only the decompressed member payload is buffered (bounded by
/// [`MAX_METADATA_BYTES`] for signature/control members). The returned end
/// offset is the first byte after the 8-byte gzip trailer, so callers can seek
/// to the next member. CRC32/ISIZE are verified exactly as in the in-memory
/// variant.
fn read_gzip_member_stream(file: &mut File, start: u64) -> Result<(GzipMember, u64)> {
    file.seek(SeekFrom::Start(start))?;
    let mut header = [0u8; 10];
    file.read_exact(&mut header)?;
    if header[0..2] != GZIP_MAGIC {
        return Err(ApkError::Format("magic gzip inválido".into()));
    }
    if header[2] != 8 {
        return Err(ApkError::Unsupported(format!(
            "método de compresión gzip {}",
            header[2]
        )));
    }
    let flags = header[3];
    let mut offset = start + 10;
    if flags & 0x04 != 0 {
        let mut extra = [0u8; 2];
        file.read_exact(&mut extra)?;
        let xlen = u64::from(u16::from_le_bytes(extra));
        offset += 2 + xlen;
        file.seek(SeekFrom::Start(offset))?;
    }
    if flags & 0x08 != 0 {
        offset = skip_nul_stream(file, offset)?;
    }
    if flags & 0x10 != 0 {
        offset = skip_nul_stream(file, offset)?;
    }
    if flags & 0x02 != 0 {
        offset += 2;
    }
    let data_start = offset;
    file.seek(SeekFrom::Start(data_start))?;

    let mut decoder = Decompress::new(false);
    let mut out = Vec::new();
    let mut buffer = [0u8; 64 * 1024];
    let mut chunk = [0u8; 64 * 1024];

    loop {
        let read = file.read(&mut chunk)?;
        if read == 0 {
            return Err(ApkError::Format("miembro gzip truncado".into()));
        }
        let chunk_start = file.seek(SeekFrom::Current(0))? - read as u64;
        let mut pos = 0usize;
        loop {
            if pos >= read {
                break;
            }
            let before_in = decoder.total_in();
            let before_out = decoder.total_out();
            let status = decoder
                .decompress(&chunk[pos..read], &mut buffer, FlushDecompress::None)
                .map_err(|e| ApkError::Format(format!("DEFLATE: {e}")))?;
            let consumed = (decoder.total_in() - before_in) as usize;
            let produced = (decoder.total_out() - before_out) as usize;
            out.extend_from_slice(&buffer[..produced]);
            if out.len() > MAX_METADATA_BYTES {
                return Err(ApkError::Format(
                    "metadatos gzip exceden el límite de 16 MiB".into(),
                ));
            }
            pos += consumed;

            if status == Status::StreamEnd {
                let trailer_abs = chunk_start + pos as u64;
                let mut trailer = [0u8; 8];
                let available = read - pos;
                if available >= 8 {
                    trailer.copy_from_slice(&chunk[pos..pos + 8]);
                } else {
                    trailer[..available].copy_from_slice(&chunk[pos..read]);
                    file.seek(SeekFrom::Start(chunk_start + read as u64))?;
                    file.read_exact(&mut trailer[available..])?;
                }
                let expected_crc = u32::from_le_bytes([
                    trailer[0], trailer[1], trailer[2], trailer[3],
                ]);
                let expected_size =
                    u32::from_le_bytes([trailer[4], trailer[5], trailer[6], trailer[7]]);
                if crc32(&out) != expected_crc {
                    return Err(ApkError::Checksum("CRC32 gzip no coincide".into()));
                }
                if (out.len() as u32) != expected_size {
                    return Err(ApkError::Checksum("ISIZE gzip no coincide".into()));
                }
                let end = trailer_abs + 8;
                return Ok((
                    GzipMember {
                        compressed: start as usize..end as usize,
                        data: out,
                    },
                    end,
                ));
            }

            if consumed == 0 && produced == 0 {
                return Err(ApkError::Format("DEFLATE truncado".into()));
            }
        }
    }
}

fn skip_nul_stream(file: &mut File, mut offset: u64) -> Result<u64> {
    let mut byte = [0u8; 1];
    loop {
        file.seek(SeekFrom::Start(offset))?;
        file.read_exact(&mut byte)?;
        if byte[0] == 0 {
            return Ok(offset + 1);
        }
        offset += 1;
    }
}

fn hash_file_range<D: Digest>(
    path: &Path,
    range: &Range<usize>,
    hasher: &mut D,
) -> Result<()> {
    let mut file = File::open(path)?;
    file.seek(SeekFrom::Start(range.start as u64))?;
    let mut remaining = range.len();
    let mut buffer = [0u8; 64 * 1024];
    while remaining > 0 {
        let want = remaining.min(buffer.len());
        let read = file.read(&mut buffer[..want])?;
        if read == 0 {
            return Err(ApkError::Format("rango de fichero truncado".into()));
        }
        hasher.update(&buffer[..read]);
        remaining -= read;
    }
    Ok(())
}

fn sha1_file_range(path: &Path, range: &Range<usize>) -> Result<[u8; 20]> {
    let mut hasher = Sha1::new();
    hash_file_range(path, range, &mut hasher)?;
    let mut out = [0u8; 20];
    out.copy_from_slice(&hasher.finalize());
    Ok(out)
}

fn sha256_file_range(path: &Path, range: &Range<usize>) -> Result<[u8; 32]> {
    let mut hasher = Sha256::new();
    hash_file_range(path, range, &mut hasher)?;
    let mut out = [0u8; 32];
    out.copy_from_slice(&hasher.finalize());
    Ok(out)
}

fn skip_nul(raw: &[u8], mut cursor: usize) -> Result<usize> {
    while cursor < raw.len() && raw[cursor] != 0 {
        cursor += 1;
    }
    if cursor >= raw.len() {
        return Err(ApkError::Format("campo gzip sin terminador NUL".into()));
    }
    Ok(cursor + 1)
}

fn crc32(data: &[u8]) -> u32 {
    let mut crc = 0xffff_ffffu32;
    for &byte in data {
        crc ^= u32::from(byte);
        for _ in 0..8 {
            if crc & 1 != 0 {
                crc = (crc >> 1) ^ 0xedb8_8320;
            } else {
                crc >>= 1;
            }
        }
    }
    !crc
}

/// A tar entry parsed from an in-memory blob.
#[derive(Debug, Clone)]
pub struct RawTarEntry {
    /// Entry path.
    pub name: String,
    /// Permission bits (octal already decoded).
    pub mode: u32,
    /// Owner uid.
    pub uid: u32,
    /// Owner gid.
    pub gid: u32,
    /// Payload size.
    pub size: u64,
    /// Modification time (unix seconds).
    pub mtime: i64,
    /// Tar type flag (`0`, `5`, `2`, `1`, …).
    pub typeflag: u8,
    /// Link target for symlinks/hardlinks.
    pub linkname: String,
    /// Payload bytes.
    pub data: Vec<u8>,
}

/// Parse a tar archive held in memory (used for signature/control members).
pub fn parse_tar(blob: &[u8]) -> Result<Vec<RawTarEntry>> {
    let mut entries = Vec::new();
    let mut pos = 0usize;
    let mut long_name: Option<String> = None;
    let mut long_link: Option<String> = None;
    let mut pax: BTreeMap<String, String> = BTreeMap::new();

    while pos + 512 <= blob.len() {
        let block = &blob[pos..pos + 512];
        if block.iter().all(|&b| b == 0) {
            break;
        }
        let mut header = TarHeader::parse(block)?;
        let meta = matches!(header.typeflag, b'L' | b'K' | b'x' | b'g');
        if !meta {
            // PAX/GNU overrides apply to *this* entry, so resolve them before
            // computing the payload range (a `size` override changes it).
            apply_overrides(&mut header, &mut long_name, &mut long_link, &mut pax);
        }
        let data_start = pos + 512;
        let size = usize::try_from(header.size)
            .map_err(|_| ApkError::Format("entrada tar demasiado grande".into()))?;
        let data_end = data_start
            .checked_add(size)
            .ok_or_else(|| ApkError::Format("tamaño tar desbordado".into()))?;
        if data_end > blob.len() {
            return Err(ApkError::Format("payload tar truncado".into()));
        }
        let data = &blob[data_start..data_end];
        let padded = size
            .checked_add(511)
            .map(|value| value & !511)
            .ok_or_else(|| ApkError::Format("tamaño tar desbordado".into()))?;
        let next = data_start
            .checked_add(padded)
            .ok_or_else(|| ApkError::Format("offset tar desbordado".into()))?;

        match header.typeflag {
            b'L' => long_name = Some(cstr_trim(data)),
            b'K' => long_link = Some(cstr_trim(data)),
            b'x' => pax.extend(parse_pax(data)),
            b'g' => {}
            _ => {
                entries.push(RawTarEntry {
                    name: header.name,
                    mode: header.mode,
                    uid: header.uid,
                    gid: header.gid,
                    size: header.size,
                    mtime: header.mtime,
                    typeflag: header.typeflag,
                    linkname: header.linkname,
                    data: data.to_vec(),
                });
            }
        }
        pos = next;
    }

    Ok(entries)
}

fn apply_overrides(
    header: &mut TarHeader,
    long_name: &mut Option<String>,
    long_link: &mut Option<String>,
    pax: &mut BTreeMap<String, String>,
) {
    if let Some(name) = long_name.take() {
        header.name = name;
    }
    if let Some(link) = long_link.take() {
        header.linkname = link;
    }
    if let Some(value) = pax.get("path") {
        header.name = value.clone();
    }
    if let Some(value) = pax.get("linkpath") {
        header.linkname = value.clone();
    }
    if let Some(value) = pax.get("size").and_then(|v| v.parse::<u64>().ok()) {
        header.size = value;
    }
    if let Some(value) = pax.get("mode").and_then(|v| u32::from_str_radix(v, 8).ok()) {
        header.mode = value;
    }
    if let Some(value) = pax.get("uid").and_then(|v| v.parse::<u32>().ok()) {
        header.uid = value;
    }
    if let Some(value) = pax.get("gid").and_then(|v| v.parse::<u32>().ok()) {
        header.gid = value;
    }
    pax.clear();
}

fn parse_pax(data: &[u8]) -> BTreeMap<String, String> {
    let mut out = BTreeMap::new();
    let mut rest = data;
    while !rest.is_empty() {
        let Some(space) = rest.iter().position(|&b| b == b' ') else {
            break;
        };
        let Ok(len) = core::str::from_utf8(&rest[..space])
            .unwrap_or("")
            .parse::<usize>()
        else {
            break;
        };
        if len == 0 || len > rest.len() {
            break;
        }
        if len <= space + 1 {
            break;
        }
        let record = &rest[space + 1..len];
        let record = record.strip_suffix(b"\n").unwrap_or(record);
        if let Some(eq) = record.iter().position(|&b| b == b'=') {
            let key = String::from_utf8_lossy(&record[..eq]).into_owned();
            let value = String::from_utf8_lossy(&record[eq + 1..]).into_owned();
            out.insert(key, value);
        }
        rest = &rest[len..];
    }
    out
}

struct TarHeader {
    name: String,
    mode: u32,
    uid: u32,
    gid: u32,
    size: u64,
    mtime: i64,
    typeflag: u8,
    linkname: String,
}

impl TarHeader {
    fn parse(block: &[u8]) -> Result<Self> {
        if block.len() < 512 {
            return Err(ApkError::Format("cabecera tar corta".into()));
        }
        let name = field_str(block, 0, 100);
        let prefix = field_str(block, 345, 155);
        let name = if prefix.is_empty() {
            name
        } else {
            format!("{prefix}/{name}")
        };
        let mode = numeric(&block[100..108]).unwrap_or(0o644) as u32;
        let uid = numeric(&block[108..116]).unwrap_or(0) as u32;
        let gid = numeric(&block[116..124]).unwrap_or(0) as u32;
        let size = numeric(&block[124..136])
            .ok_or_else(|| ApkError::Format("tamaño tar inválido".into()))?;
        let mtime = numeric(&block[136..148]).unwrap_or(0) as i64;
        let typeflag = block[156];
        let linkname = field_str(block, 157, 100);
        Ok(Self {
            name,
            mode,
            uid,
            gid,
            size,
            mtime,
            typeflag,
            linkname,
        })
    }
}

fn field_str(block: &[u8], offset: usize, len: usize) -> String {
    let slice = &block[offset..offset + len];
    let end = slice.iter().position(|&b| b == 0).unwrap_or(slice.len());
    String::from_utf8_lossy(&slice[..end]).into_owned()
}

fn numeric(bytes: &[u8]) -> Option<u64> {
    if bytes.is_empty() {
        return Some(0);
    }
    if bytes[0] & 0x80 != 0 {
        let mut value: u128 = u128::from(bytes[0] & 0x7f);
        for &byte in &bytes[1..] {
            value = (value << 8) | u128::from(byte);
        }
        return u64::try_from(value).ok();
    }
    let text = bytes
        .iter()
        .copied()
        .skip_while(|&b| b == b' ' || b == 0)
        .take_while(|&b| b != 0 && b != b' ')
        .collect::<Vec<u8>>();
    if text.is_empty() {
        return Some(0);
    }
    u64::from_str_radix(core::str::from_utf8(&text).ok()?, 8).ok()
}

fn cstr_trim(data: &[u8]) -> String {
    let end = data.iter().position(|&b| b == 0).unwrap_or(data.len());
    String::from_utf8_lossy(&data[..end]).into_owned()
}

/// Installation/upgrade scripts embedded in the control member.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct Scripts {
    /// `.pre-install`
    pub pre_install: Option<Vec<u8>>,
    /// `.post-install`
    pub post_install: Option<Vec<u8>>,
    /// `.pre-deinstall`
    pub pre_deinstall: Option<Vec<u8>>,
    /// `.post-deinstall`
    pub post_deinstall: Option<Vec<u8>>,
    /// `.pre-upgrade`
    pub pre_upgrade: Option<Vec<u8>>,
    /// `.post-upgrade`
    pub post_upgrade: Option<Vec<u8>>,
    /// `.trigger`
    pub trigger: Option<Vec<u8>>,
}

impl Scripts {
    fn from_entries(entries: &[RawTarEntry]) -> Self {
        let mut scripts = Scripts::default();
        for entry in entries {
            let slot = match entry.name.as_str() {
                ".pre-install" => &mut scripts.pre_install,
                ".post-install" => &mut scripts.post_install,
                ".pre-deinstall" => &mut scripts.pre_deinstall,
                ".post-deinstall" => &mut scripts.post_deinstall,
                ".pre-upgrade" => &mut scripts.pre_upgrade,
                ".post-upgrade" => &mut scripts.post_upgrade,
                ".trigger" => &mut scripts.trigger,
                _ => continue,
            };
            *slot = Some(entry.data.clone());
        }
        scripts
    }

    /// True when the package ships at least one script.
    pub fn any(&self) -> bool {
        self.pre_install.is_some()
            || self.post_install.is_some()
            || self.pre_deinstall.is_some()
            || self.post_deinstall.is_some()
            || self.pre_upgrade.is_some()
            || self.post_upgrade.is_some()
            || self.trigger.is_some()
    }
}

/// RSA signature carried in the signature member.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ApkSignature {
    /// Key file name, e.g. `alpine-devel@lists.alpinelinux.org-6165ee59.rsa.pub`.
    pub key_name: String,
    /// Raw signature bytes (512 for RSA-4096).
    pub signature: Vec<u8>,
}

/// `.PKGINFO` metadata.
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
    /// `size` (installed size)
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
    /// `install_if`
    pub install_if: Vec<Dependency>,
    /// `replaces`
    pub replaces: Vec<String>,
    /// `replaces_priority`
    pub replaces_priority: Option<u32>,
    /// `triggers`
    pub triggers: Vec<String>,
    /// `datahash` = SHA-256 of the *compressed* data member.
    pub datahash: Option<[u8; 32]>,
    /// Unknown key/value pairs.
    pub extra: BTreeMap<String, String>,
}

impl PkgInfo {
    /// Parse `.PKGINFO` text. Requires `pkgname` and `pkgver`.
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
        let mut install_if = Vec::new();
        let mut replaces = Vec::new();
        let mut replaces_priority = None;
        let mut triggers = Vec::new();
        let mut datahash = None;
        let mut extra = BTreeMap::new();

        for raw_line in text.lines() {
            let line = raw_line.trim();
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
                "provides" => provides.extend(
                    value
                        .split_whitespace()
                        .filter_map(Provides::parse),
                ),
                "depend" => depend.extend(
                    value
                        .split_whitespace()
                        .filter_map(Dependency::parse),
                ),
                "install_if" => install_if.extend(
                    value
                        .split_whitespace()
                        .filter_map(Dependency::parse),
                ),
                "replaces" => replaces.extend(value.split_whitespace().map(str::to_string)),
                "replaces_priority" => replaces_priority = value.parse().ok(),
                "triggers" => triggers.extend(value.split_whitespace().map(str::to_string)),
                "datahash" => datahash = parse_sha256_hex(value),
                other => {
                    extra.insert(other.to_string(), value.to_string());
                }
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
            install_if,
            replaces,
            replaces_priority,
            triggers,
            datahash,
            extra,
        })
    }
}

/// Parsed control member.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ControlSection {
    /// `.PKGINFO`
    pub pkginfo: PkgInfo,
    /// Optional maintainer scripts.
    pub scripts: Scripts,
}

/// Result of an optional signature check.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum SignatureStatus {
    /// The package is unsigned.
    Missing,
    /// A signature exists but the corresponding key was not found.
    KeyMissing(String),
    /// Signature verified successfully.
    Verified,
}

impl SignatureStatus {
    /// True only for [`SignatureStatus::Verified`].
    pub fn is_verified(&self) -> bool {
        matches!(self, SignatureStatus::Verified)
    }
}

/// A parsed `.apk` container, including computed checksums.
#[derive(Debug, Clone)]
pub struct ApkContainer {
    /// Source path.
    pub path: PathBuf,
    /// Signature, if the package is signed.
    pub signature: Option<ApkSignature>,
    /// Parsed control metadata and scripts.
    pub control: ControlSection,
    /// Compressed signature member range.
    pub signature_range: Range<usize>,
    /// Compressed control member range.
    pub control_range: Range<usize>,
    /// Compressed data member range.
    pub data_range: Range<usize>,
    /// `Q1` + SHA-1 of the compressed control member.
    pub control_checksum: Checksum,
    /// SHA-256 of the compressed data member.
    pub data_sha256: [u8; 32],
    /// `Some(true)` when `.PKGINFO datahash` is present and matches.
    pub datahash_matches: Option<bool>,
}

impl ApkContainer {
    /// Read, split and parse a `.apk` file in streaming mode.
    ///
    /// Signature and control members are decompressed in memory (bounded by
    /// [`MAX_METADATA_BYTES`]); the data member is never materialised: only its
    /// compressed range and SHA-256 are computed by reading the file in chunks.
    pub fn open(path: &Path) -> Result<Self> {
        let mut file = File::open(path)?;
        let file_len = file.metadata()?.len();
        let (signature_member, signature_end) = read_gzip_member_stream(&mut file, 0)?;
        let (control_member, control_end) =
            read_gzip_member_stream(&mut file, signature_end)?;

        let data_start = control_end;
        if data_start + 2 > file_len {
            return Err(ApkError::Format("falta el miembro de datos".into()));
        }
        file.seek(SeekFrom::Start(data_start))?;
        let mut magic = [0u8; 2];
        file.read_exact(&mut magic)?;
        if magic != GZIP_MAGIC {
            return Err(ApkError::Format(
                "el miembro de datos no empieza con cabecera gzip".into(),
            ));
        }

        let signature = parse_signature(&signature_member.data)?;
        let control = parse_control(&control_member.data)?;
        let control_checksum =
            Checksum::sha1(&sha1_file_range(path, &control_member.compressed)?)
                .ok_or_else(|| ApkError::Checksum("SHA-1 interno".into()))?;
        let data_range = data_start as usize..file_len as usize;
        let data_sha256 = sha256_file_range(path, &data_range)?;
        let datahash_matches = control
            .pkginfo
            .datahash
            .as_ref()
            .map(|expected| expected == &data_sha256);
        Ok(Self {
            path: path.to_path_buf(),
            signature,
            control,
            signature_range: signature_member.compressed,
            control_range: control_member.compressed,
            data_range,
            control_checksum,
            data_sha256,
            datahash_matches,
        })
    }

    /// Verify the RSA-4096/SHA-1 signature against `keys_dir`.
    pub fn verify_signature(&self, keys_dir: &Path) -> Result<SignatureStatus> {
        let Some(signature) = &self.signature else {
            return Ok(SignatureStatus::Missing);
        };
        validate_key_name(&signature.key_name)?;
        let key_path = keys_dir.join(&signature.key_name);
        if !key_path.is_file() {
            return Ok(SignatureStatus::KeyMissing(
                key_path.display().to_string(),
            ));
        }
        let pem = fs::read_to_string(&key_path)?;
        let key = parse_rsa_public_key(&pem)?;
        let compressed = read_range(&self.path, &self.control_range)?;
        verify_rsa_sha1(&key, &compressed, &signature.signature)?;
        Ok(SignatureStatus::Verified)
    }

    /// Stream the data member from the `.apk` and extract its entries into
    /// `staging` one by one.
    ///
    /// The compressed data member is decoded directly from the container on
    /// disk (`GzDecoder` over a bounded reader); regular file payloads are
    /// copied in 64 KiB blocks with [`io::copy`]. Neither the `.apk`, the
    /// decompressed tar nor any individual file is ever loaded into RAM.
    pub fn extract_data_to_staging(&self, staging: &Path) -> Result<ExtractionReport> {
        fs::create_dir_all(staging)?;
        let mut source = File::open(&self.path)?;
        source.seek(SeekFrom::Start(self.data_range.start as u64))?;
        let limited = source.take(self.data_range.len() as u64);
        let decoder = GzDecoder::new(limited);
        let stream = TarStream::new(decoder);
        extract_tar_stream(stream, staging)
    }
}

/// Streaming tar reader: yields one entry at a time without buffering payloads.
///
/// `next_entry` returns a [`StreamEntry`] whose [`Read`] implementation exposes
/// only the payload of that entry (bounded by its `size`). Unread payload and
/// tar padding are skipped lazily before the next header is read.
pub struct TarStream<R: Read> {
    reader: R,
    remaining: u64,
    padding: u64,
    long_name: Option<String>,
    long_link: Option<String>,
    pax: BTreeMap<String, String>,
    done: bool,
}

/// One entry yielded by [`TarStream`]. Its payload can be read as a stream via
/// the [`Read`] trait; reading past `size` returns EOF.
pub struct StreamEntry<'a, R: Read> {
    /// Entry path.
    pub name: String,
    /// Permission bits.
    pub mode: u32,
    /// Owner uid.
    pub uid: u32,
    /// Owner gid.
    pub gid: u32,
    /// Payload size in bytes.
    pub size: u64,
    /// Modification time (unix seconds).
    pub mtime: i64,
    /// Tar type flag (`0`, `5`, `2`, `1`, …).
    pub typeflag: u8,
    /// Link target for symlinks/hardlinks.
    pub linkname: String,
    reader: &'a mut R,
    remaining: &'a mut u64,
}

impl<R: Read> Read for StreamEntry<'_, R> {
    fn read(&mut self, buf: &mut [u8]) -> io::Result<usize> {
        if *self.remaining == 0 || buf.is_empty() {
            return Ok(0);
        }
        let limit = std::cmp::min(buf.len() as u64, *self.remaining) as usize;
        let read = self.reader.read(&mut buf[..limit])?;
        if read == 0 {
            return Err(io::Error::new(
                io::ErrorKind::UnexpectedEof,
                "payload tar truncado",
            ));
        }
        *self.remaining -= read as u64;
        Ok(read)
    }
}

impl<R: Read> TarStream<R> {
    /// Wrap a tar byte stream.
    pub fn new(reader: R) -> Self {
        Self {
            reader,
            remaining: 0,
            padding: 0,
            long_name: None,
            long_link: None,
            pax: BTreeMap::new(),
            done: false,
        }
    }

    fn finish_current(&mut self) -> Result<()> {
        if self.remaining > 0 {
            let mut sink = io::sink();
            let copied = io::copy(&mut (&mut self.reader).take(self.remaining), &mut sink)?;
            if copied != self.remaining {
                return Err(ApkError::Format("payload tar truncado".into()));
            }
            self.remaining = 0;
        }
        if self.padding > 0 {
            let mut pad = [0u8; 512];
            let len = self.padding as usize;
            self.reader.read_exact(&mut pad[..len])?;
            self.padding = 0;
        }
        Ok(())
    }

    /// Read the next entry header. Returns `None` at the end-of-archive marker.
    pub fn next_entry(&mut self) -> Result<Option<StreamEntry<'_, R>>> {
        if self.done {
            return Ok(None);
        }
        self.finish_current()?;
        loop {
            let mut block = [0u8; 512];
            let mut first = [0u8; 1];
            self.reader.read_exact(&mut first)?;
            if first[0] == 0 {
                block[0] = 0;
                let mut rest = [0u8; 511];
                match self.reader.read_exact(&mut rest) {
                    Ok(()) => {}
                    Err(e) if e.kind() == io::ErrorKind::UnexpectedEof => {
                        self.done = true;
                        return Ok(None);
                    }
                    Err(e) => return Err(e.into()),
                }
                block[1..].copy_from_slice(&rest);
                if block.iter().all(|&b| b == 0) {
                    self.done = true;
                    return Ok(None);
                }
            } else {
                block[0] = first[0];
                self.reader.read_exact(&mut block[1..])?;
            }
            let mut header = TarHeader::parse(&block)?;
            if matches!(header.typeflag, b'L' | b'K' | b'x' | b'g') {
                let payload = read_small_bytes(&mut self.reader, header.size)?;
                let pad = padding_for(header.size);
                if pad > 0 {
                    let mut discard = [0u8; 512];
                    self.reader.read_exact(&mut discard[..pad as usize])?;
                }
                match header.typeflag {
                    b'L' => self.long_name = Some(cstr_trim(&payload)),
                    b'K' => self.long_link = Some(cstr_trim(&payload)),
                    b'x' => self.pax.extend(parse_pax(&payload)),
                    b'g' => {}
                    _ => unreachable!(),
                }
                continue;
            }
            apply_overrides(
                &mut header,
                &mut self.long_name,
                &mut self.long_link,
                &mut self.pax,
            );
            self.remaining = header.size;
            self.padding = padding_for(header.size);
            let reader = &mut self.reader;
            let remaining = &mut self.remaining;
            return Ok(Some(StreamEntry {
                name: header.name,
                mode: header.mode,
                uid: header.uid,
                gid: header.gid,
                size: header.size,
                mtime: header.mtime,
                typeflag: header.typeflag,
                linkname: header.linkname,
                reader,
                remaining,
            }));
        }
    }
}

fn padding_for(size: u64) -> u64 {
    let rem = size % 512;
    if rem == 0 {
        0
    } else {
        512 - rem
    }
}

/// A signature key reference must be a bare basename inside the keys directory.
fn validate_key_name(key_name: &str) -> Result<()> {
    if key_name.is_empty()
        || key_name == "."
        || key_name == ".."
        || key_name.contains('/')
        || key_name.contains('\\')
        || key_name.chars().any(char::is_control)
    {
        return Err(ApkError::Signature(format!(
            "nombre de clave no permitido: {key_name:?}"
        )));
    }
    Ok(())
}

fn parse_signature(tar: &[u8]) -> Result<Option<ApkSignature>> {
    for entry in parse_tar(tar)? {
        if let Some(key_name) = entry.name.strip_prefix(".SIGN.RSA.") {
            return Ok(Some(ApkSignature {
                key_name: key_name.to_string(),
                signature: entry.data,
            }));
        }
    }
    Ok(None)
}

fn parse_control(tar: &[u8]) -> Result<ControlSection> {
    let entries = parse_tar(tar)?;
    let pkginfo_raw = entries
        .iter()
        .find(|entry| entry.name == ".PKGINFO")
        .ok_or_else(|| ApkError::Format("control sin .PKGINFO".into()))?;
    let text = String::from_utf8_lossy(&pkginfo_raw.data);
    let pkginfo = PkgInfo::parse(&text)
        .ok_or_else(|| ApkError::Format(".PKGINFO sin pkgname/pkgver".into()))?;
    Ok(ControlSection {
        pkginfo,
        scripts: Scripts::from_entries(&entries),
    })
}

/// Verify the RSA signature of an `APKINDEX.tar.gz` over its compressed data.
pub fn verify_index_signature(index_path: &Path, keys_dir: &Path) -> Result<SignatureStatus> {
    let raw = fs::read(index_path)?;
    let members = split_index_members(&raw)?;
    let Some(signature) = parse_signature(&members.signature_tar)? else {
        return Ok(SignatureStatus::Missing);
    };
    validate_key_name(&signature.key_name)?;
    let key_path = keys_dir.join(&signature.key_name);
    if !key_path.is_file() {
        return Ok(SignatureStatus::KeyMissing(
            key_path.display().to_string(),
        ));
    }
    let pem = fs::read_to_string(&key_path)?;
    let key = parse_rsa_public_key(&pem)?;
    verify_rsa_sha1(&key, &raw[members.data_compressed], &signature.signature)?;
    Ok(SignatureStatus::Verified)
}

/// Extract `APKINDEX` and `DESCRIPTION` from an `APKINDEX.tar.gz`.
pub fn read_index_text(index_path: &Path) -> Result<(String, Option<String>)> {
    let raw = fs::read(index_path)?;
    let members = split_index_members(&raw)?;
    let entries = parse_tar(&members.data_tar)?;
    let index = entries
        .iter()
        .find(|entry| entry.name == "APKINDEX")
        .ok_or_else(|| ApkError::Format("APKINDEX.tar.gz sin APKINDEX".into()))?;
    let description = entries
        .iter()
        .find(|entry| entry.name == "DESCRIPTION")
        .map(|entry| cstr_trim(&entry.data));
    Ok((
        String::from_utf8_lossy(&index.data).into_owned(),
        description,
    ))
}

fn parse_rsa_public_key(pem: &str) -> Result<RsaPublicKey> {
    if let Ok(key) = RsaPublicKey::from_public_key_pem(pem) {
        return Ok(key);
    }
    RsaPublicKey::from_pkcs1_pem(pem)
        .map_err(|e| ApkError::Signature(format!("clave pública RSA inválida: {e}")))
}

fn verify_rsa_sha1(key: &RsaPublicKey, data: &[u8], signature: &[u8]) -> Result<()> {
    let digest = Sha1::digest(data);
    let signature = signature.to_vec();
    key.verify(Pkcs1v15Sign::new::<Sha1>(), &digest, &signature)
        .map_err(|e| ApkError::Signature(format!("firma RSA/SHA-1 inválida: {e}")))
}

fn read_range(path: &Path, range: &Range<usize>) -> Result<Vec<u8>> {
    let mut file = File::open(path)?;
    file.seek(SeekFrom::Start(range.start as u64))?;
    let mut buffer = vec![0u8; range.len()];
    file.read_exact(&mut buffer)?;
    Ok(buffer)
}

fn parse_sha256_hex(text: &str) -> Option<[u8; 32]> {
    if text.len() != 64 {
        return None;
    }
    let mut out = [0u8; 32];
    for (index, pair) in text.as_bytes().chunks(2).enumerate() {
        let hi = (pair[0] as char).to_digit(16)?;
        let lo = (pair[1] as char).to_digit(16)?;
        out[index] = ((hi << 4) | lo) as u8;
    }
    Some(out)
}

/// Summary of a staging extraction.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct ExtractionReport {
    /// Regular files written.
    pub files: usize,
    /// Directories created.
    pub dirs: usize,
    /// Symbolic links created.
    pub symlinks: usize,
    /// Hard links created.
    pub hardlinks: usize,
    /// Special nodes skipped (devices, fifos).
    pub skipped_special: Vec<String>,
    /// Bytes written to regular files.
    pub bytes: u64,
}

/// Stream a tar archive into `dest`, enforcing path safety on every entry.
fn extract_tar_stream<R: Read>(mut stream: TarStream<R>, dest: &Path) -> Result<ExtractionReport> {
    let mut report = ExtractionReport::default();

    while let Some(mut entry) = stream.next_entry()? {
        let raw_name = entry.name.clone();
        if is_protected_path(&raw_name) {
            return Err(ApkError::Format(format!(
                "el paquete intenta sobrescribir una ruta crítica de TinyAlpine: {raw_name}"
            )));
        }
        let Some(target) = safe_join(dest, &raw_name) else {
            return Err(ApkError::Format(format!(
                "ruta insegura en tar (absoluta o con '..'): {raw_name}"
            )));
        };
        if !parents_are_safe(dest, &target) {
            return Err(ApkError::Format(format!(
                "ruta atraviesa un symlink existente: {raw_name}"
            )));
        }

        match entry.typeflag {
            b'5' => {
                if let Ok(meta) = fs::symlink_metadata(&target) {
                    if meta.file_type().is_symlink() {
                        let _ = fs::remove_file(&target);
                    }
                }
                fs::create_dir_all(&target)?;
                apply_metadata(&target, &TarHeader {
                    name: entry.name.clone(),
                    mode: entry.mode,
                    uid: entry.uid,
                    gid: entry.gid,
                    size: entry.size,
                    mtime: entry.mtime,
                    typeflag: entry.typeflag,
                    linkname: entry.linkname.clone(),
                });
                report.dirs += 1;
            }
            b'0' | 0 => {
                if let Some(parent) = target.parent() {
                    fs::create_dir_all(parent)?;
                }
                if let Ok(meta) = fs::symlink_metadata(&target) {
                    if meta.file_type().is_symlink() {
                        let _ = fs::remove_file(&target);
                    } else if meta.is_dir() {
                        let _ = fs::remove_dir_all(&target);
                    }
                }
                let mut out = File::create(&target)?;
                let copied = io::copy(&mut entry, &mut out)?;
                if copied != entry.size {
                    return Err(ApkError::Format(format!(
                        "payload truncado para {raw_name}"
                    )));
                }
                out.flush()?;
                drop(out);
                apply_metadata(&target, &TarHeader {
                    name: entry.name.clone(),
                    mode: entry.mode,
                    uid: entry.uid,
                    gid: entry.gid,
                    size: entry.size,
                    mtime: entry.mtime,
                    typeflag: entry.typeflag,
                    linkname: entry.linkname.clone(),
                });
                report.files += 1;
                report.bytes += copied;
            }
            b'2' => {
                if symlink_escapes(&raw_name, &entry.linkname) {
                    return Err(ApkError::Format(format!(
                        "symlink escapa del staging: {raw_name} -> {}",
                        entry.linkname
                    )));
                }
                if is_protected_symlink(&raw_name, &entry.linkname) {
                    return Err(ApkError::Format(format!(
                        "symlink apunta a ruta protegida: {raw_name} -> {}",
                        entry.linkname
                    )));
                }
                if let Some(parent) = target.parent() {
                    fs::create_dir_all(parent)?;
                }
                let _ = fs::remove_file(&target);
                std::os::unix::fs::symlink(&entry.linkname, &target)?;
                report.symlinks += 1;
            }
            b'1' => {
                if let Some(parent) = target.parent() {
                    fs::create_dir_all(parent)?;
                }
                let Some(link_target) = safe_join(dest, &entry.linkname) else {
                    return Err(ApkError::Format(format!(
                        "hardlink escapa del staging: {raw_name} -> {}",
                        entry.linkname
                    )));
                };
                if is_protected_path(&entry.linkname) {
                    return Err(ApkError::Format(format!(
                        "hardlink apunta a ruta protegida: {raw_name} -> {}",
                        entry.linkname
                    )));
                }
                let _ = fs::remove_file(&target);
                if parents_are_safe(dest, &link_target)
                    && link_target.exists()
                    && fs::hard_link(&link_target, &target).is_ok()
                {
                    report.hardlinks += 1;
                } else {
                    report.skipped_special.push(raw_name);
                }
            }
            _ => report.skipped_special.push(raw_name),
        }
    }

    Ok(report)
}

fn read_small_bytes<R: Read>(reader: &mut R, size: u64) -> Result<Vec<u8>> {
    const MAX_META: u64 = 1024 * 1024;
    if size > MAX_META {
        return Err(ApkError::Format("metadato tar demasiado grande".into()));
    }
    let mut buffer = vec![0u8; size as usize];
    reader.read_exact(&mut buffer)?;
    Ok(buffer)
}

fn apply_metadata(path: &Path, header: &TarHeader) {
    use std::os::unix::fs::PermissionsExt;
    let _ = fs::set_permissions(path, fs::Permissions::from_mode(header.mode & 0o7777));
    let _ = std::os::unix::fs::chown(path, Some(header.uid), Some(header.gid));
}

/// Join a tar entry path onto `dest`, rejecting absolute paths and any `..`
/// component. Returns `None` for empty or escaping paths.
pub fn safe_join(dest: &Path, raw: &str) -> Option<PathBuf> {
    let mut out = dest.to_path_buf();
    let mut any = false;
    for component in Path::new(raw).components() {
        match component {
            Component::Normal(part) => {
                out.push(part);
                any = true;
            }
            Component::CurDir => {}
            Component::ParentDir | Component::RootDir | Component::Prefix(_) => return None,
        }
    }
    if any {
        Some(out)
    } else {
        None
    }
}

/// Normalize a relative tar path (`.` components removed) or return `None` when
/// it is absolute or contains `..`.
pub fn normalize_relative(raw: &str) -> Option<String> {
    let mut parts: Vec<String> = Vec::new();
    for component in Path::new(raw).components() {
        match component {
            Component::Normal(part) => parts.push(part.to_string_lossy().into_owned()),
            Component::CurDir => {}
            Component::ParentDir | Component::RootDir | Component::Prefix(_) => return None,
        }
    }
    if parts.is_empty() {
        None
    } else {
        Some(parts.join("/"))
    }
}

/// Paths inside a package that must never be shipped by a SquashFS layer:
/// TinyAlpine owns modprobe and its module exclusion/blacklist configuration.
pub const PROTECTED_PATHS: &[&str] = &[
    "sbin/modprobe",
    "usr/lib/kmod/modprobe",
    "etc/tinyalpine/module-exclusions.conf",
    "etc/modprobe.d/tinyalpine-blacklist.conf",
];

/// True when `raw` refers to one of TinyAlpine's protected modprobe paths.
///
/// The staging tree is mounted at `/`, so an absolute target (`/sbin/modprobe`)
/// is the same path as its relative form and is normalized the same way.
pub fn is_protected_path(raw: &str) -> bool {
    let raw = raw.strip_prefix('/').unwrap_or(raw);
    match normalize_relative(raw) {
        Some(path) => PROTECTED_PATHS.iter().any(|protected| *protected == path),
        None => false,
    }
}

/// Resolve a symlink target relative to the symlink's own entry path.
///
/// Returns the normalized path inside the staging root (`None` when the link
/// is absolute, malformed, or escapes the root with `..`).
pub fn resolve_link_path(entry_path: &str, linkname: &str) -> Option<String> {
    if linkname.is_empty() || linkname.starts_with('/') || linkname.contains('\0') {
        return None;
    }
    let normalized = normalize_relative(entry_path)?;
    let mut stack: Vec<&str> = Vec::new();
    let mut parts: Vec<&str> = normalized.split('/').collect();
    if !parts.is_empty() {
        parts.pop();
    }
    stack.extend(parts);
    for component in Path::new(linkname).components() {
        match component {
            Component::Normal(part) => stack.push(part.to_str()?),
            Component::CurDir => {}
            Component::ParentDir => {
                stack.pop()?;
            }
            Component::RootDir | Component::Prefix(_) => return None,
        }
    }
    if stack.is_empty() {
        None
    } else {
        Some(stack.join("/"))
    }
}

/// True when a symlink entry at `entry_path` pointing to `linkname` would
/// escape the staging root: a relative target that climbs above the root with
/// `..`.
///
/// Absolute targets are **not** escapes: the staging tree is mounted at `/`
/// when the image is used (a package link like `etc/ssl1.1/cert.pem ->
/// /etc/ssl/cert.pem` resolves inside the merged root), so they are kept as
/// written. `is_protected_symlink` still rejects absolute targets that point
/// at TinyAlpine's protected paths.
pub fn symlink_escapes(entry_path: &str, linkname: &str) -> bool {
    if linkname.starts_with('/') {
        return false;
    }
    resolve_link_path(entry_path, linkname).is_none()
}

/// True when a symlink at `entry_path` resolves to one of TinyAlpine's
/// protected modprobe paths (relative targets are resolved first).
pub fn is_protected_symlink(entry_path: &str, linkname: &str) -> bool {
    if is_protected_path(linkname) {
        return true;
    }
    match resolve_link_path(entry_path, linkname) {
        Some(resolved) => is_protected_path(&resolved),
        None => false,
    }
}

fn parents_are_safe(dest: &Path, target: &Path) -> bool {
    let Ok(relative) = target.strip_prefix(dest) else {
        return false;
    };
    let mut current = dest.to_path_buf();
    let components: Vec<_> = relative.components().collect();
    for component in components.iter().take(components.len().saturating_sub(1)) {
        if let Component::Normal(part) = component {
            current.push(part);
            if let Ok(meta) = fs::symlink_metadata(&current) {
                if meta.file_type().is_symlink() {
                    return false;
                }
            }
        }
    }
    true
}

/// One file entry from `/lib/apk/db/installed`.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct InstalledFile {
    /// Absolute path (union of `F:` and `R:`).
    pub path: String,
    /// True for a directory (`F:` without `R:`).
    pub is_dir: bool,
    /// `Z:` checksum.
    pub checksum: Option<Checksum>,
    /// `a:`/`M:` metadata.
    pub mode: Option<FileMode>,
}

/// `uid:gid:mode` metadata from apk's installed database.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct FileMode {
    /// Owner uid.
    pub uid: u32,
    /// Owner gid.
    pub gid: u32,
    /// Mode bits (octal decoded).
    pub mode: u32,
}

impl FileMode {
    /// Parse `uid:gid:mode` with `mode` in octal.
    pub fn parse(text: &str) -> Option<Self> {
        let mut parts = text.split(':');
        let uid = parts.next()?.parse().ok()?;
        let gid = parts.next()?.parse().ok()?;
        let mode = u32::from_str_radix(parts.next()?.trim(), 8).ok()?;
        Some(Self { uid, gid, mode })
    }
}

/// One package entry from `/lib/apk/db/installed`.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct InstalledEntry {
    /// `C:`
    pub checksum: Option<Checksum>,
    /// `P:`
    pub name: String,
    /// `V:`
    pub version: Option<AlpineVersion>,
    /// `S:`
    pub size: u64,
    /// `I:`
    pub installed_size: u64,
    /// `q:`
    pub replaces_priority: Option<u32>,
    /// `r:`
    pub replaces: Vec<String>,
    /// Flattened `F:`/`R:` tree.
    pub files: Vec<InstalledFile>,
}

#[derive(Default)]
struct InstalledBuilder {
    checksum: Option<Checksum>,
    name: String,
    version: Option<AlpineVersion>,
    size: u64,
    installed_size: u64,
    replaces_priority: Option<u32>,
    replaces: Vec<String>,
    files: Vec<InstalledFile>,
}

impl InstalledBuilder {
    fn finish(self) -> Option<InstalledEntry> {
        if self.name.is_empty() {
            return None;
        }
        Some(InstalledEntry {
            checksum: self.checksum,
            name: self.name,
            version: self.version,
            size: self.size,
            installed_size: self.installed_size,
            replaces_priority: self.replaces_priority,
            replaces: self.replaces,
            files: self.files,
        })
    }
}

/// Parse an apk installed database (`/lib/apk/db/installed`).
pub fn parse_installed_db(text: &str) -> Vec<InstalledEntry> {
    let mut entries = Vec::new();
    let mut builder = InstalledBuilder::default();
    let mut current_dir = String::new();
    let mut last_file: Option<usize> = None;

    for raw_line in text.lines() {
        let line = raw_line.trim_end_matches('\r');
        if line.is_empty() {
            if let Some(entry) = core::mem::take(&mut builder).finish() {
                entries.push(entry);
            }
            current_dir.clear();
            last_file = None;
            continue;
        }
        let Some((code, value)) = split_code(line) else {
            continue;
        };
        match code {
            'C' => builder.checksum = Checksum::parse(value),
            'P' => builder.name = value.to_string(),
            'V' => builder.version = Some(AlpineVersion::parse(value)),
            'S' => builder.size = value.parse().unwrap_or(0),
            'I' => builder.installed_size = value.parse().unwrap_or(0),
            'q' => builder.replaces_priority = value.parse().ok(),
            'r' => builder.replaces.push(value.to_string()),
            'F' => {
                current_dir = value.trim_matches('/').to_string();
                builder.files.push(InstalledFile {
                    path: format!("/{current_dir}"),
                    is_dir: true,
                    checksum: None,
                    mode: None,
                });
                last_file = Some(builder.files.len() - 1);
            }
            'R' => {
                let path = if current_dir.is_empty() {
                    format!("/{value}")
                } else {
                    format!("/{current_dir}/{value}")
                };
                builder.files.push(InstalledFile {
                    path,
                    is_dir: false,
                    checksum: None,
                    mode: None,
                });
                last_file = Some(builder.files.len() - 1);
            }
            'Z' => {
                if let Some(index) = last_file {
                    builder.files[index].checksum = Checksum::parse(value);
                }
            }
            'a' | 'M' => {
                if let Some(index) = last_file {
                    builder.files[index].mode = FileMode::parse(value);
                }
            }
            _ => {}
        }
    }

    if let Some(entry) = builder.finish() {
        entries.push(entry);
    }
    entries
}

fn split_code(line: &str) -> Option<(char, &str)> {
    let mut chars = line.chars();
    let code = chars.next()?;
    if chars.next()? != ':' {
        return None;
    }
    Some((code, chars.as_str()))
}

#[cfg(test)]
mod tests {
    use super::*;
    use flate2::write::GzEncoder;
    use flate2::Compression;

    fn gzip(data: &[u8]) -> Vec<u8> {
        let mut encoder = GzEncoder::new(Vec::new(), Compression::default());
        encoder.write_all(data).unwrap();
        encoder.finish().unwrap()
    }

    #[test]
    fn splits_concatenated_gzip_members() {
        let mut joined = gzip(b"signature-member");
        joined.extend(gzip(b"data-member"));
        let split = split_index_members(&joined).unwrap();
        assert_eq!(split.signature_tar, b"signature-member");
        assert_eq!(split.data_tar, b"data-member");
        assert_eq!(split.signature_compressed.start, 0);
        assert_eq!(split.data_compressed.end, joined.len());
    }

    #[test]
    fn detects_corrupt_gzip_crc() {
        let mut member = gzip(b"payload");
        let last = member.len() - 8;
        member[last] ^= 0xff;
        assert!(matches!(
            decode_gzip_member(&member, 0),
            Err(ApkError::Checksum(_))
        ));
    }

    #[test]
    fn parses_real_pkginfo() {
        let text = "\
# Generated by abuild
pkgname = zlib
pkgver = 1.4-r0
pkgdesc = A compression/decompression Library
url = https://zlib.net/
size = 108376
arch = x86_64
origin = zlib
commit = b2950bb0ed4be3c96c018350a4d1848316bf211c
maintainer = Natanael Copa <ncopa@alpinelinux.org>
license = Zlib
provides = so:libz.so.1=1.4
depend = so:libc.musl-x86_64.so.1
datahash = 770e5eadd4759c3a26aa8e5f55aa45084f435ce02ea3fbe7e3dbebb343c45533";
        let info = PkgInfo::parse(text).unwrap();
        assert_eq!(info.pkgname, "zlib");
        assert_eq!(info.pkgver.as_str(), "1.4-r0");
        assert_eq!(info.provides.len(), 1);
        assert_eq!(info.depend.len(), 1);
        assert!(info.datahash.is_some());
    }

    #[test]
    fn parses_baselayout_metadata() {
        let text = "\
pkgname = alpine-baselayout
pkgver = 3.8.0-r0
replaces_priority = 1000
depend = alpine-baselayout-data=3.8.0-r0
depend = /bin/sh
datahash = 2cef5183afbeeba5463c0c3962e5eeac2d222e68ed01c4567dea697a290e8342";
        let info = PkgInfo::parse(text).unwrap();
        assert_eq!(info.replaces_priority, Some(1000));
        assert_eq!(info.depend.len(), 2);
        assert_eq!(info.depend[1].name.namespace(), "path");
    }

    #[test]
    fn file_mode_parses_octal() {
        let mode = FileMode::parse("0:0:755").unwrap();
        assert_eq!(mode.uid, 0);
        assert_eq!(mode.gid, 0);
        assert_eq!(mode.mode, 0o755);
    }

    fn tar_block(name: &str, size: usize, mode: u32, typeflag: u8) -> [u8; 512] {
        let mut block = [0u8; 512];
        let name_bytes = name.as_bytes();
        block[..name_bytes.len()].copy_from_slice(name_bytes);
        let mode_text = format!("{mode:07o}\0");
        block[100..108].copy_from_slice(mode_text.as_bytes());
        let size_text = format!("{size:011o}\0");
        block[124..136].copy_from_slice(size_text.as_bytes());
        block[156] = typeflag;
        block[257..263].copy_from_slice(b"ustar\0");
        block[263..265].copy_from_slice(b"00");
        block
    }

    #[test]
    fn parses_in_memory_tar() {
        let mut blob = Vec::new();
        blob.extend_from_slice(&tar_block(".PKGINFO", 6, 0o644, b'0'));
        blob.extend_from_slice(b"hello\n");
        blob.extend_from_slice(&[0u8; 506]);
        blob.extend_from_slice(&[0u8; 1024]);
        let entries = parse_tar(&blob).unwrap();
        assert_eq!(entries.len(), 1);
        assert_eq!(entries[0].name, ".PKGINFO");
        assert_eq!(entries[0].data, b"hello\n");
    }

    #[test]
    fn safe_join_rejects_traversal() {
        let dest = Path::new("/staging");
        assert_eq!(
            safe_join(dest, "./usr/bin/foo"),
            Some(PathBuf::from("/staging/usr/bin/foo"))
        );
        assert_eq!(safe_join(dest, "../etc/passwd"), None);
        assert_eq!(safe_join(dest, "/etc/passwd"), None);
    }

    #[test]
    fn parses_installed_db_tree() {
        let text = "\
C:Q1qDG2JUDatFRrLWszVx3sU+o38Qo=
P:zlib
V:1.4-r0
S:56759
I:108376
F:usr
M:0:0:755
F:usr/lib
M:0:0:755
R:libz.so.1
Z:Q1qDG2JUDatFRrLWszVx3sU+o38Qo=
a:0:0:777
R:libz.so.1.4
Z:Q1qDG2JUDatFRrLWszVx3sU+o38Qo=
a:0:0:755";
        let entries = parse_installed_db(text);
        assert_eq!(entries.len(), 1);
        assert_eq!(entries[0].name, "zlib");
        assert_eq!(entries[0].files.len(), 4);
        assert!(entries[0].files[0].is_dir);
        assert_eq!(entries[0].files[2].path, "/usr/lib/libz.so.1");
        assert_eq!(entries[0].files[2].mode.unwrap().mode, 0o777);
    }
}
