"""Settings → Credentials (`PARITY_CREDENTIALS_ONLY=1`), synthetic only (`credentials_fixture.py`).

Real pointer and keys: the empty vault, a login added, edited and deleted, a card, a password manager unlocked
and locked, an API key set, shown, hidden and removed, a gateway that refuses and one without a vault. Then no
typed or shown value may be in the app's state or in any file the app or the fixture wrote.
"""
import json
import time

from credentials_fixture import API_KEY, CARD, MASTER, NEW_PASSWORD, PASSWORD, SECRETS
from parity_driver import apply_rect, require

TAB = "settings-tab-9"


def page(frame):
    return frame["state"]["credentials"]


def shot(window, out, name):
    time.sleep(0.3)
    frame = window.read()
    text = json.dumps(frame)
    require(not any(secret in text for secret in SECRETS), f"{name}: a secret is in the app's reported state")
    window.png(out / f"{name}.png")


def fill(window, name, text):
    reveal(window, f"credential-field-{name}")
    window.click(f"credential-field-{name}")
    # No modifier keys anywhere here: the headless display doesn't always deliver them.
    if name in page(window.read())["filled"]:
        window.ids.key("End")
        for _ in range(48):
            window.ids.key("BackSpace")
    window.ids.type_ascii(text)
    window.wait(lambda f: name in page(f)["filled"] and (name != "label" or page(f)["label"] == text), f"{name} was not typed")


def reveal(window, name):
    """Scroll the page until the control is inside it."""
    for _ in range(30):
        frame = window.read()
        left, top, right, bottom = apply_rect(frame["anchors"]["settings-content"])
        place = apply_rect(frame["anchors"][name]) if name in frame["anchors"] else None
        if place and place[1] >= top + 8 and place[3] <= bottom - 8:
            return
        down = not place or place[1] > top + 8
        window.ids.move_in_client(window.window, round((left + right) / 2), round((top + bottom) / 2))
        window.ids.button(True, 5 if down else 4)
        window.ids.button(False, 5 if down else 4)
        time.sleep(0.12)
    require(False, f"{name} never came into view")


def press(window, name):
    reveal(window, name)
    window.click(name)


def settled(window, condition, reason):
    return window.wait(lambda f: not page(f)["pending"] and condition(page(f)), reason)


def open_page(window):
    window.click("rail-settings" if "rail-settings" in window.read()["anchors"] else "sidebar-settings")
    window.click(TAB)
    return window.wait(lambda f: f["state"]["settingsTab"] == 9 and page(f)["keysSet"] is not None,
                       "the Credentials tab did not load")


def close_page(window):
    window.ids.key("Escape")
    window.wait(lambda f: f["state"]["overlay"] != "appearance", "Settings did not close")


def check_items(window, out, look):
    window.wait(lambda f: page(f)["items"] == [] and "credentials-empty" in f["anchors"], "no empty state")
    shot(window, out, f"empty-{look}")
    press(window, "credential-add")
    press(window, "credential-save")
    window.wait(lambda f: page(f)["formError"] == "Label is required.", "an empty form was accepted")
    fill(window, "label", "synthetic shop")
    fill(window, "origin", "shop.example.test")
    fill(window, "identifier", "sam")
    fill(window, "password", PASSWORD)
    shot(window, out, f"login-form-{look}")
    window.ids.key("Return")
    settled(window, lambda p: p["items"] == ["synthetic shop"] and p["form"] is None, "the login was not saved")
    press(window, "credential-add")
    press(window, "credential-kind-Card")
    window.wait(lambda f: page(f)["form"] == "Payment", "the form did not change to a card")
    for name, text in (("label", "synthetic card"), ("origin", "shop.example.test"), ("card_number", CARD),
                       ("exp_month", "12"), ("exp_year", "2099"), ("cvc", "123")):
        fill(window, name, text)
    shot(window, out, f"card-form-{look}")
    press(window, "credential-save")
    settled(window, lambda p: p["items"] == ["synthetic shop", "synthetic card"], "the card was not saved")
    first = min(name for name in window.read()["anchors"] if name.startswith("credential-edit-"))
    item = first.removeprefix("credential-edit-")
    press(window, first)
    fill(window, "label", "synthetic store")
    fill(window, "password", NEW_PASSWORD)
    shot(window, out, f"login-edit-{look}")
    press(window, "credential-save")
    settled(window, lambda p: p["items"] == ["synthetic store", "synthetic card"], "the edit was not saved")
    press(window, f"credential-remove-{item}")
    shot(window, out, f"confirm-delete-{look}")
    press(window, f"credential-confirm-{item}")
    settled(window, lambda p: p["items"] == ["synthetic card"], "the login was not deleted")


def check_managers(window, out, look):
    press(window, "credential-unlock-onepassword")
    press(window, "credential-master")
    window.ids.type_ascii("wrong")
    window.ids.key("Return")
    settled(window, lambda p: p["failed"] == "Couldn't unlock it. Check the master password.", "a wrong password said nothing")
    press(window, "credential-unlock-onepassword")
    press(window, "credential-master")
    window.ids.type_ascii(MASTER)
    shot(window, out, f"unlock-{look}")
    window.ids.key("Return")
    settled(window, lambda p: p["sources"]["onepassword"] == "Unlocked" and "Synthetic bank" in p["items"], "not unlocked")
    shot(window, out, f"unlocked-{look}")
    press(window, "credential-lock-onepassword")
    settled(window, lambda p: p["sources"]["onepassword"] == "Locked" and "Synthetic bank" not in p["items"], "not locked")


def check_keys(window, out, look):
    press(window, "credential-key-search")
    window.ids.type_ascii("image")
    press(window, "credential-set-SYNTHETIC_IMAGE_API_KEY")
    press(window, "credential-key-value")
    window.ids.type_ascii(API_KEY)
    window.ids.key("Return")
    settled(window, lambda p: "SYNTHETIC_IMAGE_API_KEY" in p["keysSet"] and p["keyEdit"] is None, "the key was not saved")
    press(window, "credential-show-SYNTHETIC_IMAGE_API_KEY")
    settled(window, lambda p: p["shown"] == "SYNTHETIC_IMAGE_API_KEY", "the key was not shown")
    press(window, "credential-show-SYNTHETIC_IMAGE_API_KEY")
    settled(window, lambda p: p["shown"] is None, "Hide left the key on screen")
    press(window, "credential-show-SYNTHETIC_IMAGE_API_KEY")
    settled(window, lambda p: p["shown"] == "SYNTHETIC_IMAGE_API_KEY", "the key was not shown again")
    window.click("settings-tab-6")
    window.wait(lambda f: page(f)["shown"] is None, "leaving the tab kept the key")
    window.click(TAB)
    window.wait(lambda f: "credential-key-search" in f["anchors"], "the tab did not come back")
    shot(window, out, f"keys-{look}")
    press(window, "credential-remove-SYNTHETIC_IMAGE_API_KEY")
    press(window, "credential-confirm-SYNTHETIC_IMAGE_API_KEY")
    settled(window, lambda p: p["keysSet"] == ["SYNTHETIC_SEARCH_API_KEY"], "the key was not removed")


def check_faults(window, out, log):
    fault = log.with_name("credentials")
    fault.write_text("refuse")
    open_page_again(window)
    window.wait(lambda f: page(f)["unread"] == 3, "a gateway that refuses said nothing")
    shot(window, out, "refused")
    fault.write_text("older")
    press(window, "credentials-reload-items")
    window.wait(lambda f: page(f)["older"], "a gateway without a vault was not noticed")
    shot(window, out, "older-gateway")
    fault.unlink()


def open_page_again(window):
    window.click("settings-tab-6")
    window.click(TAB)


def check_nothing_kept(roots):
    found = []
    for root in roots:
        for path in root.rglob("*"):
            if path.is_file() and path.stat().st_size < 64 * 1024 * 1024:
                body = path.read_bytes()
                found += [str(path) for secret in SECRETS if secret.encode() in body]
    require(not found, f"a typed or shown secret was written to {sorted(set(found))}")


def journey(window, out, log):
    from oracle_attention_acceptance import Diagnosed
    from shell_acceptance import set_appearance
    window.wait = Diagnosed(window, out)
    window.resize("wide")
    set_appearance(window, "Dark", False)
    open_page(window)
    check_items(window, out, "dark")
    check_managers(window, out, "dark")
    check_keys(window, out, "dark")
    close_page(window)
    for look, clear in (("light", False), ("glass", True)):
        set_appearance(window, "Light" if look == "light" else "Dark", clear)
        open_page(window)
        press(window, "credential-add")
        shot(window, out, f"page-{look}")
        close_page(window)
        window.wait(lambda f: page(f)["form"] is None, "closing Settings kept the form")
    window.resize("narrow")
    open_page(window)
    shot(window, out, "page-narrow")
    check_faults(window, out, log)
    close_page(window)
    window.resize("wide")
    check_nothing_kept([log.parent, out])
    window.png(out / "shell-quota-refreshed.png")
    print("Credentials journey passed", flush=True)
