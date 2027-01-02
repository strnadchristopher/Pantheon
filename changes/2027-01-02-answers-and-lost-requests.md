---
title: Messages between agents go straight through
kind: fix
where: Everywhere
---
Messages from Noah and other agents no longer pile up in a busy agent's thread. The agent reads them at its next step and keeps working. And when a request to Claude gets lost, Pantheon tries again after 2 minutes instead of 10. Long thinking is never cut off.
