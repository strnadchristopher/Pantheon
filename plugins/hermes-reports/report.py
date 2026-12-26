"""``create-report``: check what the thread reports, write the page, say where it is.

The model sends facts and the page is drawn here, so every report looks the same and every percentage is worked out
from the numbers sent. The page lands under ``<home>/artifacts/reports``, where the artifact index knows it by.
"""

from __future__ import annotations

from datetime import datetime
import json
from pathlib import Path
import re
from typing import Annotated, Any, Literal
from uuid import uuid4

from pydantic import BaseModel, ConfigDict, Field, ValidationError, model_validator

from agent.redact import redact_sensitive_text
from gateway.platforms.base import validate_media_delivery_path
from hermes_cli.artifacts import IMAGES, data_uri, reports
from hermes_constants import get_hermes_home

from .page import render

NAME = "create-report"
TOOLSET = "hermes_reports"
# Written into the page as base64, this stays under what the gateway sends in one read (16 MB).
IMAGE_BYTES = 10 * 1024 ** 2

DESCRIPTION = (
    "Create a report: one self-contained HTML page on what this thread accomplished, kept as an artifact. Use it when "
    "the user asks for a report or a write-up of the results. Send only results that really happened in this thread: "
    "every number must come from output you saw (say where in the chart's source), and leave out a chart you have no "
    "numbers for. Run the measurement first if you need one. Say plainly what failed or is unfinished. Never include "
    "credentials or private data. Percent changes are worked out for you from before and after."
)


Unit = Annotated[str, Field(max_length=12)]


def _text(limit: int, description: str | None = None) -> Any:
    return Field(min_length=1, max_length=limit, description=description)


class _Part(BaseModel):
    model_config = ConfigDict(extra="forbid", allow_inf_nan=False)


class Stat(_Part):
    label: str = _text(60)
    value: float = Field(description="The result now.")
    before: float | None = Field(None, description="What it was at the start, when it was measured.")
    unit: Unit = ""
    better: Literal["lower", "higher"] | None = None


class Series(_Part):
    name: str = _text(40)
    values: list[float | None] = Field(description="One per label; null where nothing was measured.")


class Chart(_Part):
    type: Literal["bar", "line"]
    title: str = _text(100)
    unit: Unit = ""
    labels: list[Annotated[str, Field(max_length=40)]] = Field(min_length=1, max_length=60)
    series: list[Series] = Field(min_length=1, max_length=4)
    source: str = _text(200, "Where the numbers came from, e.g. the command that printed them.")

    @model_validator(mode="after")
    def _one_value_per_label(self):
        if any(len(line.values) != len(self.labels) for line in self.series):
            raise ValueError("every series needs one value per label")
        return self


class Picture(_Part):
    path: str = _text(2048, "Absolute path of a screenshot or mockup.")
    caption: str = _text(200)


class Table(_Part):
    columns: list[Annotated[str, Field(max_length=60)]] = Field(min_length=1, max_length=8)
    rows: list[list[str | int | float]] = Field(min_length=1, max_length=60)

    @model_validator(mode="after")
    def _one_cell_per_column(self):
        if any(len(row) != len(self.columns) for row in self.rows):
            raise ValueError("every row needs one cell per column")
        return self


class Section(_Part):
    heading: str = _text(100)
    text: str = Field("", max_length=6000, description="Markdown.")
    chart: Chart | None = None
    images: list[Picture] = Field([], max_length=8)
    table: Table | None = None


class Report(_Part):
    title: str = _text(100, "What was accomplished, as a headline.")
    summary: str = _text(600, "The outcome in one to three plain sentences.")
    stats: list[Stat] = Field([], max_length=6, description="The headline numbers.")
    sections: list[Section] = Field(min_length=1, max_length=12)


def _plain(node: Any, shared: dict[str, Any]) -> Any:
    """The schema without references, generated titles or defaults, which some providers refuse."""
    if isinstance(node, list):
        return [_plain(item, shared) for item in node]
    if not isinstance(node, dict):
        return node
    if "$ref" in node:
        return _plain(shared[node["$ref"].rpartition("/")[2]], shared)
    kinds = [kind for kind in node.get("anyOf", []) if kind != {"type": "null"}]
    if len(kinds) == 1 and "default" in node:  # An optional field: leaving it out is how it is empty.
        return _plain({**{key: value for key, value in node.items() if key != "anyOf"}, **kinds[0]}, shared)
    plain = {key: _plain(value, shared) for key, value in node.items() if key not in {"$defs", "title", "default", "properties"}}
    if "properties" in node:
        plain["properties"] = {name: _plain(value, shared) for name, value in node["properties"].items()}
    return plain


_RAW = Report.model_json_schema()
SCHEMA: dict[str, Any] = {"name": NAME, "description": DESCRIPTION, "parameters": _plain(_RAW, _RAW["$defs"])}


class Refused(ValueError):
    """What is wrong with the call, for the model to fix."""


def create_report(args: dict[str, Any], **_ids: Any) -> str:
    try:
        path = write(args)
    except Refused as exc:
        return json.dumps({"success": False, "error": str(exc)})
    return json.dumps({"success": True, "report": str(path), "next":
                       f"Put MEDIA:{path} on its own line in your reply so the user can open it."})


def write(args: dict[str, Any]) -> Path:
    try:
        report = Report.model_validate(_clean(args))
    except ValidationError as exc:
        problem = exc.errors(include_url=False)[0]
        raise Refused(f"{'.'.join(map(str, problem['loc'])) or 'report'}: {problem['msg']}") from exc
    pictures, budget = {}, IMAGE_BYTES
    for path in dict.fromkeys(image.path for section in report.sections for image in section.images):
        source = _image(path)
        budget -= source.stat().st_size
        if budget < 0:
            raise Refused("the images add up to more than 10 MB: send fewer or smaller ones")
        pictures[path] = data_uri(source)
    page = render(report, pictures, datetime.now().astimezone())
    slug = re.sub(r"[^a-z0-9]+", "-", report.title.lower()).strip("-")[:60] or "report"
    path = reports(get_hermes_home()) / f"{slug}-{uuid4().hex[:8]}.html"
    path.parent.mkdir(parents=True, exist_ok=True)
    path.write_text(page, encoding="utf-8")
    return path


def _image(path: str) -> Path:
    # The rule a delivered file passes: no credentials, nothing outside what may be shared.
    allowed = validate_media_delivery_path(path)
    if not allowed or Path(allowed).suffix.lower() not in IMAGES:
        raise Refused(f"image {path!r} is missing, is not an image, or may not be shared")
    return Path(allowed)


def _clean(value: Any, key: str = "") -> Any:
    """A copy without anything that looks like a credential."""
    if isinstance(value, dict):
        return {name: _clean(item, name) for name, item in value.items()}
    if isinstance(value, list):
        return [_clean(item) for item in value]
    if isinstance(value, str) and key != "path":
        return redact_sensitive_text(value, force=True, redact_url_credentials=True)
    return value
