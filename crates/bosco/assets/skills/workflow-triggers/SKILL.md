---
name: workflow-triggers
description: Load before writing a workflow subscription to a one-time clock or recurring clock trigger — clock.once@1, clock.cron@1.
---

# Workflow triggers

## Schedule one run

Confirm the date, time and UTC offset with the owner. Use a single subscription, for example
`"subscribe":[{"event":"clock.once@1","at":"2027-01-12T08:00:00+01:00"}]`.
Replace the example with the requested instant. Use RFC 3339 with `T` and `Z` or an explicit
offset. The instant must be in the future, within 366 days, both at proposal and activation.
Explain before proposing that the schedule cannot be cancelled separately after activation.
It does not recur. A paused persona or disabled workflow postpones the start, not cancels it.

The clock wakes only this workflow. Use `now` for the scheduled time even after downtime,
for example `dates.hour(now)` in an integer output. There is no `event.payload`. Use an
authorized MCP tool if the workflow needs data. A `task` step is allowed with literals, `now`
or earlier step results; reading `event` is refused because the clock carries no payload schema.
Read `clock` in `workflows_read` and check the actual run with `runs_read` before reporting
success. A missed instant is caught up once on return.

## Schedule recurring runs

Confirm the schedule, the time zone and what to do about occurrences missed while Bosco
is stopped. Use a single subscription, for example
`"subscribe":[{"event":"clock.cron@1","expression":"0 14 * * *","timezone":"Europe/Paris","catch_up":"once"}]`.
`expression` has five fields: minute, hour, day of month, month, day of week. Every five
minutes is `*/5 * * * *`, every hour `0 * * * *`, every day at 14:00 `0 14 * * *`. Nothing
faster than one minute is accepted, and an invalid or never-occurring expression is refused
with a diagnostic. `timezone` is a case-sensitive IANA zone such as `Asia/Kolkata`, or `UTC`.
Propose a new schedule in the owner's zone, the `timezone` that `tasks_read` returns beside
`today`, unless the owner names another one. Keep the zone of an approved schedule unless the
owner asks to change it.
`catch_up` is `once` (default: one
run for the latest missed occurrence), `all` (each missed occurrence, up to 24, then one run for
the latest) or `skip` (missed occurrences do not run). The occurrence is the event
`cron:<workflow>:<version>:<UTC instant>`; a restart does not replay it. The owner can pause any
workflow from the web app: while paused a cron catches up at resume per `catch_up`, a note is
refused (`workflow_paused`: tell the owner it is paused). A wall time that does
not exist at the spring change runs once at the change; one that exists twice at the autumn
change runs once, at the first.

Use `now` for the occurrence, not for the time the run happens. There is no `event.payload`;
a `task` step is allowed with literals, `now` or earlier step results, but reading `event` is
refused. The schedule
cannot be cancelled separately after activation; disable the workflow to stop it. A paused
persona or disabled workflow holds the occurrences and applies the catch-up policy when it
is eligible again. Read `cron` in `workflows_read` (schedule, next occurrence, last run) and
check the actual run with `runs_read` before reporting success.
