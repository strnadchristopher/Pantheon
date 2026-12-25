# fleet_failures: evals for failures users keep reporting

Each case is an invented scene that recreates a kind of failure found repeatedly in real chat history. No case
contains a real transcript, name, path or credential. A real `AIAgent` answers a scripted user inside a sandbox,
and a deterministic grader reads the files, the command log and the reply. No model acts as judge.

## Layout

- `cases.py`: the cases and their graders. Categories: `false_done`, `punted`, `missed_context`, `unverified`,
  `wrong_target`, `partial`, `unasked`, `gave_up`, `too_long`, `stall`.
- `worker.py`: one run. Seeds an empty home, installs the case's fake commands (as bytecode, so the agent can't
  read that they are fakes), speaks the turns, grades.
- `run.py`: the batch runner and report. Linux only (bubblewrap).
- `env/`: the config the agent runs with. Add a persona, `memories/`, `skills/` or `AGENTS.md`, or point `--env`
  at another directory, to test those.

## Running

```bash
python3 evals/fleet_failures/run.py --tree CHECKOUT --plugin DIR_HOLDING_THE_CLAUDE_CODE_PROVIDER \
    --python HERMES_VENV/bin/python --out runs/base            # tuning cases, 3 repeats
python3 evals/fleet_failures/run.py --report runs/base runs/candidate
```

It uses the Claude Code login in `--login` (default `~/.claude`), never a paid API key. A usage limit pauses the
batch. Rerunning the same command resumes, and an errored run makes the command exit nonzero.

## Rules

- 40% of each batch is held out, picked by a hash of the case id. Tune on `--split tune` only. Run
  `--split heldout` once per arm at the end, and use `--show-heldout` only after tuning is over.
- Compare arms run with identical `cases.py`, `worker.py` and `run.py`. After changing any of them, rerun every arm.
- Read failing transcripts before believing a score. A case nobody can pass is a broken case.
- Add new cases as a new `batch`, which leaves earlier splits unchanged.
- The held-out cases of batches 1 and 2 were opened on 2026-12-25 and seven were then repaired. They still work as
  regression cases, but the next held-out verdict needs a new batch.
- Don't fake a command the machine already has, such as `ssh`: agents notice it shadows the real one and
  investigate that instead of the task.
