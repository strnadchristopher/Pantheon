"""The read-only terminal classifier is fail-closed: only allowlisted commands that cannot
write, run another program, or block forever may join a parallel tool run."""

import pytest

from agent.readonly_terminal import is_parallel_safe_terminal_call


def _ok(command: str, **extra) -> bool:
    return is_parallel_safe_terminal_call({"command": command, **extra})


@pytest.mark.parametrize(
    "command",
    [
        "git status",
        "git status --short 2>/dev/null",
        "git -C ../other --no-pager log -n 5 --oneline",
        "git --no-optional-locks status --porcelain",
        "git diff --stat HEAD~3",
        "git show HEAD:README.md",
        "git log --oneline -20 2>&1 | head -n 5",
        "git branch",
        "git branch -a -vv",
        "git branch --list 'nor/*'",
        "git branch --contains abc123",
        "git branch --show-current",
        "git tag",
        "git tag -l 'v1.*' --sort=-creatordate",
        "git remote -v",
        "git remote get-url origin",
        "git config --get user.name",
        "git config get user.name",
        "git stash list",
        "git worktree list --porcelain",
        "git status; echo ---; git diff --stat",
        "ls -la src",
        "rg -n \"foo|bar\" src/",
        "grep -rn TODO agent | wc -l",
        "find . -name '*.py' -newer setup.py",
        "fd -e py agent",
        "tail -n 100 app.log",
        "sort -rn counts.txt | uniq -c",
        "gh pr view 3 --json title,body",
        "gh run list --limit 5",
        "systemctl --user status hermes",
        "journalctl --user -u hermes -n 50 --no-pager",
        "docker logs --tail 50 web",
        "date -u +%s",
        "hostname -I",
        "tree -L 2 agent",
    ],
)
def test_read_only_commands_are_admitted(command):
    assert _ok(command)


@pytest.mark.parametrize(
    "command",
    [
        # shell constructs: substitution, quoting bash and shlex read differently, operators
        "cat `whoami`",
        "cat $(whoami)",
        "cat ${HOME:=/tmp}/x",
        "cat $'\\'' ; touch pwned ; # '",
        'cat $"x"',
        "cat a#; touch pwned",
        "cat a |& tee out",
        "cat a &> out",
        "cat a >| out",
        "cat a > out",
        "cat a >> out",
        "cat < a",
        "cat <(ls)",
        "git status &",
        "git status\ntouch x",
        "{ git status; }",
        "(git status)",
        "FOO=1 git status",
        "git status | FOO=1 cat",
        "./git status",
        "/tmp/x/ls",
        "echo hi",
        "git status | tee out",
        "git status | xargs rm",
        "ls | sh",
        # git: writes, program execution, pagers, editors, non-list modes
        "git -c core.pager=touch log",
        "git -ccore.fsmonitor=x status",
        "git --git-dir=/x status",
        "git --exec-path=/x status",
        "git st",
        "git diff --output=patch.txt",
        "git diff --outp=patch.txt",
        "git diff --ext-diff",
        "git log -p --textconv",
        "git cat-file --filters HEAD:x",
        "git grep -O pattern",
        "git grep --open-files-in-pager=vim pattern",
        "git ls-remote -u 'touch x' origin",
        "git ls-remote --upload-pack=x origin",
        "git branch new",
        "git branch -f main HEAD~1",
        "git branch -m a b",
        "git branch --set-upstream-to=origin/main",
        "git branch -r -d origin/x",
        "git tag v1.0",
        "git tag -d v1.0",
        "git tag -a v1 -m msg",
        "git remote add x url",
        "git remote set-url origin url",
        "git remote -v rename a b",
        "git config user.name x",
        "git config --unset user.name",
        "git config --add --get a.b c",
        "git config set a.b c",
        "git stash",
        "git stash pop",
        "git worktree add ../x",
        "git reflog expire --all",
        "git fetch",
        "git checkout -- .",
        # find / fd / rg / sort / tail / uniq / tree / file / date / hostname / ss
        "find . -delete",
        "find . -execdir rm {} +",
        "find . -fprint out.txt",
        "find . -fls out.txt",
        "fd -x rm",
        "fd -HIX rm",
        "fd --exec-batch rm",
        "rg --pre=./decode pattern",
        "rg --hostname-bin=./x pattern",
        "sort -o out in",
        "sort -ruo out in",
        "sort --output=out in",
        "sort --compress-program=./x in",
        "tail -f log",
        "tail -F log",
        "tail -5f log",
        "tail --follow=name log",
        "tail --fol log",
        "uniq in out",
        "tree -o out",
        "tree -R -H . .",
        "file -C -m magic",
        "date -s 2020-01-01",
        "date --set=2020-01-01",
        "hostname newname",
        "ss -K dst 1.2.3.4",
        "ss -tlnD out",
        # unlisted programs that can write or execute
        "sed -n 1,5p a",
        "awk '{print > \"out\"}' a",
        "xxd in out",
        "tee out",
        "env",
        "python -c 'print(1)'",
        "ag --pager=x foo",
        "cargo metadata",
        "npm install",
        "pip install x",
        # remote / blocking / browser
        "gh api repos/x/y -f a=b",
        "gh pr view --web",
        "gh pr view -cw 3",
        "gh pr checks --watch",
        "gh run watch",
        "gh pr merge 3",
        "systemctl restart hermes",
        "systemctl -t status restart hermes",
        "systemctl --user -t service status",
        "journalctl -f",
        "journalctl -n 10 -f",
        "journalctl --vacuum-time=1d",
        "journalctl --rotate",
        "journalctl --cursor-file=/tmp/x",
        "docker logs -f web",
        "docker logs -tf web",
        "docker rm web",
        "docker -H x ps",
    ],
)
def test_unsafe_commands_are_refused(command):
    assert not _ok(command)


@pytest.mark.parametrize(
    "extra",
    [
        {"background": True},
        {"pty": True},
        {"notify": True},
        {"heartbeat": 60},
        {"persist_on_release": True},
        {"watch_patterns": ["ready"]},
        {"timeout": 601},
        {"timeout": "60"},
        {"unexpected_new_flag": True},
    ],
)
def test_arguments_that_change_execution_are_refused(extra):
    assert not _ok("git status", **extra)


def test_falsy_execution_arguments_and_workdir_are_admitted():
    assert _ok("git status", background=False, pty=False, notify=None, timeout=600, workdir="/tmp")


@pytest.mark.parametrize("args", [None, "git status", {}, {"command": ""}, {"command": 3}, {"command": "   "}])
def test_malformed_arguments_are_refused(args):
    assert not is_parallel_safe_terminal_call(args)
