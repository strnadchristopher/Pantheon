"""The avatar picker (`PARITY_SESSION_REF=1`): creatures and PetDex pets, chosen or given."""
import time

from parity_driver import apply_rect

BROKEN = "pet-03"


def wears(frame, agent=None):
    """The saved choice of the agent on show ("" for none), or None when that is not `agent`."""
    shown = next((name.split("/", 2)[1:] for name in frame["anchors"] if name.startswith("avatar-wears/")), None)
    return shown[1] if shown and agent in (None, shown[0]) else None


def journey(window, shot, body):
    """Starts and ends on a chat that names Gwen and Hope, whose threads are older than the switch."""
    def choose(agent, check, reason):
        window.click(f"avatar-agent/{agent}")
        return window.wait(lambda f: wears(f, agent) is not None and check(wears(f, agent)), reason)

    window.click("sidebar-settings")
    window.state(overlay="appearance")
    window.click("setting-agent-pets")
    shot("avatar-setting")
    window.click("open-avatars")
    window.wait(lambda f: "avatar-picker" in f["anchors"], "the avatar picker did not open")

    # Only an agent that starts after the switch is given a pet.
    choose("nova", lambda worn: worn.startswith("pet:"), "a new agent was given no pet")
    for agent in ("gwen", "hope"):
        choose(agent, lambda worn: worn == "", f"{agent} was changed without being asked")

    # The main agent is first in the list, and opens chosen.
    frame = window.read()
    agents = [name for name in frame["anchors"] if name.startswith("avatar-agent/")]
    main = min(agents, key=lambda name: apply_rect(frame["anchors"][name])[1]).removeprefix("avatar-agent/")
    if main in ("gwen", "hope", "nova"):
        raise AssertionError(f"the main agent is not first: {main}")
    choose(main, lambda worn: worn == "", "the main agent starts with the avatar of its name")
    window.click("avatar-part/0/3")
    window.wait(lambda f: (wears(f) or "").startswith("look:"), "the creature was not chosen")
    window.click("avatar-part/1/5")
    window.wait(lambda f: (wears(f) or "").split(":")[2:3] == ["5"], "the color was not chosen")
    shot("avatar-creatures")

    window.click("avatar-tab-petdex")
    window.wait(lambda f: "avatar-pet-shown/pet-07" in f["anchors"], "the pets were not drawn")
    window.wait(lambda f: f"avatar-pet/{BROKEN}" in f["anchors"]
                and f"avatar-pet-shown/{BROKEN}" not in f["anchors"], "a pet without a picture is still listed")
    frame = window.read()
    grid = apply_rect(frame["anchors"]["avatar-pets"])
    cells = [apply_rect(a) for name, a in frame["anchors"].items() if name.startswith("avatar-pet/")]
    if any(cell[0] < grid[0] or cell[2] > grid[2] for cell in cells):
        raise AssertionError(f"pets run past the sides of the grid: {grid} {cells}")
    window.click("avatar-pet/pet-07")
    window.wait(lambda f: (wears(f) or "").startswith("pet:") and wears(f).endswith(":pet-07"), "the pet was not chosen")
    shot("avatar-pets")

    # Asked for, every agent without a choice gets one; a choice stays.
    window.click("avatars-give-pets")
    worn = {}
    for agent in ("gwen", "hope", "nova"):
        frame = choose(agent, lambda value: value.startswith("pet:"), f"{agent} was given no pet")
        worn[agent] = wears(frame)
    if len({value.split(":", 2)[2] for value in worn.values()} | {"pet-07"}) != 4:
        raise AssertionError(f"two agents share a pet: {worn}")
    choose(main, lambda value: value.endswith(":pet-07"), "giving pets changed a chosen avatar")
    choose("hope", lambda value: value.startswith("pet:"), "Hope lost her pet")
    window.click("avatar-reset")
    window.wait(lambda f: wears(f) == "", "Hope did not go back to the avatar of her name")
    window.ids.key("Escape")
    window.ready()
    window.wait(lambda f: "Gwen" in body(f), "the chat did not come back")
    time.sleep(.5)
    shot("avatar-pets-in-chat")
    print("Avatar picker ok", flush=True)
