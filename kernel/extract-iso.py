#!/usr/bin/env python3
# SPDX-License-Identifier: GPL-3.0-or-later
#
# extract-iso.py - Extract the contents of a Tiny Core CorePure64 ISO9660
# image without requiring root privileges or loop mounts.
#
# TinyAlpine project (Domain A / kernel). Part of the Tinycore audit toolkit.
#
# Usage:
#   python3 extract-iso.py <image.iso> <output-directory>
#
# Requires: pycdlib (pip install pycdlib, or use a venv).
#
# We deliberately avoid `mount -o loop` so the audit can run as an
# unprivileged user and never touches the host filesystem.

import os
import sys

try:
    import pycdlib
except ImportError:
    sys.stderr.write(
        "error: pycdlib is required; create a venv and `pip install pycdlib`\n"
    )
    sys.exit(1)


def walk(iso, iso_path, rr_path):
    """Yield (iso_path, rr_path, size) for every file, recursively.

    iso_path is the raw ISO9660 path (with ;1 version suffixes) needed by
    pycdlib for extraction; rr_path is the Rock Ridge name accumulated from
    the root so nested files keep their real directory layout.
    """
    for child in iso.list_children(iso_path=iso_path):
        if child is None:
            continue
        name = child.file_identifier().decode("utf-8", "replace")
        if name in (".", "..", ""):
            continue
        full = iso_path.rstrip("/") + "/" + name
        rr = child.rock_ridge
        try:
            rrname = rr.name().decode("utf-8", "replace") if rr else name
            if rrname in (".", ".."):
                continue
        except Exception:
            rrname = name
        child_rr = rr_path.rstrip("/") + "/" + rrname
        if child.is_dir():
            yield from walk(iso, full, child_rr)
        else:
            yield full, child_rr, child.get_data_length()


def main(argv):
    if len(argv) != 3:
        sys.stderr.write("usage: extract-iso.py <image.iso> <outdir>\n")
        return 2
    iso_path, outdir = argv[1], argv[2]
    iso = pycdlib.PyCdlib()
    iso.open(iso_path)
    try:
        for full, rrname, size in walk(iso, "/", ""):
            local_p = os.path.join(outdir, rrname.lstrip("/"))
            os.makedirs(os.path.dirname(local_p) or outdir, exist_ok=True)
            iso.get_file_from_iso(local_path=local_p, iso_path=full)
            print("%-12d %s" % (os.path.getsize(local_p), rrname))
    finally:
        iso.close()
    return 0


if __name__ == "__main__":
    sys.exit(main(sys.argv))
