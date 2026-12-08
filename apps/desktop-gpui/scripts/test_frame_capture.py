import struct
import sys
from pathlib import Path
import tempfile
import unittest
import zlib

from frame_capture import CaptureError, check_pixels, crop_box, screenshot

sys.path.insert(0, str(Path(__file__).resolve().parents[3]))
from hermes_platform.resolver import locate_command  # noqa: E402


def rgba_png(width, height, bytes_):
    def chunk(tag, payload):
        span = tag + payload
        return struct.pack(">I", len(payload)) + span + struct.pack(">I", zlib.crc32(span))
    scanlines = b"".join(b"\0" + bytes_[offset:offset + width * 4]
                         for offset in range(0, len(bytes_), width * 4))
    return (b"\x89PNG\r\n\x1a\n" + chunk(b"IHDR", struct.pack(">IIBBBBB", width, height, 8, 6, 0, 0, 0))
            + chunk(b"IDAT", zlib.compress(scanlines)) + chunk(b"IEND", b""))


class FrameCaptureTests(unittest.TestCase):
    def test_measured_crop_rejects_rescaling_and_clipping(self):
        self.assertEqual(crop_box((1300, 900), (1300, 900), (10, 20, 1280, 860)), "1280x860+10+20")
        with self.assertRaises(CaptureError):
            crop_box((2600, 1800), (1300, 900), (10, 20, 1280, 860))
        with self.assertRaises(CaptureError):
            crop_box((1300, 900), (1300, 900), (21, 20, 1280, 860))

    def test_blank_or_transparent_capture_fails(self):
        with self.assertRaises(CaptureError):
            check_pixels(bytes([0, 0, 0, 255] * 16), (4, 4))
        with self.assertRaises(CaptureError):
            check_pixels(bytes([0, 255, 0, 0, 0, 0, 0, 0]), (2, 1))

    @unittest.skipUnless(locate_command("magick").found, "ImageMagick 7 required")
    def test_compositor_argv_crops_pixels_without_resampling(self):
        target = Path(__file__).resolve().parent.parent / "target"
        target.mkdir(exist_ok=True)
        with tempfile.TemporaryDirectory(dir=target) as td:
            directory = Path(td)
            source = directory / "output.png"
            source.write_bytes(rgba_png(3, 1, bytes([
                10, 20, 30, 255, 42, 51, 60, 127, 75, 80, 90, 255
            ])))
            argv = [sys.executable, "-c", "import sys; sys.stdout.buffer.write(open(sys.argv[1], 'rb').read())", str(source)]
            result = screenshot(directory / "client.png", (2, 1), 0, lambda: ((3, 1), (1, 0, 2, 1)), argv)
            self.assertEqual(result[25], 6)  # RGB plus straight alpha
            import subprocess
            raw = subprocess.check_output(["magick", str(directory / "client.png"), "-depth", "8", "RGBA:-"])
            self.assertEqual(raw, bytes([42, 51, 60, 127, 75, 80, 90, 255]))


if __name__ == "__main__":
    unittest.main()
