"""Lossless capture of a measured X11 client over an isolated compositor output."""
import struct
import subprocess

PNG = b"\x89PNG\r\n\x1a\n"


class CaptureError(RuntimeError):
    pass


def png_format(data):
    if len(data) < 33 or data[:8] != PNG or data[12:16] != b"IHDR":
        raise CaptureError("The capture command did not produce a PNG")
    width, height, depth, mode = struct.unpack(">IIBB", data[16:26])
    if min(width, height) <= 0:
        raise CaptureError("Invalid PNG dimensions")
    return (width, height), depth, mode


def crop_box(output, root, client):
    left, top, width, height = client
    if output != root:
        raise CaptureError("Compositor output and X11 root differ in size; a 1:1 output is required")
    if min(left, top) < 0 or min(width, height) <= 0 or left + width > root[0] or top + height > root[1]:
        raise CaptureError("The X11 client is clipped by the compositor output")
    return f"{width}x{height}+{left}+{top}"


def check_pixels(rgba, size):
    if len(rgba) != size[0] * size[1] * 4:
        raise CaptureError("Unexpected decoded pixel count")
    if not any(rgba[3::4]):
        raise CaptureError("Compositor capture is fully transparent")
    if rgba == rgba[:4] * (len(rgba) // 4):
        raise CaptureError("Capture is a single color; compositor capture may be required")


def screenshot(path, viewport, window, geometry, compositor=None):
    root, client = geometry()
    if tuple(client[2:]) != tuple(viewport):
        raise CaptureError("Measured X11 client and GPUI viewport disagree")

    if compositor:
        output = subprocess.check_output(compositor, timeout=10)
        size, depth, mode = png_format(output)
        if depth != 8 or mode not in (2, 6):
            raise CaptureError("Compositor capture must be 8-bit RGB or straight RGBA")
        crop = crop_box(size, root, client)
        # Straight RGBA is retained for a capture source that supplies alpha.
        fmt = "PNG32" if mode == 6 else "PNG24"
        subprocess.run(["magick", "png:-", "-crop", crop, "+repage", "-depth", "8",
                        "-strip", f"{fmt}:{path}"], input=output, check=True, timeout=10)
    else:
        subprocess.run(["magick", "import", "-silent", "-window", hex(window), "-depth", "8",
                        "-strip", f"PNG24:{path}"], check=True, timeout=10)

    data = path.read_bytes()
    size, depth, mode = png_format(data)
    if size != tuple(viewport) or depth != 8 or mode not in (2, 6):
        raise CaptureError("Captured client does not match the requested logical viewport")
    if (root, client) != geometry():
        raise CaptureError("X11 geometry changed during capture")
    rgba = subprocess.check_output(["magick", str(path), "-depth", "8", "RGBA:-"], timeout=10)
    check_pixels(rgba, viewport)
    return data
