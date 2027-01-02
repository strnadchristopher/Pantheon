import pytest

from terminal_backends.command_progress import ProgressReader, read_line

@pytest.mark.parametrize('line,unit,done,total,rate,left', [
 ('model.safetensors:  62%|██████▏   | 7.40G/12.0G [06:29<04:02, 19.0MB/s]','bytes',7.4e9,12e9,19e6,242),
 ('   ━━━━━━━━━╸━━━━━ 7.4/12.0 GB 19.0 MB/s eta 0:04:02','bytes',7.4e9,12e9,19e6,242),
 ('[#2089b0 400MiB/1.0GiB(39%) CN:1 DL:115MiB ETA:5s]','bytes',400*2**20,2**30,None,5),
 (' 61 12.0G   61 7400M    0     0  19.0M      0  0:10:46  0:06:29  0:04:17 19.1M','bytes',7400*2**20,12*2**30,19.1*2**20,257),
 ('  1,234,567  50%   10.00MB/s    0:00:10 (xfr#1, to-chk=3/5)','bytes',1234567,2469134,10*2**20,10),
 ('     25,657,344B  50%   8.00MB/s    0:00:10  ','bytes',25657344,51314688,8*2**20,10),
 ('  3000K .......... .......... .......... .......... ..........  12% 1.50M 1m10s','bytes',3072000,25600000,None,70),
 ('  8750K .......... .......... .........              100%  255M=1.7s','bytes',8960000,8960000,None,0),
 ('Receiving objects:  45% (123/456), 12.00 MiB | 3.00 MiB/s','items',123,456,3*2**20,None),
 ('[12/345] Compiling foo.c','items',12,345,None,None),
 ('(3/12) installing mesa','items',3,12,None,None),
 ('    Building [=======>        ] 123/456: serde, tokio','items',123,456,None,None),
 ('tests/test_a.py ........   [ 45%]','percent',45,100,None,None),
 ('100%|██████████| 24/24 [00:10<00:00,  2.4it/s]','items',24,24,None,0),
])
def test_reads_what_the_command_states(line, unit, done, total, rate, left):
    p = read_line(line)
    assert p and p.unit == unit
    assert (p.done, p.total) == (pytest.approx(done), pytest.approx(total))
    assert p.rate == (pytest.approx(rate) if rate else None) and p.left == left

@pytest.mark.parametrize('line', ['', 'TOTAL coverage 87%', 'see src/a/b.py', 'Date: 01/02/2027', 'disk 40% full',
  'and/or', 'https://x.y/1/2', 'score 3/10 overall', '/usr/bin/12/34', '[30/12] wrong way round', 'total 48'])
def test_never_invents_progress(line):
    assert read_line(line) is None

def _reader():
    now = [0.0]
    reader = ProgressReader(lambda: now[0])

    def at(when, text):
        now[0] = when
        reader.feed(text)
        return reader.look()
    return reader, at


def test_reader_follows_redraws():
    reader, at = _reader()
    assert at(0, '\rx:  10%|# | 1.0G/10.0G [00:10<01:30, 100MB/s]').done == 1e9
    assert at(1, '\rx:  20%|## | 2.0G/10.0G [00:20<01:20, 100MB/s]').done == 2e9
    assert at(2, '\rx:  30%|### | 3.0G/1').done == 2e9  # a half drawn bar is not read
    assert at(3, '0.0G [00:30<01:10, 100MB/s]').done == 3e9
    reader.feed('\nall done, moving on\n')
    assert reader.look().done == 3e9


def test_a_count_gives_time_left_only_from_its_own_pace():
    _, at = _reader()
    first = at(0, '(1/6) installing one\n')
    assert (first.left, first.each) == (None, None)
    assert at(120, '(2/6) installing two\n').each is None
    third = at(360, '(3/6) installing three\n')
    assert third.each == (120, 240) and third.left == 540


def test_a_transfer_that_states_no_speed_has_its_own():
    _, at = _reader()
    assert at(0, '  1000K .......... ..........  50% 900M 9s\n').rate is None
    assert at(4, '  1400K .......... ..........  70% 900M 5s\n').rate == 400 * 1024 / 4


def test_a_new_count_starts_its_own_pace():
    _, at = _reader()
    for done in (1, 2, 3):
        at(done * 60, f'[{done}/9] building\n')
    fresh = at(240, '[1/40] testing\n')
    assert (fresh.done, fresh.total, fresh.left, fresh.each) == (1, 40, None, None)
