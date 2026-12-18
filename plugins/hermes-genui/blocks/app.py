"""app: a small live tool the model writes as data: named numbers (state), controls bound to them, results worked out
from formulas, buttons that set state with formulas, notes that show when a formula is true, and text with {formula}
holes. Hermes Desktop runs it; nothing runs code. Formulas use the calculator's bounded grammar (no loops, no
recursion, no string operations), so every app is a fixed set of expressions over at most 8 numbers.

    {"type": "app", "title": "Split the bill", "state": {"total": 86.4, "people": 3, "tip": 18},
     "controls": [{"kind": "stepper", "bind": "people", "label": "People", "min": 1, "max": 20}],
     "show": [{"label": "Each pays", "formula": "total*(1+tip/100)/people", "unit": "$", "big": true}],
     "actions": [{"label": "Reset", "set": {"people": 3}}]}
"""

import re

from .calculator import FORMULA_HELPERS, INPUT_ID, PLACEHOLDER, formula_problem
from .common import (
    NO_SEND, acts_before_the_model, first_of, fmt_num, has_text, is_number, safe_text, short_text,
)
from .formula import evaluate, grammar_problem

MAX_NAMES, MAX_CONTROLS, MAX_SHOW, MAX_ACTIONS, MAX_WHEN, MAX_OPTIONS = 8, 6, 6, 4, 4, 6
TITLE, LABEL, UNIT, TEXT = 80, 40, 12, 300
KINDS = ("number", "stepper", "slider", "choice", "toggle")
TONES = ("good", "warn", "bad", "info")
KNOWN = "a state key or a control's bind"
CURRENCY = "$€£¥₹"


def _is_name(value: object) -> bool:
    return isinstance(value, str) and re.fullmatch(INPUT_ID, value) is not None and value not in FORMULA_HELPERS


def _formula_problem(formula: object, names: set[str]) -> str | None:
    """The calculator's check (words, names, helpers, brackets), then the grammar: "people >" is refused here rather
    than showing "–" in Desktop."""
    return formula_problem(formula, names, KNOWN) or grammar_problem(formula)  # type: ignore[arg-type]


def _items(block: dict, key: str, most: int) -> list | None:
    """The block's list under `key` ([] when absent), or None when it isn't a list of at most `most`."""
    value = block.get(key, [])
    return value if isinstance(value, list) and len(value) <= most else None


def check_app(block: dict, path: str) -> list[tuple[str, str]]:
    """State of at most 8 named numbers, up to 6 controls bound to names, up to 6 results, 4 buttons and 4 notes, and
    text: every formula (and every {formula} in text) uses only the names and the helpers.

    state = {"2x": 1} → [("0.state", 'state maps names like "total" to numbers or true/false')]
    controls = [{"kind": "dial", "bind": "x"}] → [("0.controls.0", 'unknown control kind "dial": use number, ...')]
    show = [{"label": "Each", "formula": "total/guests"}] → [("0.show.0", 'formula uses "guests", which is not ...')]
    """
    shape = _shape_problems(block)
    if shape:
        return [(path, why) for why in shape]
    names = set(block.get("state", {}))
    problems = _control_problems(block.get("controls", []), path, names)
    if len(names) > MAX_NAMES:
        return [*problems, (path, f"an app keeps at most {MAX_NAMES} names (state keys and controls' binds)")]
    problems += _show_problems(block.get("show", []), path, names)
    problems += _action_problems(block.get("actions", []), path, names)
    problems += _when_problems(block.get("when", []), path, names)
    why = _template_problem(block.get("text"), names)
    if why:
        problems.append((f"{path}.text", why))
    return problems


def _shape_problems(block: dict) -> list[str]:
    """The block's own fields and list sizes, read before anything inside them."""
    state = block.get("state", {})
    if not isinstance(state, dict) or not all(_is_name(k) and (is_number(v) or isinstance(v, bool))
                                              for k, v in state.items()):
        return ['state maps names like "total" to numbers or true/false (not a helper\'s name)']
    limits = (("controls", MAX_CONTROLS), ("show", MAX_SHOW), ("actions", MAX_ACTIONS), ("when", MAX_WHEN))
    wrong = [f"{key} is a list of at most {most}" for key, most in limits if _items(block, key, most) is None]
    if wrong:
        return wrong
    if not short_text(block.get("title"), TITLE) or not short_text(block.get("text"), TEXT):
        return [f"title is text of at most {TITLE} characters, text of at most {TEXT}"]
    if not block.get("controls") and not block.get("actions"):
        return ["an app needs at least one control or action, or it is a calculator: give controls or actions"]
    if not block.get("show") and not has_text(block.get("text")):
        return ["an app shows something: give show (results) or text"]
    return []


def _control_problems(controls: list, path: str, names: set[str]) -> list[tuple[str, str]]:
    """Each control: a known kind, a bind that names a number (new binds join `names`), a short label and unit, and
    the kind's own fields. Two controls never share a bind."""
    problems: list[tuple[str, str]] = []
    bound: set[str] = set()
    for i, control in enumerate(controls):
        where = f"{path}.controls.{i}"
        why = _control_problem(control, bound)
        if why:
            problems.append((where, why))
            continue
        bound.add(control["bind"])
        names.add(control["bind"])
    return problems


def _control_problem(control: object, bound: set[str]) -> str | None:
    if not isinstance(control, dict):
        return "control is an object: {kind, bind, label}"
    kind = control.get("kind")
    if kind not in KINDS:
        return f'unknown control kind "{kind}": use number, stepper, slider, choice or toggle'
    bind = control.get("bind")
    if not _is_name(bind):
        return 'control needs a bind like "people" (the state key it changes; not a helper\'s name)'
    if bind in bound:
        return f'bind "{bind}" is used by two controls'
    if not short_text(control.get("label"), LABEL) or not short_text(control.get("unit", control.get("suffix")), UNIT):
        return f"label is text of at most {LABEL} characters, unit of at most {UNIT}"
    return _range_problem(control) if kind != "choice" else _options_problem(control.get("options"))


def _range_problem(control: dict) -> str | None:
    """min, max and step, each a number when given; max above min; a slider needs both ends; step above 0."""
    low, high, step = control.get("min"), control.get("max"), control.get("step")
    if any(v is not None and not is_number(v) for v in (low, high, step)):
        return "min, max and step are numbers"
    if control["kind"] == "slider" and (low is None or high is None):
        return "a slider needs min and max"
    if low is not None and high is not None and high <= low:
        return "max must be above min"
    if step is not None and step <= 0:
        return "step must be above 0"
    return None


def _options_problem(options: object) -> str | None:
    """A choice's 2-6 options, each a number or {value: number, label}."""
    if not isinstance(options, list) or not 2 <= len(options) <= MAX_OPTIONS:
        return f"a choice needs 2-{MAX_OPTIONS} options"
    for option in options:
        value = option.get("value") if isinstance(option, dict) else option
        if not is_number(value):
            return "each option is a number or {value: number, label}"
        if isinstance(option, dict) and not short_text(option.get("label"), LABEL):
            return f"an option's label is text of at most {LABEL} characters"
    return None


def _show_problems(show: list, path: str, names: set[str]) -> list[tuple[str, str]]:
    problems = []
    for i, item in enumerate(show):
        where = f"{path}.show.{i}"
        if not isinstance(item, dict) or not has_text(item.get("label")) or not short_text(item["label"], LABEL):
            problems.append((where, f"a result needs a label of at most {LABEL} characters and a formula"))
        elif not short_text(item.get("unit"), UNIT):
            problems.append((where, f"unit is text of at most {UNIT} characters"))
        elif item.get("decimals") is not None and item["decimals"] not in range(5):
            problems.append((where, "decimals is 0-4"))
        elif why := _formula_problem(item.get("formula"), names):
            problems.append((where, why))
    return problems


def _action_problems(actions: list, path: str, names: set[str]) -> list[tuple[str, str]]:
    problems = []
    for i, action in enumerate(actions):
        why = _action_problem(action, names)
        if why:
            problems.append((f"{path}.actions.{i}", why))
    return problems


def _action_problem(action: object, names: set[str]) -> str | None:
    """A button: a label, and `set` ({name: formula or number}, worked out on the current state) and/or `send` (a
    message with {formula} holes, sent like any button's)."""
    if not isinstance(action, dict) or not has_text(action.get("label")) or not short_text(action["label"], LABEL):
        return f"a button needs a label of at most {LABEL} characters"
    changes, send = action.get("set"), action.get("send")
    if changes is None and send is None:
        return "a button needs set ({name: formula}) or send (a message)"
    if changes is not None:
        if not isinstance(changes, dict) or not changes:
            return 'set maps names to formulas or numbers: {"score": "score+1"}'
        for key, value in changes.items():
            if key not in names:
                return f'set changes "{key}", which is not {KNOWN}'
            why = None if is_number(value) or isinstance(value, bool) else _formula_problem(value, names)
            if why:
                return f"set.{key}: {why}"
    if send is not None:
        if not has_text(send) or len(send) > TEXT:
            return f"send is a message of at most {TEXT} characters"
        if acts_before_the_model(send):
            return NO_SEND
        return _template_problem(send, names)
    return None


def _when_problems(when: list, path: str, names: set[str]) -> list[tuple[str, str]]:
    problems = []
    for i, note in enumerate(when):
        where = f"{path}.when.{i}"
        if not isinstance(note, dict) or not has_text(note.get("text")) or not short_text(note["text"], TEXT):
            problems.append((where, f"a note needs if (a formula) and text of at most {TEXT} characters"))
        elif note.get("tone") is not None and note["tone"] not in TONES:
            problems.append((where, "tone is good, warn, bad or info"))
        elif why := _formula_problem(note.get("if"), names):
            problems.append((where, f"if: {why}"))
        elif why := _template_problem(note["text"], names):
            problems.append((where, why))
    return problems


def _template_problem(text: object, names: set[str]) -> str | None:
    """Each {formula} hole in a text, read as a formula; None for no text or good holes."""
    if not isinstance(text, str):
        return None
    for hole in PLACEHOLDER.findall(text):
        why = _formula_problem(hole, names)
        if why:
            return f"{{{hole}}}: {why}"
    return None


# --- plain text ---------------------------------------------------------------------------------------------------


def initial_state(block: dict) -> dict[str, float]:
    """The numbers an app starts with: its state (true/false as 1/0), then each control's bind not in it at the
    control's start (a choice's first option, a toggle off, a range's min or 0).

    {"state": {"n": 2, "on": True}, "controls": [{"kind": "stepper", "bind": "k", "min": 1}]} → {"n": 2, "on": 1, "k": 1}
    """
    state = {k: float(v) for k, v in (block.get("state") or {}).items()
             if _is_name(k) and (is_number(v) or isinstance(v, bool))}
    for control in block.get("controls") or []:
        if isinstance(control, dict) and _is_name(control.get("bind")) and control["bind"] not in state:
            state[control["bind"]] = _start(control)
    return state


def _start(control: dict) -> float:
    if control.get("kind") == "choice":
        options = control.get("options") or [0]
        first = options[0].get("value") if isinstance(options[0], dict) else options[0]
        return float(first) if is_number(first) else 0.0
    low = control.get("min")
    return float(low) if is_number(low) and control.get("kind") != "toggle" else 0.0


def amount(value: float, unit: str, decimals: int | None = None) -> str:
    """A worked-out number with its unit, the way Desktop shows it: a currency sign leads and keeps two places.

    (33.984, "$") → "$33.98";  (18, "%") → "18%";  (2.5, "kg") → "2.5 kg";  (1200, "") → "1,200"
    """
    currency = bool(unit) and unit[0] in CURRENCY
    if decimals is None and currency:
        decimals = 2
    number = f"{value:,.{decimals}f}" if decimals is not None else fmt_num(value)
    if not unit:
        return number
    if currency:
        sign, rest = unit[:1], unit[1:].strip()
        return f"{sign}{number}" + (f" {rest}" if rest else "")
    return f"{number}{unit}" if unit == "%" else f"{number} {unit}"


def fill(text: str, state: dict[str, float]) -> str:
    """A text with each {formula} hole worked out ("–" when it can't be here): "Pay {a*2}" → "Pay 8"."""
    return PLACEHOLDER.sub(lambda m: _hole(m.group(1), state), text)


def _hole(formula: str, state: dict[str, float]) -> str:
    value = evaluate(formula, state)
    return "–" if value is None else fmt_num(round(value, 2))


def _control_line(block: dict, state: dict[str, float]) -> str:
    parts = []
    for control in (block.get("controls") or [])[:MAX_CONTROLS]:
        if not isinstance(control, dict) or control.get("bind") not in state:
            continue
        label = first_of(control, "label", "bind", limit=LABEL)
        value = state[control["bind"]]
        if control.get("kind") == "toggle":
            parts.append(f"{label} {'on' if value else 'off'}")
        else:
            parts.append(f"{label} {amount(value, safe_text(control.get('unit', control.get('suffix')), UNIT))}")
    return " · ".join(parts)


def _result_lines(block: dict, state: dict[str, float]) -> list[str]:
    lines = []
    for item in (block.get("show") or [])[:MAX_SHOW]:
        if not isinstance(item, dict) or not safe_text(item.get("label")):
            continue
        label, value = safe_text(item["label"], LABEL), evaluate(item.get("formula"), state)
        decimals = item.get("decimals") if item.get("decimals") in range(5) else None
        shown = (amount(value, safe_text(item.get("unit"), UNIT), decimals) if value is not None
                 else f"worked out in Hermes Desktop ({safe_text(item.get('formula'))})")
        lines.append(f"- **{label}: {shown}**" if item.get("big") is True else f"- {label}: {shown}")
    return lines


def text_app(block: dict) -> str:
    """The app at its starting state: its title, the controls' values, each result worked out (or its formula, when
    it needs Desktop), the notes whose condition holds, its text, and what it can do in Desktop.

    → "**Split the bill**\\nBill $86.40 · People 3 · Tip 18%\\n- **Each pays: $33.98**\\n_In Hermes Desktop: …_"
    """
    state = initial_state(block)
    title = safe_text(block.get("title"), TITLE)
    lines = [f"**{title}**"] if title else []
    if controls := _control_line(block, state):
        lines.append(controls)
    lines += _result_lines(block, state)
    for note in (block.get("when") or [])[:MAX_WHEN]:
        if isinstance(note, dict) and evaluate(note.get("if"), state) and has_text(note.get("text")):
            lines.append(f"> {safe_text(fill(note['text'], state))}")
    if has_text(block.get("text")):
        lines.append(safe_text(fill(block["text"], state)))
    buttons = [safe_text(a.get("label"), LABEL) for a in (block.get("actions") or [])[:MAX_ACTIONS]
               if isinstance(a, dict)]
    if block.get("controls") or buttons:
        lines.append("_Live in Hermes Desktop" + (f": {', '.join(b for b in buttons if b)}" if buttons else "") + "._")
    return "\n".join(lines) if len(lines) > (1 if title else 0) else ""
