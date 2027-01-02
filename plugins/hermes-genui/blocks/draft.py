"""draft: words written for the reader to edit in place and send back (an email, a post, a note)."""

from .common import has_text, safe_text, short_text

MAX_DRAFT = 8_000


def check_draft(block: dict, path: str) -> list[tuple[str, str]]:
    """{"text": "Hi Sam, …", "title": "Email to Sam"} → [];  {"title": "Email"} → [(path, "draft needs text: …")]"""
    if not has_text(block.get("text")) or not short_text(block.get("text"), MAX_DRAFT):
        return [(path, f"draft needs text: the words to edit, up to {MAX_DRAFT:,} characters")]
    if not short_text(block.get("title"), 80) or not short_text(block.get("send"), 30):
        return [(path, "title is text of at most 80 characters, send (the button) of at most 30")]
    return []


def text_draft(block: dict) -> str:
    title, words = safe_text(block.get("title")), safe_text(block.get("text"), MAX_DRAFT, inline=False)
    return "\n\n".join(t for t in (f"**{title}**" if title else "", words) if t)
