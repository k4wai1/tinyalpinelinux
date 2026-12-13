#!/usr/bin/env python3
# SPDX-License-Identifier: GPL-3.0-or-later
"""Auditoría del formato de paquetes Alpine (.apk v2 / APKINDEX.tar.gz).

Reproduce, sin dependencias externas (sólo stdlib), los hallazgos de
`docs/reports/REPORT-002-alpine-apk-bridge.md`:

  * split de un contenedor en sus miembros gzip concatenados;
  * layout de APKINDEX.tar.gz (2 miembros) y .apk (3 miembros);
  * checksum de paquete C:  = Q1 + base64(sha1(control comprimido));
  * checksum de fichero Z:  = Q1 + base64(sha1(contenido));
  * datahash de .PKGINFO    = sha256(datos comprimidos);
  * verificación de firma RSA-4096/SHA-1 sobre el stream de datos/control
    comprimido (delegada a `openssl dgst -sha1 -verify`).

Uso:
  apk-inspect.py apk   <fichero.apk>        [clave.pub]
  apk-inspect.py index <APKINDEX.tar.gz>    [clave.pub]

Este script NO forma parte del binario; es herramienta de auditoría.
"""

import base64
import hashlib
import io
import subprocess
import sys
import tarfile
import tempfile
import zlib


def split_gzip_members(raw: bytes):
    """Devuelve [(compressed_bytes, uncompressed_bytes), ...] por miembro gzip."""
    out = []
    off = 0
    while off < len(raw):
        d = zlib.decompressobj(31)  # 31 = gzip wrapper
        data = d.decompress(raw[off:]) + d.flush()
        consumed = len(raw) - off - len(d.unused_data)
        if consumed <= 0:
            break
        out.append((raw[off:off + consumed], data))
        off += consumed
    return out


def tar_members(blob: bytes):
    """Lista [(name, bytes)] de un tar en memoria."""
    tf = tarfile.open(fileobj=io.BytesIO(blob))
    return [(m.name, tf.extractfile(m).read() if m.isfile() else b"") for m in tf.getmembers()]


def apk_checksum(text: str):
    """Decodifica 'Q1'+base64(sha1) -> bytes del digest."""
    if not text or text[0] != "Q":
        return None
    return base64.b64decode(text[2:])


def inspect_apk(path: str, pubkey: str = None):
    raw = open(path, "rb").read()
    members = split_gzip_members(raw)
    print(f"[*] {path}")
    print(f"    miembros gzip: {len(members)}  (esperado 3 para .apk v2)")
    for i, (comp, _) in enumerate(members):
        print(f"      - miembro {i}: comprimido={len(comp)} B")

    sig_members = tar_members(members[0][1])
    for name, blob in sig_members:
        print(f"    firma: {name} ({len(blob)} B)")

    ctrl = dict(tar_members(members[1][1]))
    pkginfo_raw = ctrl.get(".PKGINFO", b"")
    scripts = [n for n in ctrl if n.startswith(".") and n != ".PKGINFO"]
    print(f"    control: .PKGINFO={len(pkginfo_raw)} B, scripts={scripts}")

    fields = {}
    for line in pkginfo_raw.decode(errors="replace").splitlines():
        if "=" in line and not line.startswith("#"):
            k, v = line.split("=", 1)
            fields.setdefault(k.strip(), []).append(v.strip())

    # C: se calcula como sha1 del stream de control COMPRIMIDO.
    c_calc = "Q1" + base64.b64encode(hashlib.sha1(members[1][0]).digest()).decode()
    # datahash = sha256 del stream de datos COMPRIMIDO.
    data_hash = hashlib.sha256(members[2][0]).hexdigest()
    declared = fields.get("datahash", [""])[0]
    print(f"    C (control comprimido)  = {c_calc}")
    print(f"    datahash calculado       = {data_hash}")
    print(f"    datahash declarado       = {declared}  -> {'OK' if data_hash == declared else 'MISMATCH'}")

    data_members = tar_members(members[2][1])
    print(f"    ficheros en data.tar: {len(data_members)}")

    if pubkey:
        with tempfile.NamedTemporaryFile() as sigf:
            sigf.write(sig_members[0][1])
            sigf.flush()
            with tempfile.NamedTemporaryFile() as ctrlf:
                ctrlf.write(members[1][0])
                ctrlf.flush()
                r = subprocess.run(
                    ["openssl", "dgst", "-sha1", "-verify", pubkey,
                     "-signature", sigf.name, ctrlf.name],
                    capture_output=True, text=True,
                )
                print(f"    firma (sha1/control comprimido): {r.stdout.strip() or r.stderr.strip()}")


def inspect_index(path: str, pubkey: str = None):
    raw = open(path, "rb").read()
    members = split_gzip_members(raw)
    print(f"[*] {path}")
    print(f"    miembros gzip: {len(members)}  (esperado 2 para APKINDEX.tar.gz)")
    sig_members = tar_members(members[0][1])
    for name, blob in sig_members:
        print(f"    firma: {name} ({len(blob)} B)")
    entries = dict(tar_members(members[1][1]))
    desc = entries.get("DESCRIPTION", b"").decode(errors="replace").strip()
    index_text = entries.get("APKINDEX", b"").decode(errors="replace")
    records = [r for r in index_text.split("\n\n") if r.strip()]
    print(f"    DESCRIPTION: {desc}")
    print(f"    paquetes en APKINDEX: {len(records)}")
    codes = sorted({line.split(":", 1)[0] for line in index_text.splitlines() if ":" in line})
    print(f"    códigos de campo: {' '.join(codes)}")
    if pubkey:
        with tempfile.NamedTemporaryFile() as sigf:
            sigf.write(sig_members[0][1])
            sigf.flush()
            with tempfile.NamedTemporaryFile() as dataf:
                dataf.write(members[1][0])
                dataf.flush()
                r = subprocess.run(
                    ["openssl", "dgst", "-sha1", "-verify", pubkey,
                     "-signature", sigf.name, dataf.name],
                    capture_output=True, text=True,
                )
                print(f"    firma (sha1/datos comprimidos): {r.stdout.strip() or r.stderr.strip()}")


def main(argv):
    if len(argv) < 3 or argv[1] not in ("apk", "index"):
        print(__doc__)
        return 2
    kind, path = argv[1], argv[2]
    pubkey = argv[3] if len(argv) > 3 else None
    if kind == "apk":
        inspect_apk(path, pubkey)
    else:
        inspect_index(path, pubkey)
    return 0


if __name__ == "__main__":
    sys.exit(main(sys.argv))
