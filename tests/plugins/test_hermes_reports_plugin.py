"""``create-report``: the page it writes, what it refuses, and that a stock profile has it without paying for it."""
from importlib import import_module
import json
from pathlib import Path

import pytest

report = import_module('plugins.hermes-reports.report')
PNG = bytes.fromhex('89504e470d0a1a0a0000000d49484452000000010000000108060000001f15c4890000000d49444154789c6360000002000001'
                    '00a5f645400000000049454e44ae426082')


@pytest.fixture(autouse=True)
def home(tmp_path, monkeypatch):
    home = tmp_path / '.hermes'
    home.mkdir()
    monkeypatch.setenv('HERMES_HOME', str(home))
    return home


def call(**changes):
    args = {'title': 'Startup is 3x faster', 'summary': 'Cold start fell from 900 ms to 300 ms.',
            'sections': [{'heading': 'What changed', 'text': 'Imports are **lazy** now.'}], **changes}
    return json.loads(report.create_report(args, session_id='s1'))


def chart(**changes):
    return {'type': 'bar', 'title': 'Cold start', 'unit': 'ms', 'labels': ['main', 'this branch'],
            'series': [{'name': 'p50', 'values': [900, 300]}], 'source': 'bench.py', **changes}


def test_the_page_holds_everything_it_shows(home, tmp_path):
    shot = tmp_path / 'after.png'
    shot.write_bytes(PNG)
    result = call(stats=[{'label': 'Cold start', 'value': 300, 'before': 900, 'unit': 'ms', 'better': 'lower'}],
                  sections=[{'heading': 'Speed', 'chart': chart(), 'images': [{'path': str(shot), 'caption': 'After'}],
                             'table': {'columns': ['Run', 'ms'], 'rows': [['1', 301.5]]}}])
    path = Path(result['report'])
    page = path.read_text(encoding='utf-8')
    assert result['success'] and path.is_relative_to(home / 'artifacts' / 'reports') and str(path) in result['next']
    assert '66.7% lower, was 900' in page and 'class="good"' in page
    assert 'Source: bench.py' in page and 'data:image/png;base64,' in page and '301.5' in page
    assert 'http' not in page.replace('http-equiv', '') and str(shot) not in page and '<script' not in page


def test_text_cannot_bring_markup_or_credentials():
    key = 'ghp_' + 'a1B2' * 9
    page = Path(call(title='<script>x</script>', sections=[
        {'heading': 'Log', 'text': f'<img src=x onerror=alert(1)> token {key} ![a](https://example.com/a.png)'}])['report']).read_text()
    assert '<script' not in page and '<img' not in page and key not in page


@pytest.mark.parametrize('values', [[5], [0, 0], [-4, -2, 7], [None, 3, None], [1e-5, 2e-5], [1e9, 3e9]])
@pytest.mark.parametrize('kind', ['bar', 'line'])
def test_any_numbers_make_a_chart(kind, values):
    labels = [f'run {at}' for at in range(len(values))]
    page = Path(call(sections=[{'heading': 'n', 'chart': chart(
        type=kind, labels=labels, series=[{'name': 'n', 'values': values}])}])['report']).read_text()
    assert '<svg' in page and 'nan' not in page.split('<svg')[1]


def test_a_bad_call_says_what_to_fix(tmp_path):
    env = tmp_path / '.env'
    env.write_text('KEY=1')
    one = lambda **section: call(sections=[{'heading': 'x', **section}])
    refusals = [call(sections=[]), one(chart=chart(labels=['only'])), one(chart={**chart(), 'source': ''}),
                one(images=[{'path': str(env), 'caption': 'x'}]), one(images=[{'path': '/nope.png', 'caption': 'x'}]),
                one(table={'columns': ['a'], 'rows': [['1', '2']]})]
    assert all(not result['success'] and result['error'] for result in refusals)


def test_the_schema_stands_alone():
    text = json.dumps(report.SCHEMA)
    assert '$ref' not in text and '$defs' not in text and '"null"' in text  # only a series value may be null
    assert set(report.SCHEMA['parameters']['properties']) == {'title', 'summary', 'stats', 'sections'}


def test_a_stock_profile_has_it_deferred():
    from hermes_cli.plugins import discover_plugins
    from tools import deferral
    from tools.registry import registry
    discover_plugins()
    assert registry.get_entry('create-report') is not None
    assert deferral.is_deferrable_tool_name('create-report')
