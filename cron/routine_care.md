# Routine care for cron jobs

Care and token budgets are independent settings stored in the owning profile's
`cron/routine_care.db`. Usage is measured from rollout onward and resets by UTC
calendar month. The meter reports the cron turn's observed usage and includes
the care request. Provider usage gaps can make the totals incomplete. The
budget is a soft threshold checked before each new agent turn or care request.
A turn admitted below the limit can cross it. The dashboard reports the
measured total and refuses subsequent starts until the limit changes or the
next month begins. Script-only runs and silent gate outcomes still run.

Care is opt-in for recurring jobs. The supported automatic repair covers a
previously successful script-only routine that then timed out twice. If its
deadline was reduced below the observed runtime, Care proposes the old limit.
If the deadline is unchanged, it proposes a single trial at up to twice the limit.
The script and its job definition must still match. The owning
gateway can ask `auxiliary.routine_care` for one tool-free choice through an
explicitly configured provider. The request contains only a fixed timeout
description and two deadline values. Other failures and unavailable checks
leave a decision with the operator.

An approved adjustment is a per-routine timeout override capped at 120
seconds. The next scheduled occurrence verifies it. Failure, interrupted
verification, or a change to the script or timeout removes the override.
Manual undo is available while the original settings still match. Care
records the before and after values and keeps the 20 most recent audit events.
One model check per routine bounds automatic attempts across restarts.
