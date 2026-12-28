"""Chats that link to other chats, by id or by an agent's name (`PARITY_SESSION_REF=1`)."""
SESSION_LINKS = "fixture-session-links"
AGENT_NAMES = "fixture-agent-names"


def seed_session_links(sessions):
    """A reply citing stored chats: one past the first sidebar page (titled by the stored
    listing), one in it, a missing one, another profile's, and one in code. Then a reply naming
    agents: two with a thread and one without."""
    if "synthetic-005" not in sessions:
        return
    sessions["synthetic-005"]["title"] = "Root-cause the Dec 15 gateway outage and harden rollback and cutover"
    reply = ("Earlier work: @session:default/synthetic-005, then @session:default/synthetic-090. "
             "Again (@session:synthetic-005).\n\n"
             "Gone: @session:default/missing-404; elsewhere: @session:work/synthetic-006.\n\n"
             "Literal: `@session:default/synthetic-007`")
    sessions[SESSION_LINKS] = {"title": "Session links", "messages": [
        {"role": "user", "content": "Which chats covered the outage?"},
        {"role": "assistant", "content": reply}],
        "running": False, "seq": 0, "generation": 0, "prompts": []}
    sessions["synthetic-081"].update(agent_name="Gwen", title="Polish the release notes", running=True,
                                          latest="Running the changelog check")
    sessions["synthetic-080"].update(agent_name="Hope", title="Tidy the icon set")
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
        {"role": "assistant", "content": "It is mine. I fixed the line and told Iris."},
        {"role": "user", "content": "Good. Open the pull request."}]
