"""The sidebar's groups: status only, with a mark on the chats open in this window."""

import json
import time

from media_fixture import quadrant_png
from parity_driver import Window, apply_rect, require
from r5_acceptance import scroll_to, wheel

GROUPS = ("Needs You", "In Progress", "Done")


def group_of(frame, sid):
    """The heading a sidebar row sits under, or None while it is not painted."""
    anchors = frame["anchors"]
    if f"stored:{sid}" not in anchors:
        return None
    top = apply_rect(anchors[f"stored:{sid}"])[1]
    above = [(apply_rect(anchors[name])[1], name) for name in anchors
             if name.startswith("group-") and name != "group-new" and apply_rect(anchors[name])[1] <= top]
    return max(above)[1].removeprefix("group-") if above else None


def looks(window, out, name):
    """The staged sidebar in each look, for design review."""
    from shell_acceptance import set_appearance, walglass_theme
    for look in ("Light", "Dark"):
        set_appearance(window, look)
        window.ids.move(0, 0)
        time.sleep(0.4)
        window.png(out / f"sidebar-{name}-{look.lower()}.png")
    walglass_theme(window, out, True)
    window.ids.move(0, 0)
    time.sleep(0.4)
    window.png(out / f"sidebar-{name}-glass.png")
    set_appearance(window, "Dark")


def rows_under(frame, group):
    return [name for name in frame["anchors"] if name.startswith("stored:")
            and group_of(frame, name.removeprefix("stored:")) == group]


def sections_journey(window, out):
    """Every section folds to its heading, and a new window finds it folded."""
    frame = window.wait(lambda f: rows_under(f, "Done"), "no chat sits under Done")
    require(any(name.startswith("pills:") for name in frame["anchors"]), "no row shows its owner's pills")
    looks(window, out, "sections")
    window.click("group-In Progress")
    window.wait(lambda f: not rows_under(f, "In Progress"), "In Progress did not fold")
    require(rows_under(window.read(), "Done"), "folding In Progress took Done's rows with it")
    looks(window, out, "folded")
    window.click("group-In Progress")
    window.wait(lambda f: rows_under(f, "In Progress"), "In Progress did not unfold")
    # Folded, saved, and opened again before the save is answered: the answer must not fold it back.
    window.click("group-In Progress")
    window.wait(lambda f: not rows_under(f, "In Progress"), "In Progress did not fold again")
    time.sleep(0.6)
    window.click("group-In Progress")
    window.wait(lambda f: rows_under(f, "In Progress"), "In Progress did not reopen")
    time.sleep(2)
    require(rows_under(window.read(), "In Progress"), "a late save answer undid the newer change")
    window.click("group-Done")
    window.wait(lambda f: "group-Done" in f["anchors"] and rows_under(f, "In Progress")
                and not rows_under(f, "Done"), "Done did not fold on its own")
    time.sleep(3)  # the settings save waits for a quiet moment
    with Window(window.runner) as again:
        again.wait(lambda f: f["state"]["pantheon"]["rows"] and "group-Done" in f["anchors"]
                   and not rows_under(f, "Done"), "a new window opened Done again")
    window.click("group-Done")
    window.wait(lambda f: rows_under(f, "Done"), "Done did not open again")


def logo_of(frame, project):
    return next(p["icon"] or "" for p in frame["state"]["pantheon"]["projects"] if p["id"] == project)


def choose(window, name, content):
    """Answer the logo's file chooser with a file holding `content`."""
    path = window.observe.parent / name
    path.write_bytes(content)
    (window.observe.parent / "composer-files.json").write_text(json.dumps([str(path)]), encoding="utf-8")
    window.click("project-logo-pick")
    return path


def logo_journey(window, out):
    """Right click a project, open its settings, give it a logo; the logo outlives its file."""
    window.click("projects-menu")
    row = "projects-menu-item:Garden"
    window.wait(lambda f: row in f["anchors"], "Garden is not under Projects")
    window.right_click(row)
    window.wait(lambda f: f["state"]["pantheon"]["menu"] and "menu-project-settings" in f["anchors"],
                "a right click opened no project menu")
    window.png(out / "project-menu.png")
    window.click("menu-project-settings")
    window.wait(lambda f: f["state"]["pantheon"]["editingProject"] == "p_garden", "the menu did not open Garden's settings")
    scroll_to(window, "project-logo-pick", "project-name")
    choose(window, "not-a-picture.png", b"plain text")
    window.wait(lambda f: "can't read" in (f["state"]["pantheon"]["logoNote"] or ""), "a bad file was not refused")
    window.png(out / "project-logo-refused.png")
    wide = choose(window, "wide.png", quadrant_png(900, 300))
    window.wait(lambda f: logo_of(f, "p_garden").startswith("logo:")
                and "project-logo-remove" in f["anchors"], "the logo was not saved")
    require(window.read()["state"]["pantheon"]["logoNote"] is None, "the refusal outlived the logo that replaced it")
    window.png(out / "project-logo-settings.png")
    window.ids.key("Escape")
    wide.unlink()
    looks(window, out, "logo")
    window.click("projects-menu")
    window.wait(lambda f: row not in f["anchors"], "Projects did not close")


def journey(window, out, _log):
    """A chat sits in its status group, open or not. Being open is a mark on its row, and closing it stops nothing."""
    sections_journey(window, out)
    logo_journey(window, out)
    frame = window.read()
    chat = min(rows_under(frame, "Done"), key=lambda name: apply_rect(frame["anchors"][name])[1]).removeprefix("stored:")
    window.click(f"stored:{chat}")
    window.ids.move(0, 0)  # a hovered row shows its actions over the mark
    frame = window.wait(lambda f: f["state"]["session"] == chat and f"open-here:{chat}" in f["anchors"],
                        "the open chat's row has no mark")
    require("group-Active" not in frame["anchors"] and "group-Pinned" not in frame["anchors"],
            "the sidebar still has an Active or Pinned group")
    sid = frame["state"]["session"]
    require(group_of(frame, sid) in GROUPS, f"an open chat sits under {group_of(frame, sid)}")
    others = [name for name in frame["anchors"] if name.startswith("open-here:") and name != f"open-here:{sid}"]
    require(not others, f"chats that are not open here carry the mark: {others}")
    rows = {row["id"]: row["unread"] for row in frame["state"]["pantheon"]["rows"]}
    shown = {sid for sid in rows if f"stored:{sid}" in frame["anchors"] and group_of(frame, sid) == "Done"}
    dots = {name.removeprefix("unread:") for name in frame["anchors"] if name.startswith("unread:")}
    require(dots & shown == {sid for sid in shown if rows[sid]}, f"unread dots do not match the unread rows: {dots}")
    require(any(rows[sid] for sid in shown), "the fixture lists no unread chat")
    window.click("draft")
    window.wait(lambda f: f["state"]["draftFocused"], "the composer did not take focus")
    window.ids.type_ascii("fixture hold")
    window.state(draft="fixture hold")
    window.ids.key("Return")
    window.wait(lambda f: group_of(f, sid) == "In Progress" and not f["state"]["motion"]["sidebarRows"],
                "a chat that started working did not settle under In Progress")
    window.png(out / "sidebar-open-running.png")
    window.click(next(name for name in window.read()["anchors"] if name.startswith("tile-close-")))
    window.ids.move(0, 0)
    window.wait(lambda f: f["state"]["session"] != sid and f"open-here:{sid}" not in f["anchors"],
                "closing the chat left its row marked open")
    time.sleep(1)
    frame = window.wait(lambda f: not f["state"]["motion"]["sidebarRows"], "the sidebar never came to rest")
    require(group_of(frame, sid) == "In Progress", f"closing a working chat moved it to {group_of(frame, sid)}")
    window.png(out / "sidebar-closed-running.png")
    wheel(window, "sidebar", 3)
    window.ids.move(0, 0)
    time.sleep(0.5)
    window.png(out / "sidebar-unread.png")
    print("Sidebar groups passed", flush=True)
