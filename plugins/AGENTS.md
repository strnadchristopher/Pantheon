# Plugins

- Extend a generic plugin seam for a concrete consumer and keep the implementation in the plugin.
- Keep third-party features and new memory providers in standalone repositories. Review the [catalog admission rules](../plugin-catalog/README.md).
- When moving a feature out of core, preserve the user's previous config and make installation and migration independently retryable.
- Treat the published plugin interface and release compatibility as the contract. Review pinned catalog consumers before removing internal names they still import.
- Review each boundary-baseline change and explain intentional crossings in the PR.
- Preserve the host boundary and its failure behavior when changing isolated plugin execution.
- Use installer-owned catalog provenance for trust decisions and the catalog's index for bare-name resolution.
- Keep sample integrations in the examples repository.

Checks include `scripts/boundary_lint.py`, `scripts/ci/catalog_core_imports.py`, and `scripts/ci/check_public_surface.py`.
See [plugin authoring and compatibility](../website/docs/developer-guide/plugins/index.md).
