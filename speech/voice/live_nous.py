"""GPT-Live on the user's Nous credits through the Nous tool gateway.

Ported from upstream hermes-agent #169675. A Nous account with paid access runs the GPT-Live API
call through the tool gateway's ``openai-live`` route (``POST {gateway}/v1/live/sessions`` with the
Nous access token, the Live API's own ``session.*`` data-channel events), billed per second to the
user's Nous credits. The gateway's opaque session id is closed once at hang-up
(``POST {gateway}/v1/live/sessions/{id}/close``, best effort: the gateway's 5-minute sweep settles a
missed close). The credential never reaches the client: the native gateway negotiates WebRTC.
"""

from __future__ import annotations

import json
import logging
import urllib.error
import urllib.request
from typing import Any, Optional
from urllib.parse import quote

from hermes_cli import nous_account
from hermes_cli.urllib_security import open_credentialed_url
from speech.voice import live_auth
from speech.voice.live_auth import LiveCredential
from tools import managed_tool_gateway

logger = logging.getLogger(__name__)

# The Nous tool gateway route for GPT-Live (``tool-gateway.<TOOL_GATEWAY_DOMAIN>/api/passthrough/openai-live``).
NOUS_GATEWAY_VENDOR = "openai-live"
SOURCE_NOUS = "Nous subscription"
_SDP_LIMIT = 256 * 1024

# What the gateway's close answers: 200 confirmed, 202 handed off (the gateway keeps closing and
# settles it itself), anything else (404: unknown id or another account's) unconfirmed.
RELEASE_CONFIRMED = "confirmed"
RELEASE_HANDED_OFF = "handed_off"
RELEASE_UNCONFIRMED = "unconfirmed"


def nous_login(read_only: bool) -> Optional[LiveCredential]:
    """The profile's Nous login on the ``openai-live`` route, or None. Paid access (or a free pool
    covering the route) only: the same entitlement, URL and token readers every managed tool uses.
    ``read_only`` (status) never refreshes, rewrites or fetches (``nous_route_readiness``); a call
    resolves the login for real."""
    try:
        if read_only:
            readiness = managed_tool_gateway.nous_route_readiness(
                NOUS_GATEWAY_VENDOR, managed_tool_gateway.build_vendor_passthrough_url)
            gateway = readiness.gateway if readiness.ready else None
        else:
            account = nous_account.get_nous_portal_account_info()
            entitled = bool(account.logged_in and account.tool_gateway_entitled_for(NOUS_GATEWAY_VENDOR))
            gateway = managed_tool_gateway.resolve_managed_tool_gateway(
                NOUS_GATEWAY_VENDOR, gateway_builder=managed_tool_gateway.build_vendor_passthrough_url
            ) if entitled else None
    except (ValueError, OSError) as exc:  # a bad TOOL_GATEWAY_SCHEME or an unreadable auth store
        logger.warning("GPT-Live: Nous credits are unavailable (%s)", type(exc).__name__)
        return None
    if gateway is None or not gateway.gateway_origin or not gateway.nous_user_token:
        return None
    return LiveCredential(gateway.nous_user_token, f"{gateway.gateway_origin.rstrip('/')}/v1",
                          live_auth.KIND_NOUS, SOURCE_NOUS)


def open_session(cred: LiveCredential, sdp_offer: str, session: dict[str, Any]) -> dict[str, Any]:
    """``POST {gateway}/v1/live/sessions``: the API key's request shape, on the Nous token. Returns
    ``{"session": {"id"}, "transport": {"type": "webrtc", "sdp"}}``; raises ``VendorRefusal``."""
    body = json.dumps({"session": session, "transport": {"type": "webrtc", "sdp": sdp_offer}}).encode("utf-8")
    req = urllib.request.Request(
        f"{cred.base_url}/live/sessions", data=body, method="POST",
        headers={"Authorization": f"Bearer {cred.bearer}", "Content-Type": "application/json"})
    try:
        with open_credentialed_url(req, timeout=15) as resp:
            result = json.loads(resp.read(2 * _SDP_LIMIT))
    except urllib.error.HTTPError as exc:
        with exc:
            raise live_auth.VendorRefusal(exc.code, exc.read(4096).decode("utf-8", "replace")) from None
    session_id = (result.get("session") or {}).get("id") if isinstance(result, dict) else None
    answer = ((result.get("transport") or {}).get("sdp") if isinstance(result, dict) else None)
    if not isinstance(answer, str) or not answer.startswith("v=0") or len(answer.encode("utf-8")) > _SDP_LIMIT:
        raise RuntimeError("GPT-Live on Nous returned an invalid SDP answer")
    return {"session": {"id": session_id if isinstance(session_id, str) else ""},
            "transport": {"type": "webrtc", "sdp": answer}}


def _close_bearer(opening: LiveCredential) -> str:
    """The session stays pinned to the Nous account that opened it (the gateway answers another
    account's close with 404), but a call can outlive the token it opened with: the current
    login's token is used when it is that same account, else the opening token."""
    try:
        current = managed_tool_gateway.read_nous_access_token()
    except OSError:
        return opening.bearer
    account = nous_account.nous_token_account(opening.bearer)
    if current and account is not None and nous_account.nous_token_account(current) == account:
        return current
    return opening.bearer


def release_session(cred: LiveCredential, release_id: str) -> str:
    """End a Nous-credits session on the gateway at hang-up, once, best effort (``RELEASE_*``)."""
    if not release_id:
        return RELEASE_UNCONFIRMED
    req = urllib.request.Request(f"{cred.base_url}/live/sessions/{quote(release_id, safe='')}/close",
                                 data=b"{}", method="POST",
                                 headers={"Authorization": f"Bearer {_close_bearer(cred)}",
                                          "Content-Type": "application/json"})
    try:
        with open_credentialed_url(req, timeout=20) as resp:
            status = resp.status
    except (urllib.error.URLError, OSError) as exc:  # HTTPError included: 404 is unconfirmed
        logger.warning("GPT-Live: the Nous gateway did not confirm closing a session (%s); its sweep settles it",
                       getattr(exc, "code", type(exc).__name__))
        return RELEASE_UNCONFIRMED
    return RELEASE_HANDED_OFF if status == 202 else RELEASE_CONFIRMED
