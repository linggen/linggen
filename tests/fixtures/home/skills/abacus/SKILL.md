---
name: abacus
description: A second fixture app for the desktop app's tabs (tests/e2e).
app:
  launcher: web
  entry: index.html
  title: Abacus
# Each account keeps its own count (doc/skill-spec.md § Data per account).
data: per-account
---
A counter page. The e2e tests switch between it and the dice table and check
that neither page reloads.
