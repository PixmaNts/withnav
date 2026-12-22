# The owner's time zone, and the zone written in a schedule

Status: accepted, 2026-12-22.

## Context

Schedules accept any IANA zone from the database bundled in the binary. Quiet hours, the morning
summary, "today" and the times written to the owner were fixed to Europe/Paris.

## Decision

- One setting, `timezone` in `config/assistant.json`, default Europe/Paris, chosen from the page
  and applied without a restart. It is mirrored into `engine.db` (`kv_entry`) so the transactions
  that count a workflow's runs per day read it.
- It governs what the host computes for the owner. An approved schedule keeps the zone written in
  its definition: the bytes and hash the owner approved never change.
- A name is accepted as written: a link the database keeps inside an accepted region
  (`Asia/Calcutta`) is a zone like any other; links outside those regions (`US/Eastern`) are
  refused.
- The morning summary goes at most once per local date, and never for a date earlier than one
  already served. A summary reports what changed since the one before, so a date a zone change
  jumps over loses no information.

## Consequences

- Changing the zone moves the boundary of the current day for `limits.runs_per_day`: on that day a
  workflow may count more or fewer runs than under one zone.
- The `dates` functions of workflow expressions still read Europe/Paris: following the setting
  would change what an already approved workflow computes.
