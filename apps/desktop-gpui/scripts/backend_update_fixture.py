"""The synthetic backend update: offered, staged through its phases, cut over, forced."""
import os
from pathlib import Path

BACKEND_UPDATE_ROUTES = ("/api/hermes/fork-runtime/stage", "/api/hermes/fork-runtime/update")
FORCED_THREADS = ["Erica: Refactor the sidebar", "Paula: Core", "Quincy: Needs You gate"]


def backend_update_check(fixture, params):
    """The backend release check: offered, staging through its phases, selected, cut over."""
    if log := os.environ.get("PARITY_REFRESH_LOG"):
        with Path(log).open("a", encoding="utf-8") as stream:
            print(params["channel"], file=stream)
    channel = params["channel"]
    if channel not in {"beta", "stable"}:
        raise ValueError("invalid channel")
    build = "b" * 40 if channel == "beta" else "20261211.0715-" + "b" * 12
    job = fixture.backend_job
    if job is not None and job["state"] == "running" and job["action"] == "stage":
        fixture.stage_polls += 1
        if fixture.stage_polls == 2:
            job["phase"] = "installing"
        elif fixture.stage_polls > 3:
            job["state"] = "done"
            fixture.backend_staged = True
    elif job is not None and job["state"] == "running":
        fixture.cutover_polls += 1
        if fixture.cutover_polls > 2:
            if fixture.cutovers == 1:
                job.update(state="failed", error="The updated backend did not start correctly, "
                           "so the previous version was restored.",
                           log=["systemctl --user start hermes-gateway.service hermes-dashboard.service",
                                "Verify: hermes-gateway.service is not running the selected build",
                                "The new services did not verify. Restoring the previous ones."])
                if job.get("force"):
                    job["result"] = {"previous": "a" * 40, "rolled_back": True,
                                     "continued": FORCED_THREADS, "not_continued": []}
            else:
                job["state"] = "done"
                fixture.backend_updated = True
                if job.get("force"):
                    job["result"] = {"previous": "a" * 40, "rolled_back": False,
                                     "continued": FORCED_THREADS, "not_continued": []}
        elif job.get("force"):
            # The first poll finds a release under way; it finishes before anything stops.
            job.update(waiting=fixture.cutover_polls == 1, holding=[
                "Paula: Core is partway through a release (gh release create v0.0.9)"] if fixture.cutover_polls == 1 else [])
    if fixture.backend_updated:
        return {"current": build, "selected_commit": "b" * 40, "running_commit": "b" * 40,
                "running_version": "0.15.0", "available": None, "handoff_required": False, "can_restart": True,
                "message": "The running backend matches the Pantheon release.", "job": job}
    if not fixture.backend_staged:
        return {"current": None, "selected_commit": None, "running_commit": "a" * 40,
                "running_version": "0.14.2", "available": build, "commit": "b" * 40,
                "handoff_required": False, "message": "A release is available.", "job": job}
    return {"current": build, "selected_commit": "b" * 40, "running_commit": "a" * 40,
            "running_version": "0.14.2", "available": None, "handoff_required": True,
            "message": "The release is selected.", "job": job}


def backend_update_post(fixture, route, params):
    if route == "/api/hermes/fork-runtime/stage":
        build = "b" * 40 if params["channel"] == "beta" else "20261211.0715-" + "b" * 12
        if params["build"] != build:
            return {"ok": False, "moved": True, "build": build, "message": "Checking again."}
        if fixture.backend_staged:
            return {"ok": True, "build": build}
        if fixture.backend_job is None or fixture.backend_job["state"] != "running":
            fixture.stage_polls = 0
            fixture.backend_job = {"action": "stage", "build": build, "state": "running",
                                "phase": "downloading"}
        return {"ok": True, "build": build}
    if route == "/api/hermes/fork-runtime/update":
        if fixture.backend_busy > 0 and not params.get("force"):
            fixture.backend_busy -= 1
            return {"ok": False, "waiting": True, "message": "Waiting for active work to finish",
                    "active": ["Refactor the sidebar (agent turn)", "Nightly digest (cron)"]}
        if fixture.backend_updated:
            return {"ok": False, "message": "The backend is already up to date."}
        build = "b" * 40 if params["channel"] == "beta" else "20261211.0715-" + "b" * 12
        if params["build"] != build:
            return {"ok": False, "message": "The selected backend release changed. Check again."}
        if fixture.backend_job is None or fixture.backend_job["state"] != "running":
            fixture.cutovers += 1
            fixture.cutover_polls = 0
            fixture.backend_job = {"action": "cutover", "build": build, "state": "running",
                                **({"force": True} if params.get("force") else {})}
        return {"ok": True, "build": fixture.backend_job["build"]}
