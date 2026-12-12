"""Credential and media adapters shared by auxiliary provider routes."""
from typing import Any, Callable, Optional


def _resolve_nous_public_api(
    *, api_key: Optional[str | Callable[[], str]] = None, base_url: Optional[str] = None,
) -> Optional[tuple[str, str]]:
    from hermes_cli.auth_constants import AuthError
    from hermes_cli.auth_nous import public_api_credentials

    if callable(api_key):
        return None
    try:
        return _creds_pair(public_api_credentials(api_key=api_key, base_url=base_url))
    except AuthError:
        return None


def _nous_portal_inference_enabled() -> bool:
    from hermes_cli.auth_nous import nous_distribution_policy

    return nous_distribution_policy().portal_inference


def _creds_pair(creds: dict[str, Any]) -> Optional[tuple[str, str]]:
    """``(api_key, base_url)`` from a runtime-credentials dict, or None when either is missing."""
    api_key = str(creds.get("api_key") or "").strip()
    base_url = str(creds.get("base_url") or "").strip().rstrip("/")
    if not api_key or not base_url:
        return None
    return api_key, base_url


# OpenAI block type → (Anthropic block type, default media type for data: URLs). MiniMax's
# Anthropic-compatible endpoint wants type="video" (not "video_url"/"input_video") with the same
# ``source`` shape as "image".
_ANTHROPIC_MEDIA_BLOCKS = {"image_url": ("image", "image/png"), "video_url": ("video", "video/mp4")}


def _convert_openai_images_to_anthropic(messages: list) -> list:
    """Convert OpenAI ``image_url``/``video_url`` blocks to Anthropic ``image``/``video``;
    only list-content messages with such blocks change."""
    converted = []
    for msg in messages:
        content = msg.get("content")
        if not isinstance(content, list):
            converted.append(msg)
            continue
        new_content = []
        changed = False
        for block in content:
            block_type = block.get("type")
            if block_type not in _ANTHROPIC_MEDIA_BLOCKS:
                new_content.append(block)
                continue
            url = (block.get(block_type) or {}).get("url", "")
            anth_type, media_type = _ANTHROPIC_MEDIA_BLOCKS[block_type]
            if url.startswith("data:"):
                header, _, b64data = url.partition(",")
                if ":" in header and ";" in header:
                    media_type = header.split(":", 1)[1].split(";", 1)[0]
                source = {"type": "base64", "media_type": media_type, "data": b64data}
            else:
                source = {"type": "url", "url": url}
            new_content.append({"type": anth_type, "source": source})
            changed = True
        converted.append({**msg, "content": new_content} if changed else msg)
    return converted
