"""A shell command as a person would say it: "Installing mesa", "Running tests on shiva".

Read from the command alone, by rule: no model is asked. The command that says most about the work speaks for a
whole line of them (an install after a ``cd`` and before a ``tail``). One it does not know is "Running a command".
"""
import os
import re
import shlex

_SPLIT = frozenset({'&&', '||', ';', '|', '&', '|&', ';;', '(', ')', '{', '}', '\n'})
_WRAPPERS = frozenset({'sudo', 'env', 'nohup', 'time', 'nice', 'ionice', 'exec', 'command', 'stdbuf', 'setsid', 'doas',
                       'builtin', 'then', 'do', 'else', 'if', 'while', 'until', '!', 'uvx', 'npx', 'pnpx'})
_QUIET = frozenset({'cd', 'export', 'set', 'echo', 'printf', 'true', 'false', 'source', '.', 'pwd', 'exit', 'test', '[', '[[',
                    'mkdir', 'touch', 'umask', 'unset', 'local', 'trap', 'wait', 'fi', 'done', 'for', 'tee', 'date', 'return',
                    'break', 'continue', 'case', 'esac', 'read', 'type', 'eval', 'shift', 'ulimit', 'mktemp', 'dirname',
                    'basename', 'readlink', 'realpath', 'seq', 'tr', 'nl', 'xargs', 'base64', 'sha256sum', 'md5sum', 'cmp',
                    'comm', 'paste', 'column', 'nproc', 'chmod', 'chown', 'ln', 'kill', 'pkill', 'last', 'tput'})
#: The options of a wrapper that take the next word as their value.
_WRAPPER_VALUES = {'env': {'-u', '-C', '-S'}, 'nice': {'-n'}, 'ionice': {'-c', '-n', '-p'}, 'sudo': {'-u', '-g'}}
_READ = frozenset({'cat', 'head', 'tail', 'less', 'bat', 'sed', 'awk', 'jq', 'wc', 'sort', 'uniq', 'cut', 'diff', 'stat',
                   'file', 'strings', 'xxd'})
_LOOK = frozenset({'ls', 'find', 'fd', 'grep', 'rg', 'ag', 'tree', 'du', 'df', 'which', 'locate'})
_CHECK = frozenset({'ps', 'top', 'free', 'uptime', 'nvidia-smi', 'journalctl', 'ss', 'ip', 'ping', 'pgrep', 'lsof', 'uname',
                    'hostname', 'id', 'whoami', 'lspci', 'lsblk', 'sensors', 'dmesg'})
_MANAGERS = frozenset({'pip', 'pip3', 'pipx', 'uv', 'npm', 'pnpm', 'yarn', 'bun', 'pacman', 'paru', 'yay', 'apt', 'apt-get',
                       'dnf', 'brew', 'flatpak', 'cargo', 'gem', 'go', 'conda', 'mamba', 'poetry', 'snap', 'protontricks',
                       'winetricks'})
_INSTALL = frozenset({'install', 'add', 'i', 'ci', 'sync', '-S', '-Sy', '-Syu', '-U'})
_GIT = {'clone': 'Downloading {}', 'pull': 'Getting the latest code', 'fetch': 'Getting the latest code',
        'push': 'Uploading the changes', 'commit': 'Saving the changes', 'merge': 'Merging changes',
        'rebase': 'Merging changes', 'checkout': 'Switching branch', 'switch': 'Switching branch'}
_INTERPRETERS = re.compile(r'(?:python|node|bash|sh|zsh|fish|ruby|perl|deno|bun|tsx)[\d.]*$')
_TESTS = re.compile(r'(?:^|[/_.-])(?:pytest|tests?|vitest|jest|unittest|nextest)(?:$|[/_.:-])')
_ASSIGN = re.compile(r'[A-Za-z_]\w*\+?=')
_HEREDOC = re.compile(r"<<-?\s*(['\"]?)(\w+)\1.*?\n.*?^\s*\2\s*$", re.DOTALL | re.MULTILINE)
_SSH_VALUES = frozenset('-' + letter for letter in 'bcDEeFIiJLlmOoPpQRSWw')
#: How much each kind says about the work; the first of the strongest kind speaks.
_WEIGHT = {'install': 9, 'download': 8, 'copy': 7, 'build': 7, 'test': 7, 'unpack': 7, 'send': 6, 'service': 6, 'run': 5,
           'git': 4, 'wait': 3, 'check': 2, 'look': 1, 'read': 1}


def _name(path):
    """What a path or an address is called, short enough for one line."""
    name = os.path.basename(path.split('?')[0].rstrip('/')) or path
    return name.removesuffix('.git')[:48]


def _words(argv):
    return [word for word in argv if not word.startswith('-') and not re.match(r'\d*[<>]', word)]


def _named(argv, verb, otherwise):
    """*verb* with the one or two things *argv* names, else with *otherwise*."""
    things = [word for word in _words(argv) if not re.search(r'[$*{}<>()`=]|[0-9a-f]{20}', word)]
    if not things:
        return f'{verb} {otherwise}'
    if len(things) > 2:
        return f'{verb} {_name(things[0])} and {len(things) - 1} more'
    return f'{verb} ' + ' and '.join(map(_name, things))


def _ssh(argv):
    index = 1
    while index < len(argv) and argv[index].startswith('-'):
        index += 2 if argv[index] in _SSH_VALUES else 1
    if index >= len(argv):
        return None
    host, rest = argv[index].rpartition('@')[2], argv[index + 1:]
    weight, said = _strongest(' '.join(rest)) if rest else (_WEIGHT['run'], 'Connecting')
    return weight, f'{said} on {host}'[:120]


def _one(argv):
    """``(weight, words)`` of one command, or ``None`` when it says nothing about the work."""
    values = ()
    while argv and (_ASSIGN.match(argv[0]) or argv[0] in _WRAPPERS or (argv[0].startswith('-') and len(argv) > 1)):
        if argv[0] in _WRAPPERS:
            values = _WRAPPER_VALUES.get(argv[0], ())
        argv = argv[2 if argv[0] in values else 1:]
    if argv and argv[0] == 'timeout':
        rest = [index for index, word in enumerate(argv) if index and not word.startswith('-')]
        argv = argv[rest[1]:] if len(rest) > 1 else []
    if not argv:
        return None
    program, rest = os.path.basename(argv[0]), argv[1:]
    words = _words(rest)
    verb = words[0] if words else ''
    if program in _QUIET:
        return None
    if program in {'ssh', 'hostsh'}:
        return _ssh(argv)
    if program == 'uv' and verb in {'run', 'pip'}:
        return _one(rest[rest.index(verb) + 1:] if verb == 'run' else ['pip', *rest[rest.index(verb) + 1:]])
    if _INTERPRETERS.match(program) and '-m' in rest[:3] and rest.index('-m') + 1 < len(rest):
        return _one(rest[rest.index('-m') + 1:])
    if program in _MANAGERS and (kind := next((word for word in rest[:3] if word in _INSTALL), None)):
        return _WEIGHT['install'], _named([word for word in rest if word != kind], 'Installing', 'what it needs')
    if program in {'pip', 'pip3'} and verb == 'download':
        return _WEIGHT['download'], _named([word for word in words[1:] if '/' not in word], 'Downloading', 'files')
    if program in {'hf', 'huggingface-cli'} and 'download' in words or program in {'ollama', 'docker', 'podman'} and verb == 'pull':
        return _WEIGHT['download'], _named(words[1:2], 'Downloading', 'files')
    if program in {'curl', 'wget', 'aria2c', 'yt-dlp', 'gdown'}:
        address = next((word for word in rest if '://' in word), '')
        saves = program != 'curl' or any(re.fullmatch(r'-[a-zA-Z]*[oO]|--output|--remote-name', word) for word in rest)
        if '/dev/null' in rest or program == 'wget' and re.search(r'(?:^| )-\w*O ?-(?: |$)|--spider', ' '.join(rest)) or not saves:
            return _WEIGHT['check'], 'Checking a web address'
        return _WEIGHT['download'], _named([address.split('?')[0]] if address else [], 'Downloading', 'files')
    if program in {'tar', 'unzip', '7z', '7za', 'unrar', 'gunzip', 'unzstd', 'bsdtar'}:
        return _WEIGHT['unpack'], 'Unpacking files' if program != 'tar' or re.search(r'-?\w*x', verb or ' '.join(rest)) else 'Packing files'
    if program in {'cp', 'rsync', 'scp', 'mv', 'dd', 'rclone'}:
        return _WEIGHT['copy'], _named(words[:1], 'Moving' if program == 'mv' else 'Copying', 'files')
    if program == 'rm':
        return _WEIGHT['run'], 'Removing files'
    if _TESTS.search(program) or (program in {'cargo', 'npm', 'pnpm', 'yarn', 'make', 'just', 'go', 'bun'}
                                  and any(_TESTS.search(word) for word in words[:2])):
        return _WEIGHT['test'], 'Running tests'
    if program in {'make', 'ninja', 'cmake', 'gcc', 'clang', 'rustc', 'xcodebuild', 'tsc', 'vite'} or (
            program in {'cargo', 'npm', 'pnpm', 'yarn', 'go', 'docker', 'bun', 'just'} and {'build', 'check', 'clippy'} & set(words[:3])):
        return _WEIGHT['build'], 'Building the code'
    if program == 'git':
        said = _GIT.get(verb)
        return (_WEIGHT['git'], said.format(_name(words[1]) if len(words) > 1 else 'code')) if said else (
            _WEIGHT['read'], 'Looking at the code')
    if program == 'gh':
        return _WEIGHT['git'], 'Working with GitHub'
    if program == 'systemctl':
        acts = {'restart': 'Restarting', 'start': 'Starting', 'stop': 'Stopping', 'enable': 'Turning on', 'disable': 'Turning off'}
        return (_WEIGHT['service'], _named(words[1:], acts[verb], 'a service')) if verb in acts else (
            _WEIGHT['check'], 'Checking how it is running')
    if program == 'sleep':
        return _WEIGHT['wait'], 'Waiting a moment'
    if program in _CHECK:
        return _WEIGHT['check'], 'Checking how it is running'
    if program in _LOOK:
        return _WEIGHT['look'], 'Looking through files'
    if program in _READ:
        files = [word for word in words if re.search(r'\.\w{1,8}$', word) and not re.search(r'[\s;{}$*|]', word)]
        return _WEIGHT['read'], _named(files, 'Reading', 'files')
    script = next((word for word in words if re.search(r'\.\w{1,4}$', word) and '$' not in word), '') if _INTERPRETERS.match(program) else ''
    if _INTERPRETERS.match(program):
        if _TESTS.search(_name(script)):
            return _WEIGHT['test'], 'Running tests'
        if '-c' in rest and program in {'bash', 'sh', 'zsh'} and rest.index('-c') + 1 < len(rest):
            return _strongest(rest[rest.index('-c') + 1])
        return _WEIGHT['run'], f'Running {_name(script)}' if script else 'Running a script'
    if re.fullmatch(r'[a-z][\w.+-]{1,30}', program) and not re.fullmatch(r'[0-9a-f]{7,}', program):
        return _WEIGHT['run'], f'Running {program}'
    return None


def _strongest(command):
    command = _HEREDOC.sub('', command[:20000]).replace('\\\n', ' ')
    try:
        lexer = shlex.shlex(command.replace('\n', ' ; '), posix=True, punctuation_chars=';|&()')
        lexer.whitespace_split, lexer.commenters = True, ''
        words = list(lexer)
    except ValueError:  # an open quote: the plain words still name the program
        words = command.replace('\n', ' ; ').split()
    best, argv = (0, 'Running a command'), []
    for word in [*words, ';']:
        if word in _SPLIT or set(word) <= set(';|&()'):
            if (found := _one(argv)) and found[0] > best[0]:
                best = found
            argv = []
        else:
            argv.append(word)
    return best


def plain_command(command):
    """What *command* does, in a few plain words."""
    return _strongest(command)[1] if isinstance(command, str) and command.strip() else 'Running a command'
