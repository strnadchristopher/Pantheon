#!/usr/bin/env python3
"""Unwrap the fork's JetBrains Mono WOFF2 into SFNT using system FreeType."""
import ctypes as c
from ctypes.util import find_library
from pathlib import Path
import sys


def unwrap(source):
    library = find_library("freetype")
    if not library:
        raise RuntimeError("FreeType with WOFF2 support is required")
    ft = c.CDLL(library)
    ptr = c.c_void_p
    ft.FT_Init_FreeType.argtypes = [c.POINTER(ptr)]
    ft.FT_New_Memory_Face.argtypes = [ptr, ptr, c.c_long, c.c_long, c.POINTER(ptr)]
    ft.FT_Load_Sfnt_Table.argtypes = [ptr, c.c_ulong, c.c_long, ptr, c.POINTER(c.c_ulong)]
    ft.FT_Done_Face.argtypes = [ptr]
    ft.FT_Done_FreeType.argtypes = [ptr]
    data = c.create_string_buffer(source)
    library_handle, face = ptr(), ptr()
    if ft.FT_Init_FreeType(c.byref(library_handle)):
        raise RuntimeError("FreeType initialization failed")
    try:
        if ft.FT_New_Memory_Face(library_handle, data, len(source), 0, c.byref(face)):
            raise RuntimeError("FreeType could not open the bundled WOFF2")
        try:
            length = c.c_ulong()
            if ft.FT_Load_Sfnt_Table(face, 0, 0, None, c.byref(length)) or not 0 < length.value <= 4 << 20:
                raise RuntimeError("Could not measure the reconstructed SFNT")
            out = c.create_string_buffer(length.value)
            if ft.FT_Load_Sfnt_Table(face, 0, 0, out, c.byref(length)):
                raise RuntimeError("Could not read the reconstructed SFNT")
            data = out.raw[:length.value]
            if data[:4] not in (b"\x00\x01\x00\x00", b"OTTO"):
                raise RuntimeError("FreeType did not expose an SFNT file")
            return data
        finally:
            ft.FT_Done_Face(face)
    finally:
        ft.FT_Done_FreeType(library_handle)


if __name__ == "__main__":
    source, destination = map(Path, sys.argv[1:])
    content = unwrap(source.read_bytes())
    with destination.open("xb") as file:
        file.write(content)
