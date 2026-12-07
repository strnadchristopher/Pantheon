# Gateway

- Route new mid-turn control and approval commands through both message guards before they can queue behind a blocked turn.
- Preserve a native stream's prefix until finalization. Any augmentation belongs in the final payload, and corrective delivery edits the existing message when possible.
- A notification spends its attempt only after durable admission. Preserve ordering across revived and interrupted sessions.
- Keep the messaging gateway alive after Desktop exits and preserve the updater's ownership proof when changing teardown.
- Canonicalize ingress once before deriving keys. Intake follows live transport provenance and delivery follows the persisted receiving bot.
- Bind the owning profile for background callbacks, eviction, delivery, and hooks as well as turns. Test with two real homes and conflicting credentials or settings.
- A multi-home host must fail closed for missing scoped credentials. Retain token ownership when adding a credential-backed adapter.
- Distinguish missing, parked, and retryable routes at the ingress boundary, and surface unserved profiles without falling back to another bot.

Checks include `tests/gateway/test_stream_final_contract.py`, `tests/gateway/test_multiplex_transport_matrix.py`, `tests/gateway/test_shared_platform_boilerplate.py`, and HX004, HX012, HX016, HX017, PS-P05, and PS-P06 in `scripts/code_health/config.py`.
See [gateway internals](../website/docs/developer-guide/gateway-internals.md) and [adapter authoring](platforms/ADDING_A_PLATFORM.md).
