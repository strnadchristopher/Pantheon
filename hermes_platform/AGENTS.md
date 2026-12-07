# Platform facts and resolution

- Distinguish the control host, a terminal execution target, and the desktop client when resolving platform facts.
- Keep lookup side-effect-free. Preserve the bounded Apple toolchain probe when resolving the system Git stub.

`tests/test_managed_runtime_resolution.py` checks use of the executable resolvers.
