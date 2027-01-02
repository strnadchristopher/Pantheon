"""Chats that link to other chats, by id or by an agent's name (`PARITY_SESSION_REF=1`)."""
import os
import base64
import json
import struct
import time
import zlib

SESSION_LINKS = "fixture-session-links"
AGENT_NAMES = "fixture-agent-names"
TOLD = "Line 12 was mine and it is fixed. Run the changelog check again."
PETS = {f"pet-{at:02}": (at * 47 % 200 + 40, at * 91 % 200 + 40, at * 23 % 200 + 40) for at in range(60)}
BROKEN = "pet-03"


def pet_request(method, p):
    """``pet.gallery`` and ``pet.thumb`` over drawn pets, one without a picture. None for the rest."""
    if method == "pet.gallery":
        return {"enabled": False, "active": "", "pets": [
            {"slug": slug, "displayName": slug.replace("-", " ").title() + " of the Long Catalogue" * (at % 2), "installed": False, "generated": False,
             "spritesheetUrl": f"https://assets.petdex.dev/{slug}.webp"} for at, slug in enumerate(PETS)]}
    if method != "pet.thumb":
        return None
    slug = p["slug"]
    if slug == BROKEN or slug not in PETS:
        return {"ok": False, "slug": slug}
    clear, color = bytes(4), bytes((*PETS[slug], 255))
    lines = [b"\0" + b"".join(color if 12 <= x < 36 and 8 <= y < 48 else clear for x in range(48)) for y in range(52)]

    def chunk(kind, data):
        return struct.pack(">I", len(data)) + kind + data + struct.pack(">I", zlib.crc32(kind + data))
    png = (b"\x89PNG\r\n\x1a\n" + chunk(b"IHDR", struct.pack(">IIBBBBB", 48, 52, 8, 6, 0, 0, 0))
           + chunk(b"IDAT", zlib.compress(b"".join(lines))) + chunk(b"IEND", b""))
    return {"ok": True, "slug": slug, "dataUri": "data:image/png;base64," + base64.b64encode(png).decode()}


LOOKUPS = []


def link_lookup(p):
    """The first lookup of synthetic-005 fails, and the next page holds only a chat that mentions it."""
    if os.environ.get("PARITY_SESSION_REF") != "1" or p.get("query") != "synthetic-005" or p.get("picker"):
        return None
    LOOKUPS.append(p.get("cursor"))
    if len(LOOKUPS) == 1:
        raise ValueError("storage unavailable")
    if p.get("cursor") is None:
        return {"sessions": [{"session_id": SESSION_LINKS, "title": "Session links", "running": False}], "scope": "stored",
                "next_cursor": "0"}
    return None


def seed_session_links(sessions):
    """A reply citing stored chats: one past the first sidebar page (titled by the stored
    listing), one in it, a missing one, another profile's, and one in code. Then a reply naming
    agents: two with a thread and one without."""
    if "synthetic-005" not in sessions:
        return
    sessions["synthetic-004"].update(title="Archived cutover notes", archived=True)
    sessions["synthetic-005"]["title"] = "Root-cause the Dec 15 gateway outage and harden rollback and cutover"
    reply = ("Earlier work: @session:default/synthetic-005, then @session:default/synthetic-090. "
             "Again (@session:synthetic-005). Archived: @session:default/synthetic-004.\n\n"
             "Gone: @session:default/missing-404; elsewhere: @session:work/synthetic-006.\n\n"
             "Literal: `@session:default/synthetic-007`")
    sessions[SESSION_LINKS] = {"title": "Session links", "messages": [
        {"role": "user", "content": "Which chats covered the outage?"},
        {"role": "assistant", "content": reply}],
        "running": False, "seq": 0, "generation": 0, "prompts": []}
    sessions["synthetic-081"].update(agent_name="Gwen", title="Polish the release notes", running=True,
                                          latest="Running the changelog check")
    sessions["synthetic-080"].update(agent_name="Hope", title="Tidy the icon set")
    # An agent whose thread starts after anything the journey switches on.
    sessions["synthetic-079"].update(agent_name="Nova", started_at=time.time() + 86400)
    reply = ("Gwen has the release notes and Humphrey is not on a thread. I asked Hope to check the icons, "
             "and Gwen's draft lands first. Hope that helps.\n\n"
             "- **Hope**: starts after Gwen\n- `Gwen` in code and docs/Gwen.md stay plain")
    sessions[AGENT_NAMES] = {"title": "Agent names", "messages": [
        {"role": "user", "content": "What are Gwen and Hope doing?"},
        {"role": "assistant", "content": reply}],
        "running": False, "seq": 0, "generation": 0, "prompts": []}

    # Two agents wrote to Gwen's thread; the last question is the person's.
    def sent(name, sid, text):
        return {"role": "user", "content": f"From {name}, another project agent:\n\n{text}",
                "display_kind": "agent_message",
                "display_metadata": {"agent_message": {"agent_name": name, "session_id": sid}}}
    sessions["synthetic-081"]["messages"] = [
        {"role": "user", "content": "Polish the release notes."},
        {"role": "assistant", "content": "The draft is ready. I am checking the icon section."},
        sent("Hope", "synthetic-080", "All 14 toolbar icons use the new set. Only the **shapes** changed, not the names."),
        {"role": "assistant", "content": "Thanks to Hope's note, the icon section is final."},
        sent("Iris", "synthetic-082", "The changelog check fails on `docs/release.md`, line 12. Is that yours?"),
        {"role": "assistant", "content": "", "tool_calls": [{"id": "tell-iris", "function": {
            "name": "desktop_project", "arguments": json.dumps({"action": "message", "name": "Iris", "text": TOLD})}}]},
        {"role": "tool", "name": "desktop_project", "tool_call_id": "tell-iris", "content": "",
         "display_metadata": {"agent_messages_sent": [
             {"call": 0, "agent_name": "Iris", "session_id": "synthetic-082", "status": "queued",
              "role": "thread", "project": "Elsewhere"}]}},
        {"role": "assistant", "content": "It is mine. I fixed the line and told Iris."},
        {"role": "user", "content": "Good. Open the pull request."}]
