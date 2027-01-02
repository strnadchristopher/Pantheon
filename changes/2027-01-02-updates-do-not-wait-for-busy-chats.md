---
title: Updates no longer wait on busy chats
kind: fix
where: Backend
---
A backend update used to wait for a moment when nothing was running, which could take an hour. After five minutes it now goes in as soon as every running chat is between two steps, and each chat carries on by itself on the new version. No command is cut off halfway.
