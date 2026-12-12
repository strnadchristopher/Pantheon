# Pantheon runtime independence

Pantheon maintains the desktop and gateway derived from Hermes Agent. The MIT license and upstream credit are in [LICENSE](LICENSE) and [NOTICES](NOTICES).

## Model discovery

The gateway refreshes models.dev and the serving provider or account catalogs in the background. A picker read serves the current profile's cache and can queue discovery. Request budgeting uses exact model IDs for the serving API route. An advertised input cap and the shared context window constrain prompt space, and an advertised output cap constrains generation where the transport accepts a cap. Explicit context settings and local endpoint probes remain available. Existing bundled model lists and context defaults cover offline startup. A listing that publishes only model IDs cannot establish a new token limit. Set an explicit context limit if the provider publishes no usable metadata.

The two inherited `model_catalog.url` defaults are retired at read time. Pantheon preserves the config file. Operator-curated URLs and `models_dev.url` mirrors are explicit trust choices, with cache entries scoped to the profile and source. Provider and account snapshots retain the last usable rows on failed discovery. The website model manifest and `scripts/build_model_catalog.py` remain documentation tooling. Bundled local runtime definitions, optional skills, and plugin catalog pins are reviewed with the distribution. Automatic catalog-default plugin installation requires an explicit `security.allow_lazy_installs: true`. An explicit plugin or skills install can still fetch the selected publisher's assets.

## Accounts and configuration

A Claude seat uses its bound official CLI login. A Codex seat verifies its account and uses the bound access token. Maintain that login in the official client and rebind explicitly if the account changes. `claude-max`, `claude-1`, `claude-2`, and `fork-openai` retain their route identity. Concrete selections keep the chosen seat. `fork-auto` remains the quota-based global selection. Switchboard remains a separate local route.

The Nous public OpenAI-compatible API at `https://inference-api.nousresearch.com/v1` is an optional credit-billed provider. Select it explicitly and supply your own existing `NOUS_API_KEY` setting. Pantheon does not exchange upstream Hermes or anonymous Nous credentials and does not convert a subscription into API credit billing. Existing auth records and shared/configured files stay in place. Select a working seat or a named API-key provider explicitly to migrate. Nous OAuth exchanges require a separate client registration approved by Nous. Google Workspace and Google Chat require operator-supplied Google credentials. See the fork notice in [LICENSE](LICENSE).

## Remaining ownership boundaries

- Source updates and repair links are handled separately in `hermes_cli/source_releases.py`, `hermes_cli/update_cmd.py`, `hermes_cli/update_cmd_git.py`, `hermes_cli/update_cmd_zip.py`, `hermes_cli/update_cmd_maint.py`, `hermes_cli/upstream/intake.py`, `hermes_cli/uninstall.py`, `scripts/install.sh`, `scripts/install.ps1`, and `scripts/install.cmd`. Fork inference release and updater integration lives in `hermes_cli/fork_runtime_release.py`, `hermes_cli/fork_runtime_services.py`, `scripts/desktop-fork/`, `.github/workflows/fork-release.yml`, and `apps/desktop-gpui/packaging/`.
- Inherited vendor sign-in and renewal clients remain in `hermes_cli/auth_codex.py`, `hermes_cli/auth_codex_browser.py`, `hermes_cli/auth_minimax.py`, `hermes_cli/auth_qwen.py`, `hermes_cli/auth_xai.py`, `hermes_cli/web_routers/oauth.py`, and `agent/anthropic_adapter.py`. Approval for distribution of those client identities must be determined with their owners. The Pantheon seat catalog uses read-only bindings and does not register a new OAuth client.
- Optional Nous connector, hosted dashboard and relay service integrations remain in `tools/connectors/`, `plugins/dashboard_auth/nous/`, `hermes_cli/web_server_oauth.py`, `hermes_cli/nous_account.py`, and `gateway/relay/media.py`. Those service agreements are separate from public inference. Existing optional plugin records and left-core migration policy are in `hermes_cli/left_core_migration/` and `hermes_cli/memory_provider_migration.py`.

## Archie integration checks

Run the focused Python fixtures through the repository test runner.

```sh
scripts/run_tests.sh \
  tests/hermes_cli/test_independent_model_discovery.py tests/hermes_cli/test_model_catalog.py \
  tests/hermes_cli/test_model_cache_swr.py tests/hermes_cli/test_catalog_cache_bounds.py \
  tests/hermes_cli/test_provider_catalog.py tests/hermes_cli/test_inventory.py \
  tests/hermes_cli/test_inventory_reasoning_caps.py tests/agent/test_models_dev.py \
  tests/agent/test_models_dev_fetch_deadline.py tests/agent/test_models_dev_provider_capabilities.py \
  tests/agent/test_codex_catalog_extended_context.py tests/agent/test_usage_pricing.py \
  tests/agent/test_vision_routing.py tests/tools/test_multiplex_tool_cache_scope.py \
  tests/gateway/test_fork_subscriptions.py tests/gateway/test_canonical_session_inventory.py
```

Also exercise the affected Nous API key, bundled plugin catalog, default plugin install, and Skills Hub suites. The change retires inherited upstream-feed and guest-login behavior, so check legacy assertions that still expect those services. GPUI should consume the returned seat capabilities and submit the concrete route slug. Verify those flows on Archie and Windows, then run the adversarial UI gate and independent review.
