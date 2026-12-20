"""The bounded formula grammar, worked out the way Hermes Desktop reads it (formula.rs), for the text fallback.

Numbers, names, + - * / ^ ( ), comparisons (< <= > >= == !=, giving 1 or 0), a lazy if(c, a, b) and the plain
helpers: min, max, abs, round(x[, places]), floor, ceil, clamp(x, low, high), mod(a, b), pct(part, whole). No loops,
no recursion beyond the expression's own nesting, and a fuel budget, so any formula is read in bounded time. The
financial helpers (emi, sip, ...) give None here: the text shows the formula, and Desktop works it out.
"""

import math

from .calculator import FORMULA_TOKEN, _tokens
from .common import MAX_STRING

# Binding strength of each operator: comparisons loosest, ^ tightest (and right-associative).
PRECEDENCE = {"<": 1, "<=": 1, ">": 1, ">=": 1, "==": 1, "!=": 1, "+": 2, "-": 2, "*": 3, "/": 3, "^": 4}
FUEL = 256


class _Unreadable(Exception):
    pass


def _compare(op: str, a: float, b: float) -> float:
    return float({"<": a < b, "<=": a <= b, ">": a > b, ">=": a >= b, "==": a == b, "!=": a != b}[op])


def _apply(op: str, a: float, b: float) -> float:
    if op in ("+", "-"):
        return a + b if op == "+" else a - b
    if op == "*":
        return a * b
    if op == "/":
        if b == 0:
            raise _Unreadable("divides by zero")
        return a / b
    if op == "^":
        return math.pow(a, b)
    return _compare(op, a, b)


def _half_away(x: float) -> float:
    """Rounding as Desktop rounds (half away from zero), not Python's half to even: 2.5 → 3;  -2.5 → -3."""
    return math.copysign(math.floor(abs(x) + 0.5), x)


def _round(args: list[float]) -> float:
    if len(args) == 1:
        return _half_away(args[0])
    places = 10 ** _half_away(args[1])
    return _half_away(args[0] * places) / places


HELPERS = {
    "min": lambda a: min(a) if a else None,
    "max": lambda a: max(a) if a else None,
    "abs": lambda a: abs(a[0]) if len(a) == 1 else None,
    "round": lambda a: _round(a) if len(a) in (1, 2) else None,
    "floor": lambda a: float(math.floor(a[0])) if len(a) == 1 else None,
    "ceil": lambda a: float(math.ceil(a[0])) if len(a) == 1 else None,
    "clamp": lambda a: min(max(a[0], a[1]), a[2]) if len(a) == 3 and a[1] <= a[2] else None,
    "mod": lambda a: a[0] - a[1] * math.floor(a[0] / a[1]) if len(a) == 2 and a[1] != 0 else None,
    "pct": lambda a: a[0] / a[1] * 100 if len(a) == 2 and a[1] != 0 else None,
}


class _Reader:
    """A Pratt reader over the tokens, working values out as it goes; `if` reads both branches but keeps one. With
    `shape_only`, every name and helper call reads as 1 and nothing is worked out: only the grammar is checked."""

    def __init__(self, tokens: list[str], names: dict[str, float], shape_only: bool = False):
        self.tokens, self.names, self.at, self.fuel = tokens, names, 0, FUEL
        self.shape_only = shape_only

    def peek(self) -> str | None:
        return self.tokens[self.at] if self.at < len(self.tokens) else None

    def take(self) -> str:
        if self.at >= len(self.tokens):
            raise _Unreadable("ends early")
        self.at += 1
        return self.tokens[self.at - 1]

    def expect(self, token: str) -> None:
        if self.take() != token:
            raise _Unreadable(f"expected {token}")

    def expr(self, least: int = 0) -> float:
        self.fuel -= 1
        if self.fuel < 0:
            raise _Unreadable("too long")
        left = self.prefix()
        while (op := self.peek()) in PRECEDENCE and PRECEDENCE[op] >= least:
            self.take()
            right = self.expr(PRECEDENCE[op] if op == "^" else PRECEDENCE[op] + 1)
            left = 1.0 if self.shape_only else _apply(op, left, right)
        return left

    def prefix(self) -> float:
        part = self.take()
        if part == "-":
            return -self.expr(4)
        if part == "+":
            return self.expr(4)
        if part == "(":
            value = self.expr()
            self.expect(")")
            return value
        if part[0].isdigit() or part[0] == ".":
            return float(part)
        if not (part[0].isalpha() or part[0] == "_"):
            raise _Unreadable(f"{part!r} has nothing before it")
        if self.peek() == "(":
            return self.call(part)
        if part in self.names or self.shape_only:
            return 1.0 if self.shape_only else float(self.names[part])
        raise _Unreadable(f"unknown {part}")

    def call(self, name: str) -> float:
        self.expect("(")
        args: list[float] = []
        if self.peek() == ")":
            self.take()
        else:
            while True:
                args.append(self.expr())
                if len(args) > 10:
                    raise _Unreadable("too many arguments")
                if self.take() == ")":
                    break
                if self.tokens[self.at - 1] != ",":
                    raise _Unreadable("expected ,")
        if self.shape_only:
            return 1.0
        if name == "if" and len(args) == 3:
            return args[1] if args[0] != 0 else args[2]
        helper = HELPERS.get(name)
        value = helper(args) if helper else None
        if value is None:
            raise _Unreadable(f"can't work out {name}")
        return float(value)


def grammar_problem(formula: str) -> str | None:
    """Why a formula whose words are fine still can't be read (an operator with nothing after it, a stray comma), or
    None. Names and helpers are formula_problem's business; this reads only the shape.

    "people >" → "formula can't be read: it ends early";  "if(a, b c)" → "formula can't be read: expected ,"
    """
    tokens = _tokens(formula, FORMULA_TOKEN) if isinstance(formula, str) else None
    if not tokens:
        return "formula can't be read"
    reader = _Reader(tokens, {}, shape_only=True)
    try:
        reader.expr()
    except _Unreadable as why:
        return f"formula can't be read: {why}"
    except (ValueError, OverflowError):
        return "formula can't be read"
    return None if reader.at == len(tokens) else f"formula can't be read: {tokens[reader.at]!r} is left over"


def evaluate(formula: object, names: dict[str, float]) -> float | None:
    """The formula's value with these names, or None when it can't be read or worked out here (a financial helper,
    a division by zero, a result that isn't a finite number).

    ("total*(1+tip/100)/people", {"total": 86.4, "tip": 18, "people": 3}) → 33.984
    ("if(people>8, 1, 0)", {"people": 9}) → 1.0;  ("-2^2", {}) → -4.0;  ("emi(p, r, n)", ...) → None
    """
    if not isinstance(formula, str) or len(formula) > MAX_STRING:
        return None
    tokens = _tokens(formula, FORMULA_TOKEN)
    if not tokens:
        return None
    reader = _Reader(tokens, names)
    try:
        value = reader.expr()
    except (_Unreadable, ValueError, OverflowError, ZeroDivisionError):
        return None
    if reader.at != len(tokens) or not math.isfinite(value):
        return None
    return value
