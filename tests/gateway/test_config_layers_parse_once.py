"""Gateway config layers: an unchanged config.yaml is parsed once, an edit is seen, callers cannot share state."""
import hermes_yaml
from gateway.config_loader import read_yaml_layers


def test_unchanged_config_is_not_reparsed_and_edits_and_env_changes_are_seen(tmp_path, monkeypatch):
    config = tmp_path / 'config.yaml'
    config.write_text('webhook:\n  secret: ${LAYER_SECRET}\n  routes: [a]\n', encoding='utf-8-sig')
    monkeypatch.setenv('LAYER_SECRET', 'one')
    parses = []
    safe_load = hermes_yaml.safe_load
    monkeypatch.setattr(hermes_yaml, 'safe_load', lambda stream: parses.append(1) or safe_load(stream))

    first = read_yaml_layers(tmp_path)
    assert first['webhook'] == {'secret': 'one', 'routes': ['a']}
    first['webhook']['routes'].append('mutated by a caller')
    monkeypatch.setenv('LAYER_SECRET', 'two')
    assert read_yaml_layers(tmp_path)['webhook'] == {'secret': 'two', 'routes': ['a']}
    assert len(parses) == 1

    config.write_text('webhook:\n  secret: ${LAYER_SECRET}\n  routes: [b]\n', encoding='utf-8')
    assert read_yaml_layers(tmp_path)['webhook'] == {'secret': 'two', 'routes': ['b']}
    assert len(parses) == 2
