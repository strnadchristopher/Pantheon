---
sidebar_position: 8
title: "Backup & Transfer"
description: "Back up your whole agent, or replace a Hermes Cloud agent with it, from Settings"
---

# Backup & Transfer

Use **Back up** in Settings to export a complete copy of your Hermes home. Transfer a backup to another host with the commands below.

## Back up

**Back up** runs [`pantheon backup`](../reference/cli-commands.md#hermes-backup) on the agent Settings is showing, then asks where to save the zip. The zip holds the whole Hermes home: every agent, memory, persona, skills, conversations, scheduled jobs, settings, and your keys and logins (`.env`, `auth.json`). Keep it private. To restore it, run `pantheon import <zip>`.

## Transfer to another host

Copy the archive to the destination and import it there.

```bash
pantheon backup -o my-agent.zip                 # on this computer
# copy my-agent.zip to the destination, then on it:
pantheon import my-agent.zip --keep-host        # prints the undo point
pantheon import <undo point> --force --keep-host   # undo
```

[`pantheon import --keep-host`](../reference/cli-commands.md#--keep-host-replace-an-agent-but-keep-its-hosts-setup) lists exactly what it keeps.
