"""What a running command says about how far it is, read from the output it already prints.

Nothing here runs on a timer or asks anything: a reader keeps the end of a command's (already masked) output and,
when somebody looks, the last figure its newest line stated. A command that states none has no progress, which is
the honest answer; nothing is ever guessed.
"""
import re
import threading
import time
from contextlib import suppress
from dataclasses import dataclass, replace

#: How much of a line is looked at.
_LINE = 400
#: How long a count must have run before its own pace says how long is left.
_SETTLED = 10.0
#: The same for the speed of a transfer that states none.
_PACED = 3.0

_SIZE = r'(\d+(?:\.\d+)?)\s?([kKMGT]?)(i?[bB])?'
_POWERS = {'': 0, 'K': 1, 'M': 2, 'G': 3, 'T': 4}
_ANSI = re.compile(r'\x1b\[[0-?]*[ -/]*[@-~]|\x1b\][^\x07]*\x07')
#: "7.40G/12.0G", "7.4/12.0 GB", "512MiB/1.2GiB(41%)": tqdm, Hugging Face, pip, uv, aria2, docker pull.
_SIZES = re.compile(r'(?<![\w./])' + _SIZE + r'\s?/\s?' + _SIZE + r'(?![\w/])')
_RATE = re.compile(r'(\d+(?:[.,]\d+)?)\s?([kKMGT]?)(i?[bB])(?:/s|ps)\b')
_ETA = re.compile(r'(?:<|\beta:?\s+|\bETA:)((?:\d+:)?\d+:\d\d|(?:\d+h)?(?:\d+m)?\d+s|\d+[hm])(?![\w:])', re.IGNORECASE)
#: curl's table: % total % received % xferd, average down and up, total, spent and left times, current speed.
_CURL = re.compile(r'^\s*\d+\s+([\d.]+[kMGTP]?)\s+\d+\s+([\d.]+[kMGTP]?)\s+\d+\s+[\d.]+[kMGTP]?\s+([\d.]+[kMGTP]?)'
                   r'\s+[\d.]+[kMGTP]?\s+[\d:-]+\s+[\d:-]+\s+([\d:-]+)\s+([\d.]+[kMGTP]?)\s*$')
#: rsync --info=progress2: bytes so far, percent, rate, time left.
_RSYNC = re.compile(r'^\s*([\d,.]+)([KMGT]?)B?\s+(\d{1,3})%\s+([\d.]+)([kKMGT]?)B/s\s+((?:\d+:)?\d+:\d\d)')
#: wget into a log: "8750K .......... ..........  42% 5.07M 3s", one line for each 50K. Its rate is that
#: piece's own, which says nothing about the whole.
_DOTS = re.compile(r'^\s*(\d+)K[ .]+\s(\d{1,3})%\s+[\d.]+[KMGT]?(?:\s+([\dhms]+)|=\S+)$')
_PERCENT = re.compile(r'(?<![\w.])(\d{1,3})(?:\.\d+)?%')
#: "[12/345]", "(3/12) installing", "Receiving objects: 45% (123/456)", "Building [==> ] 123/456: serde".
_COUNT = re.compile(r'[\[(]\s*(\d{1,7})\s?/\s?(\d{1,7})\s*[\])]|(?:\]|\|)\s*(\d{1,7})/(\d{1,7})(?=[:\s]|$)')


@dataclass(frozen=True)
class Progress:
    """One figure a command stated. ``unit`` is ``bytes`` (a size), ``items`` (a count) or ``percent``."""
    unit: str
    done: float
    total: float
    rate: float | None = None  # bytes a second, as stated
    left: float | None = None  # seconds: as stated, else from the pace so far
    each: tuple[float, float] | None = None  # the shortest and longest time one item took, seconds


def _bytes(number, power, base=1000):
    return float(number.replace(',', '')) * base ** _POWERS[(power or '').upper()]


def _seconds(text):
    if ':' in text:
        total = 0
        for part in text.split(':'):
            if not part.isdigit():
                return None
            total = total * 60 + int(part)
        return float(total)
    found = re.findall(r'(\d+)([hms])', text.lower())
    return float(sum(int(n) * {'h': 3600, 'm': 60, 's': 1}[u] for n, u in found)) if found else None


def _curl_bytes(text):
    return _bytes(text[:-1], text[-1], 1024) if text[-1].isalpha() else float(text)


def _whole(unit, done, total, **more):
    return Progress(unit, done, total, **more) if 0 <= done <= total and total > 0 else None


def read_line(line):
    """The progress *line* states, or ``None``."""
    line = _ANSI.sub('', line[-_LINE:])
    if not any(mark in line for mark in '%/') and not line[:1].isspace():
        return None
    if found := _CURL.match(line):
        total, done, average, left, now = found.groups()
        return _whole('bytes', _curl_bytes(done), _curl_bytes(total), rate=_curl_bytes(now) or _curl_bytes(average),
                      left=_seconds(left))
    if found := _RSYNC.match(line):
        number, power, percent, rate, rate_power, left = found.groups()
        if 0 < int(percent) <= 100:
            done = _bytes(number, power, 1024)
            return _whole('bytes', done, done * 100 / int(percent), rate=_bytes(rate, rate_power, 1024),
                          left=_seconds(left))
    if found := _DOTS.match(line):
        number, percent, left = found.groups()
        if 0 < int(percent) <= 100:
            done = float(number) * 1024
            return _whole('bytes', done, done * 100 / int(percent), left=_seconds(left) if left else 0.0)
    rate = _RATE.search(line)
    left = _ETA.search(line)
    more = {'rate': _bytes(rate[1], rate[2], 1024 if 'i' in rate[3] else 1000) if rate else None,
            'left': _seconds(left[1]) if left else None}
    for found in _SIZES.finditer(line):
        done, done_power, done_b, total, power, b = found.groups()
        if power or b:  # a bare pair is a count
            base = 1024 if 'i' in (b or done_b or '') else 1000
            own = done_power or done_b  # "7.4/12.0 GB" names the unit once
            return _whole('bytes', _bytes(done, done_power if own else power, base), _bytes(total, power, base), **more)
    if found := _COUNT.search(line):
        done, total = (int(part) for part in found.groups() if part is not None)
        return _whole('items', done, total, **more)
    if found := _PERCENT.search(line):
        # A percentage alone could be anything ("coverage 87%"): only one drawn or timed as progress counts.
        if more['left'] is not None or rate or re.search(r'[#=█━▉▊▋]{2}|^\[\s*\d+%\]|\[\s*\d+%\]\s*$', line):
            return _whole('percent', int(found[1]), 100, **more)
    return None


class ProgressReader:
    """Follows one command's output. ``feed`` is called for every chunk and only keeps the newest text;
    ``look`` reads it, whenever somebody wants to know."""

    def __init__(self, clock=time.monotonic):
        self.latest = None
        self.stated_at = self.printed_at = 0.0  # epoch: the newest figure, and the newest output of any kind
        self._clock, self._tail, self._unread = clock, '', False
        self._first = self._moved = (0.0, 0.0)  # (figure, when) at the start of this count, and at its last move
        self._took = []

    def feed(self, text):
        if text:
            self._tail = (self._tail + text[-2 * _LINE:])[-2 * _LINE:]
            self.printed_at, self._unread = time.time(), True

    def look(self):
        """The newest :class:`Progress` the command stated, or ``None``."""
        if not self._unread:
            return self.latest
        self._unread = False
        # A bar redraws itself after a carriage return, so the newest drawing is the last piece with text.
        pieces = re.split(r'[\r\n]+', self._tail)[-4:]
        for index, line in reversed(list(enumerate(pieces))):
            found = read_line(line) if line.strip() else None
            if found is None or (index == len(pieces) - 1 and self.latest and found.unit != self.latest.unit):
                continue  # the last piece may be half drawn: "30% | 3.0G/1"
            self._take(found, self._clock())
            break
        return self.latest

    def _take(self, found, now):
        last = self.latest
        if last is None or (found.unit, found.done >= last.done) != (last.unit, True) or (
                abs(found.total - last.total) > last.total * 0.02):
            self._first = self._moved = (found.done, now)
            self._took = []
        elif found.done == last.done:
            return
        else:
            if found.unit == 'items':
                self._took.append((now - self._moved[1]) / (found.done - self._moved[0]))
                self._took = self._took[-20:]
            self._moved = (found.done, now)
        begun, since = self._first
        if found.left is None and len(self._took or (0, 0)) >= 2 and found.done > begun and now - since >= _SETTLED:
            found = replace(found, left=(found.total - found.done) * (now - since) / (found.done - begun))
        if found.unit == 'bytes' and found.rate is None and now - since >= _PACED:
            found = replace(found, rate=(found.done - begun) / (now - since))
        if len(self._took) >= 2:
            found = replace(found, each=(min(self._took), max(self._took)))
        self.latest, self.stated_at = found, time.time()


_bound = threading.local()


def bind(sink):
    """Have ``sink(reader, pid)`` told of every command this thread starts; ``None`` unbinds."""
    _bound.sink = sink


def bound():
    """This thread's sink, for a command whose wait moves to another thread."""
    return getattr(_bound, 'sink', None)


def follow(pid=None):
    """A reader for the command just started on this thread, or ``None`` when nobody listens."""
    sink = bound()
    if sink is None:
        return None
    reader = ProgressReader()
    with suppress(Exception):  # watching a command never breaks it
        sink(reader, pid)
    return reader
