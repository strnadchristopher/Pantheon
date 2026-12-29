---
sidebar_position: 1
title: "Nous Research API"
description: "Use an explicit Nous API key for model inference."
---

# Nous Research API


Select **Nous Research API** in `pantheon model` and enter your `NOUS_API_KEY`. Hermes stores the key in the active profile's `.env` and uses the public Nous API. Run `/model` in chat to switch among configured models.

If an existing profile points at the retired Nous welcome or Portal endpoint, run `pantheon model` again to choose the public API or another configured provider. Saved auth files stay on disk.

[Provider setup](./providers.md) covers other model providers. [Tool Gateway](../user-guide/features/tool-gateway.md) covers separately configured hosted tools.
