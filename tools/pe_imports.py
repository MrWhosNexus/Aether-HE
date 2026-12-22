"""List the DLLs a Windows PE file imports (stdlib only; never runs the file).

    python tools/pe_imports.py rust/target/release/aether-he.exe [--fail-on PATTERN ...]

Covers the normal and delay-load import tables. With --fail-on, exits 1 if any
imported DLL name matches one of the (case-insensitive, fnmatch) patterns, e.g.
    --fail-on "vcruntime*" "api-ms-win-crt-*" "msvcp*" "ucrtbase.dll"
"""
import fnmatch
import struct
import sys


def _sections(d, nt, nsec, optsize):
    base = nt + 24 + optsize
    out = []
    for i in range(nsec):
        vsize, va, rsize, raw = struct.unpack_from("<IIII", d, base + i * 40 + 8)
        out.append((va, max(vsize, rsize), raw))
    return out


def _rva(secs, rva):
    for va, size, raw in secs:
        if va <= rva < va + size:
            return rva - va + raw
    raise ValueError(f"RVA {rva:#x} not in any section")


def _cstr(d, off):
    return d[off:d.index(b"\0", off)].decode("ascii", "replace")


def imports(path):
    d = open(path, "rb").read()
    nt = struct.unpack_from("<I", d, 0x3C)[0]
    if d[nt:nt + 4] != b"PE\0\0":
        raise ValueError("not a PE file")
    nsec, = struct.unpack_from("<H", d, nt + 6)
    optsize, = struct.unpack_from("<H", d, nt + 20)
    opt = nt + 24
    magic, = struct.unpack_from("<H", d, opt)
    dd = opt + (112 if magic == 0x20B else 96)  # data directories
    secs = _sections(d, nt, nsec, optsize)
    found = {"import": [], "delay": []}
    rva, size = struct.unpack_from("<II", d, dd + 8 * 1)
    if rva:
        off = _rva(secs, rva)
        while True:
            name_rva = struct.unpack_from("<I", d, off + 12)[0]
            if not name_rva:
                break
            found["import"].append(_cstr(d, _rva(secs, name_rva)))
            off += 20
    rva, size = struct.unpack_from("<II", d, dd + 8 * 13)
    if rva:
        off = _rva(secs, rva)
        while True:
            attrs, name_rva = struct.unpack_from("<II", d, off)[0:2]
            if not name_rva:
                break
            found["delay"].append(_cstr(d, _rva(secs, name_rva)))
            off += 32
    return found


def main(argv):
    if not argv:
        print(__doc__)
        return 2
    path, pats = argv[0], []
    if "--fail-on" in argv:
        pats = [p.lower() for p in argv[argv.index("--fail-on") + 1:]]
    found = imports(path)
    for kind, names in found.items():
        for n in sorted(set(names), key=str.lower):
            print(f"{kind:7} {n}")
    bad = [n for names in found.values() for n in names
           if any(fnmatch.fnmatch(n.lower(), p) for p in pats)]
    if bad:
        print("FORBIDDEN:", ", ".join(sorted(set(bad))))
        return 1
    return 0


if __name__ == "__main__":
    sys.exit(main(sys.argv[1:]))
