---
title: Threads clean up after themselves
kind: better
where: Everywhere
pr: 268, 269
---
A thread cannot call itself finished while its own work is unmerged or left behind.
