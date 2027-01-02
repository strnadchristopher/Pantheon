import pytest

from agent.plain_command import plain_command


@pytest.mark.parametrize('command,said', [
    ('cat gguf/native.py', 'Reading native.py'),
    ('R=~/.hermes/cache/scratch/marsha-mods.0KIp; cd $R && ls -la | head', 'Looking through files'),
    ('cd /srv && pip install -q torch torchvision torchaudio | tail -3', 'Installing torch and 2 more'),
    ('sudo pacman -S --noconfirm mesa', 'Installing mesa'),
    ('hf download openbmb/MiniCPM-o-5_5 --local-dir /models', 'Downloading MiniCPM-o-5_5'),
    ('curl -L -o a.zip "https://host.example/files/a.zip?token=x"', 'Downloading a.zip'),
    ('curl -s http://localhost:8080/health', 'Checking a web address'),
    ('wget -O m.gguf http://127.0.0.1:81/model.gguf', 'Downloading model.gguf'),
    ('wget -qO- https://host.example/x | head', 'Checking a web address'),
    ('curl -s -o /dev/null -w "%{http_code}" https://host.example', 'Checking a web address'),
    ("ssh -o ConnectTimeout=5 me@archie 'cd x && pytest -q tests'", 'Running tests on archie'),
    ("hostsh haiku 'hostname; pacman -S --noconfirm mesa'", 'Installing mesa on haiku'),
    ('env -u STATE_DIR GIT_TERMINAL_PROMPT=0 git push -q', 'Uploading the changes'),
    ('nice -n 15 ionice -c3 cargo build', 'Building the code'),
    ('git show abc:a.py | nl -ba | tr a b', 'Looking at the code'),
    ('for i in 1 2; do date; break; done', 'Running a command'),
    ('ssh archie nvidia-smi', 'Checking how it is running on archie'),
    ('scripts/run_tests.sh tests/gateway', 'Running tests'),
    ('uv run python serve.py --port 1', 'Running serve.py'),
    ('cargo build --release 2>&1 | tail -5', 'Building the code'),
    ('git clone https://github.com/a/tool.git', 'Downloading tool'),
    ('timeout 300 rsync -a big.bin shiva:/data/', 'Copying big.bin'),
    ('systemctl --user restart pantheon', 'Restarting pantheon'),
    ("python3 - <<'E'\nimport os\nos.system('rm -rf x')\nE", 'Running a script'),
    ('echo "unclosed', 'Running a command'),
    ('', 'Running a command'),
])
def test_says_what_a_command_does(command, said):
    assert plain_command(command) == said


def test_never_repeats_a_secret_from_an_assignment():
    assert 'hunter2' not in plain_command('TOKEN=hunter2 ./deploy.sh')
