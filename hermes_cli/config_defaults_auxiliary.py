"""Pure-data factory for auxiliary model configuration defaults."""


def _aux(timeout, *, reasoning_effort=True, **extra):
    """Standard auxiliary-task model block (see DEFAULT_CONFIG["auxiliary"]).

    reasoning_effort=False omits that key (MoA blocks configure depth per slot);
    ``extra`` keys are appended after the standard ones.
    """
    d = {"provider": "auto", "model": "", "base_url": "", "api_key": "", "timeout": timeout, "extra_body": {}}
    if reasoning_effort:
        d["reasoning_effort"] = ""
    d.update(extra)
    return d


def _title_generation():
    """``auxiliary.title_generation``: the standard keys plus the title switches.

    prefer_fast_model opts in to the provider fast tier; auto otherwise = main model.
    session_search no longer uses an aux LLM (#27590); leftover auxiliary.session_search is ignored.
    """
    return {
        "enabled": True,
        "model_upgrade_enabled": True,  # False = keep the instant derived title, never call a model
        "provider": "auto",
        "model": "",
        "prefer_fast_model": False,
        "base_url": "",
        "api_key": "",
        "timeout": 30,
        "extra_body": {},
        "reasoning_effort": "",
        "language": "",
    }
