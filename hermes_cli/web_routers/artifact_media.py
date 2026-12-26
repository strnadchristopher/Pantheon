"""Bounded, on-demand sidebar previews. Only accepts bytes from the authorized file reader."""
import base64
import subprocess
import tempfile
import threading
from pathlib import Path

from fastapi import HTTPException


_slots = threading.BoundedSemaphore(2)
# Never let format probing select a playlist, concat script or image sequence.
_formats = {
    '.mp4': 'mov', '.m4v': 'mov', '.mov': 'mov', '.webm': 'matroska',
    '.mkv': 'matroska', '.avi': 'avi', '.png': 'png_pipe', '.jpg': 'jpeg_pipe',
    '.jpeg': 'jpeg_pipe', '.gif': 'gif', '.webp': 'webp_pipe', '.bmp': 'bmp_pipe',
}
# A list's thumbnail, a gallery card, and the video that plays.
_edges = {'thumb': 128, 'card': 640, 'video': 480}


def _jpeg(frame: bytes) -> str:
    return 'data:image/jpeg;base64,' + base64.b64encode(frame).decode('ascii')


def render(data: bytes, path: str, preview: str, second: int) -> dict:
    fmt = _formats.get(Path(path).suffix.lower())
    movie = fmt in ('mov', 'matroska', 'avi')
    if not fmt or (preview == 'video' and not movie):
        raise HTTPException(415, 'Unsupported preview format')
    if not _slots.acquire(timeout=2):
        raise HTTPException(503, 'Media preview busy')
    try:
        with tempfile.TemporaryDirectory(prefix='artifact-') as directory:
            # Seekable private snapshot: remote files and MP4s with a trailing moov work too.
            source = Path(directory) / 'source'
            source.write_bytes(data)
            args = ['ffmpeg', '-nostdin', '-loglevel', 'error', '-max_alloc', '67108864',
                    '-filter_threads', '1', '-threads', '2', '-protocol_whitelist', 'file',
                    '-max_pixels', '33554432', '-f', fmt]
            if movie:
                args += ['-ss', str(second)]
            args += ['-i', str(source)]
            thumb = preview != 'video'
            edge = _edges[preview]
            scale = f'scale={edge}:{edge}:force_original_aspect_ratio=decrease:force_divisible_by=2'
            # Scale before buffering candidate poster frames, even for 4K inputs.
            filters = scale + (',thumbnail=12' if movie else '') if thumb else 'fps=15,' + scale
            frames = subprocess.run(
                [*args, '-map', '0:v:0', '-vf', filters, '-frames:v', '1' if thumb else '16',
                 '-threads', '1', '-q:v', '5', '-f', 'image2pipe', '-c:v', 'mjpeg', 'pipe:1'],
                stdout=subprocess.PIPE, stderr=subprocess.DEVNULL, timeout=8, check=True,
            ).stdout
            # FFmpeg-generated JPEG entropy data byte-stuffs FF; EOI separates these frames.
            pictures = [part + b'\xff\xd9' for part in frames.split(b'\xff\xd9')[:-1]]
            if thumb and pictures:
                return {'dataUrl': _jpeg(pictures[0])}
            if not pictures and (thumb or not second):
                raise HTTPException(422, 'No video frame')
            audio = subprocess.run(
                [*args, '-map', '0:a:0', '-t', '1', '-ac', '1', '-ar', '24000', '-f', 's16le', 'pipe:1'],
                stdout=subprocess.PIPE, stderr=subprocess.DEVNULL, timeout=5, check=False,
            ).stdout
            return {'frames': [_jpeg(p) for p in pictures[:15]], 'done': len(pictures) <= 15,
                    'audio': base64.b64encode(audio[:48000]).decode('ascii')}
    except FileNotFoundError:
        raise HTTPException(503, 'Media previews require FFmpeg on the gateway') from None
    except (OSError, subprocess.SubprocessError):
        raise HTTPException(422, 'Cannot decode media preview') from None
    finally:
        _slots.release()
