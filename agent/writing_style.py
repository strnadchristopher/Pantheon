"""Profile-local writing style learned from explicitly attributed interactive input."""

from __future__ import annotations

from collections import Counter
from collections.abc import Callable
from contextlib import nullcontext
import hashlib
import json
import logging
from pathlib import Path
import re
import time
from typing import Any

from agent.idle_schedule import claim_run, release_run
from agent.memory_provider import spawn_context_thread
from hermes_cli.active_sessions import _FileLock
from hermes_constants import get_hermes_home, mkdir_under_hermes_home
from utils import atomic_write_text

logger = logging.getLogger(__name__)

KEY = "agent.talk_like_me"
VERSION = 1
MAX_BLOCK_BYTES = 1500
MAX_SAMPLES = 80
MIN_SAMPLES = 5
MIN_IDLE_SECONDS = 300
REVIEW_INTERVAL = 3600
RECENT_SECONDS = 30 * 86400
START = "## Talk like me\n<!-- hermes-writing-style:v1 -->\n"
END = "\n<!-- /hermes-writing-style -->"
SCOPE = (
    "Use these preferences for the tone and wording of your own prose. Follow explicit user "
    "requests first. Keep facts, code, commands, and quotations unchanged."
)
_WORD = re.compile(r"[^\W\d_]+(?:['’][^\W\d_]+)*", re.UNICODE)
_QUOTED = re.compile(r'''"[^"\n]*"|“[^”\n]*”|‘[^’\n]*’|(?<!\w)'[^'\n]+'(?!\w)''')
_FOREIGN = re.compile(
    r"\[pasted text|\[user attached|\[forwarded|<\/?(?:tool|context|quote|blockquote|transcript)\b"
    r"|^\s*(?:from:|[- ]*forwarded message|[- ]*original message|transcript:|tool (?:output|result):"
    r"|(?:assistant|system|user|stdout|stderr):|(?:here(?:'s| is) (?:the |a )?)?(?:quote|excerpt|pasted text):)",
    re.IGNORECASE | re.MULTILINE,
)
_EMOJI = re.compile(r"[\U0001F1E6-\U0001FAFF\u2600-\u27BF]")
_HEDGES = ("maybe", "perhaps", "probably", "possibly", "i think", "i guess", "i suspect", "seems")
_VOCABULARY = ("actually", "alright", "anyway", "basically", "cool", "great", "just", "okay", "please",
               "really", "sure", "totally", "yep", "yeah")


def enabled(config: dict) -> bool:
    agent = config.get("agent")
    return not isinstance(agent, dict) or agent.get("talk_like_me") is not False


def _enabled_now() -> bool:
    from hermes_cli.config import load_config_readonly

    return enabled(load_config_readonly())


def _prose_lines(text: str):
    fence = None
    quoted = False
    for line in text.splitlines():
        marker = re.match(r"^\s*(`{3,}|~{3,})", line)
        if marker:
            char = marker[1][0]
            if fence is None:
                fence = char, len(marker[1])
            elif fence[0] == char and len(marker[1]) >= fence[1] and not line[marker.end():].strip():
                fence = None
            continue
        if fence is not None:
            continue
        if not line.strip():
            quoted = False
        if line.lstrip().startswith(">"):
            quoted = True
        if not quoted and not line.startswith(("    ", "\t")):
            yield line


def typed_prose(message: dict) -> str:
    """Exclude unknown authorship and embedded material before measuring anything."""
    text = message.get("content")
    if (message.get("role") != "user" or message.get("typed") is not True
            or not isinstance(text, str) or len(text) > 4000 or text.lstrip().startswith("/")
            or _FOREIGN.search(text)):
        return ""
    prose = "\n".join(_prose_lines(text))
    prose = re.sub(r"(`+)(?!`)[\s\S]*?(?<!`)\1(?!`)|https?://\S+|!?\[[^\]]*\]\([^)]*\)", "", prose)
    prose = _QUOTED.sub("", prose)
    # An unmatched quotation or code delimiter has an ambiguous scope.
    return "" if any(char in prose for char in '`"“”') else prose.strip()


def measure(message: dict) -> dict[str, Any]:
    """Deterministic measurements. Only fixed-vocabulary words can survive this step."""
    prose = typed_prose(message)
    words = _WORD.findall(prose)
    if len(words) < 3:
        return {}
    sentences = [s for s in re.split(r"[.!?]+(?:\s|$)|[。！？]+|\n+", prose) if _WORD.search(s)]
    initials = [_WORD.search(sentence)[0][0] for sentence in sentences]
    lower = [word.lower().replace("’", "'") for word in words]
    vocabulary = Counter(lower)
    return {
        "words": len(words),
        "sentences": len(sentences),
        "lowercase_starts": sum(char.islower() for char in initials),
        "contractions": sum(bool(re.search(r"(?:n't|'(?:m|re|ve|ll|d|s))$", word)) for word in lower),
        "punctuation": {char: prose.count(char) for char in ("?", "!", ";", ":", "…", "—")},
        "greeting": int(bool(re.match(r"(?i)^(?:hi|hey|hello|good morning)\b", prose))),
        "signoff": int(bool(re.search(r"(?im)^\s*(?:thanks|thank you|cheers|best|regards)[!,.]*\s*\Z", prose))),
        "emoji": len(_EMOJI.findall(prose)),
        "lists": int(bool(re.search(r"(?m)^\s*(?:[-*+] |\d+[.)] )", prose))),
        "paragraphs": int("\n\n" in prose),
        "hedges": sum(len(re.findall(r"\b" + phrase + r"\b", prose.lower())) for phrase in _HEDGES),
        "vocabulary": {word: vocabulary[word] for word in _VOCABULARY if vocabulary[word]},
    }


def evidence(samples: list[dict]) -> dict:
    counts: Counter = Counter()
    punctuation: Counter = Counter()
    vocabulary: Counter = Counter()
    for sample in samples:
        counts.update({key: value for key, value in sample.items() if isinstance(value, int)})
        punctuation.update(sample["punctuation"])
        vocabulary.update(sample["vocabulary"])
    return {"messages": len(samples), **counts, "punctuation": dict(punctuation), "vocabulary": dict(vocabulary)}


def _candidate_rules(counts: dict) -> dict[str, str]:
    messages = counts["messages"]
    words = counts.get("words", 0)
    sentences = counts.get("sentences", 1)
    rules = {"sentence_length": f"Aim for about {round(words / sentences)} words per sentence."}
    if counts["lowercase_starts"] / sentences >= .65:
        rules["casing"] = "Lowercase sentence openings are common in casual replies."
    if counts["contractions"] / words >= .025:
        rules["contractions"] = "Use natural contractions."
    if counts["punctuation"]["!"] / messages >= .4:
        rules["exclamation"] = "An occasional exclamation point fits an upbeat reply."
    if counts["punctuation"]["—"] / messages >= .4:
        rules["dash"] = "Use an occasional em dash for an aside."
    if counts["emoji"] / messages >= .4:
        rules["emoji"] = "An occasional emoji fits a casual reply."
    if counts["greeting"] / messages >= .4:
        rules["greeting"] = "Use a short, informal greeting when opening a conversation."
    if counts["signoff"] / messages >= .4:
        rules["signoff"] = "A brief thanks fits a closing."
    if counts["hedges"] / messages >= .4:
        rules["hedging"] = "Use conversational hedges when the evidence is uncertain."
    if counts["lists"] / messages >= .3:
        rules["lists"] = "Use short lists for items or steps."
    if counts["paragraphs"] / messages >= .3:
        rules["paragraphs"] = "Break separate thoughts into short paragraphs."
    recurring = sorted(word for word, count in counts["vocabulary"].items() if count >= 3)
    if recurring:
        rules["vocabulary"] = f"Use familiar conversational words where they fit, such as {', '.join(recurring[:5])}."
    return rules


def render(rules: list[str]) -> str:
    """Render whole rules in a stable order with a byte cap including the frame."""
    if not rules:
        return ""
    block = START + SCOPE
    for rule in rules:
        line = "\n- " + " ".join(rule.split())
        if len((block + line + END).encode("utf-8")) > MAX_BLOCK_BYTES:
            break
        block += line
    return block + END


def restore_block(prompt: str) -> str:
    start = prompt.find("\n\n" + START + SCOPE)
    if start < 0:
        return ""
    end = prompt.find(END, start)
    if end < 0:
        return ""
    block = prompt[start + 2 : end + len(END)]
    return block if len(block.encode("utf-8")) <= MAX_BLOCK_BYTES else ""


def summarize(counts: dict, rules: dict[str, str]) -> list[str]:
    from agent.auxiliary_client import call_llm

    response = call_llm(
        task="writing_style", timeout=30, max_tokens=120,
        messages=[
            {"role": "system", "content": "Summarize the distinctive writing habits supported by these aggregate "
             "counts. Return a JSON array of up to six rule keys from candidates, strongest first. "
             "Prefer distinctive habits over weak ones. Output only JSON."},
            {"role": "user", "content": json.dumps({"evidence": counts, "candidates": rules}, sort_keys=True)},
        ],
    )
    result = json.loads(response.choices[0].message.content or "[]")
    return result if isinstance(result, list) else []


def build_profile(samples: list[dict], summarize_rules: Callable = summarize) -> dict:
    counts = evidence(samples)
    candidates = _candidate_rules(counts)
    try:
        selected = summarize_rules(counts, candidates)
    except Exception:
        logger.debug("Writing style summary unavailable", exc_info=True)
        selected = []
    selected = list(dict.fromkeys(key for key in selected if isinstance(key, str) and key in candidates))[:6]
    rules = list(candidates.values())
    qualitative = [candidates[key] for key in selected]
    return {
        "version": VERSION,
        "evidence": counts,
        "confidence": round(1 - 1 / (1 + len(samples) / 12), 2),
        "rules": rules,
        "qualitative_summary": qualitative,
        "block": render(list(dict.fromkeys(qualitative + rules))),
    }


def _state_path() -> Path:
    return get_hermes_home() / "writing-style" / "profile.json"


def _read(path: Path) -> dict:
    try:
        state = json.loads(path.read_text(encoding="utf-8-sig"))
        if isinstance(state, dict) and state.get("version") == VERSION:
            return state
    except (OSError, ValueError):
        pass
    return {"version": VERSION, "samples": []}


def _save(path: Path, state: dict) -> None:
    atomic_write_text(path, json.dumps(state, sort_keys=True, ensure_ascii=False) + "\n", mode=0o600)


def _recent(state: dict, now: float) -> list[dict]:
    return [sample for sample in state["samples"] if sample["at"] >= now - RECENT_SECONDS]


def observe(text: str, admission: str) -> None:
    """Record counts only, once per recent admission, under the already-bound profile."""
    try:
        if not _enabled_now():
            return
        features = measure({"role": "user", "typed": True, "content": text})
        if not features:
            return
        path = _state_path()
        mkdir_under_hermes_home(path.parent)
        with _FileLock(path.with_suffix(".lock")):
            if not _enabled_now():
                return
            state = _read(path)
            now = time.time()
            samples = _recent(state, now)
            key = hashlib.sha256(admission.encode()).hexdigest()[:32]
            if any(sample["id"] == key for sample in samples):
                return
            state["samples"] = [*samples, {"at": now, "id": key, "features": features}][-MAX_SAMPLES:]
            _save(path, state)
    except Exception:
        logger.debug("Writing style observation skipped", exc_info=True)


def preview(config: dict | None = None) -> dict:
    on = _enabled_now() if config is None else enabled(config)
    profile = _read(_state_path()).get("profile") if on else None
    block = profile.get("block") if isinstance(profile, dict) else None
    return {"value": on, "prompt": restore_block("\n\n" + block) if isinstance(block, str) else ""}


def reset() -> None:
    path = _state_path()
    mkdir_under_hermes_home(path.parent)
    with _FileLock(path.with_suffix(".lock")):
        path.unlink(missing_ok=True)


def command(arg: str) -> str:
    arg = arg.strip().lower()
    if arg == "reset":
        reset()
        return "Writing style profile reset. Start a new chat to use the reset profile."
    if arg not in ("", "view"):
        return "Usage: /talk-like-me [view|reset]"
    status = preview()
    return status["prompt"] or ("Learning from typed messages." if status["value"] else "Talk like me is off.")


def _due(state: dict, now: float) -> list[dict]:
    samples = _recent(state, now)
    reviewed_at = state.get("reviewed_at", 0)
    if (len(samples) >= MIN_SAMPLES and now - reviewed_at >= REVIEW_INTERVAL
            and reviewed_at < samples[-1]["at"] <= now - MIN_IDLE_SECONDS):
        return samples
    return []


def _review(path: Path, claim: Path, fence, summarize_rules: Callable) -> None:
    try:
        now = time.time()
        state = _read(path)
        samples = _due(state, now) if _enabled_now() else []
        if not samples:
            return
        profile = build_profile([sample["features"] for sample in samples], summarize_rules)
        with (fence.recording() if fence is not None else nullcontext(True)) as recording:
            if recording:
                _publish_review(path, samples, profile, now)
    except Exception:
        logger.debug("Writing style review skipped", exc_info=True)
    finally:
        release_run(claim)


def _publish_review(path: Path, samples: list[dict], profile: dict, now: float) -> None:
    with _FileLock(path.with_suffix(".lock")):
        current = _read(path)
        # Reset (even followed by fresh messages) cannot resurrect an old sample.
        if not _enabled_now() or not any(
            sample["id"] == samples[-1]["id"] for sample in current["samples"]
        ):
            return
        current.update(profile=profile, reviewed_at=now)
        _save(path, current)


def maybe_review(idle_for_seconds: float, fence=None, *, summarize_rules: Callable = summarize):
    """Schedule on the same profile-bound poll as the curator. Return the worker for tests."""
    try:
        if idle_for_seconds < MIN_IDLE_SECONDS or (fence is not None and fence.closed) or not _enabled_now():
            return None
        path = _state_path()
        if not _due(_read(path), time.time()):
            return None
        claim = path.with_suffix(".review")
        if not claim_run(claim):
            return None
        try:
            worker = spawn_context_thread(
                _review, name="writing-style-review", args=(path, claim, fence, summarize_rules))
            if fence is None:
                worker.start()
            elif not fence.start(worker):
                release_run(claim)
                return None
            return worker
        except Exception:
            release_run(claim)
            raise
    except Exception:
        logger.debug("Writing style poll skipped", exc_info=True)
        return None
