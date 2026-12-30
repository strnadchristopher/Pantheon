#!/usr/bin/env python3
# MIT License. Shared helpers for the docx skill scripts.
"""Shared helpers: paragraph iteration and run-preserving text replacement."""
from __future__ import annotations


def iter_all_paragraphs(doc, include_headers_footers: bool = True):
    """Yield every paragraph in body, tables (recursively), headers, footers."""
    yield from _iter_container(doc)
    if include_headers_footers:
        for section in doc.sections:
            for part in (
                section.header, section.footer,
                section.first_page_header, section.first_page_footer,
                section.even_page_header, section.even_page_footer,
            ):
                if part is not None:
                    yield from _iter_container(part)


def _iter_container(container):
    yield from container.paragraphs
    for table in container.tables:
        yield from _iter_table(table)


def _iter_table(table):
    for row in table.rows:
        for cell in row.cells:
            yield from cell.paragraphs
            for nested in cell.tables:
                yield from _iter_table(nested)


def iter_part_roots(doc):
    """Yield the XML root of the body plus every header/footer part."""
    yield doc.element.body
    seen = set()
    for section in doc.sections:
        for part in (
            section.header, section.footer,
            section.first_page_header, section.first_page_footer,
            section.even_page_header, section.even_page_footer,
        ):
            if part is not None and id(part._element) not in seen:
                seen.add(id(part._element))
                yield part._element


def replace_in_paragraph(para, old: str, new: str) -> int:
    """Replace `old` with `new` in a paragraph, preserving run formatting.

    Matches come from the original text, so a replacement that contains `old`
    is never matched again. A match inside one run keeps that run's
    formatting; a match spanning runs takes the formatting of the run it
    starts in. Returns number of replacements made.
    """
    runs = para.runs
    full = "".join(r.text for r in runs)
    if not old or old not in full:
        return 0
    starts = []
    at = full.find(old)
    while at >= 0:
        starts.append(at)
        at = full.find(old, at + len(old))
    bounds = []  # (start, end) of each run in the original text
    pos = 0
    for r in runs:
        bounds.append((pos, pos + len(r.text)))
        pos = bounds[-1][1]
    # Right to left, so the offsets of the matches still to do stay valid.
    for start in reversed(starts):
        end = start + len(old)
        insert = new
        for run, (r_start, r_end) in zip(runs, bounds):
            if r_end <= start or r_start >= end:
                continue
            t = run.text
            run.text = t[:max(start - r_start, 0)] + insert + t[min(end, r_end) - r_start:]
            insert = ""  # the rest of a spanning match is only removed
    return len(starts)
