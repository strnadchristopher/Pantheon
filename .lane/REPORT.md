# Janitor lane report

Pantheon can now adopt and automatically reclaim linked worktrees. An applied pass records the first observation of a checkout under a configured agent root or a known repository's canonical `.worktrees` directory. Git must confirm the linked registration and reciprocal metadata. Read-only previews use the same evidence.

## Rules and verification

| Rule | Test evidence |
| --- | --- |
| Adopt only verified linked checkouts under agent roots. Preserve main checkouts, out-of-root checkouts, and symlink aliases. | `test_adopts_registered_linked_worktrees_only_inside_root`, `test_default_roots_follow_pantheon_checkout_convention` |
| Automatically remove merged worktrees after the 24-hour grace period. A cached remote-tracking ref or verified remote default also qualifies. | `test_merged_local_worktree_grace_and_recreation_audit`, `test_ancestor_of_remote_default_is_eligible`, `test_idle_loop_seeds_then_removes_qualifying_worktree_and_scratch` |
| Wait for `worktree_days` on unmerged worktrees. Keep the branch and its commits. | `test_unmerged_worktree_waits_for_idle_age_and_keeps_branch` |
| Protect dirty, staged, untracked, unknown ignored, or locked checkouts and ones with a Git operation or hidden index changes. | `test_worktree_protections_hold_on_apply`, `test_git_operation_blocks_checkout_removal_and_build_stripping`, `test_hidden_changes_and_worktree_only_reflog_are_preserved` |
| Require durable reachability for detached HEAD and protect checkout-only refs and reflogs. | `test_detached_head_must_be_reachable_from_a_durable_ref`, `test_per_worktree_ref_preserves_otherwise_unreachable_commit`, `test_hidden_changes_and_worktree_only_reflog_are_preserved` |
| Preserve worktrees and outputs while a process or recorded owner is live. Recheck evidence after preparing the audit row. | `test_live_process_keeps_worktree_and_outputs`, `test_live_recorded_owner_keeps_checkout`, `test_apply_rechecks_checkout_after_pending_audit` |
| Strip idle, ignored rebuildable folders from retained checkouts. Preserve tracked output, symlinks, and folders whose children alone are ignored. | `test_strips_unrecorded_ignored_outputs_but_keeps_checkout`, `test_rebuildable_directory_uses_live_git_and_activity`, `test_configured_names_skip_symlink_and_require_git_to_ignore_directory` |
| Run under pressure even with a recent schedule or an empty ledger. Keep the one-hour floor and the full unmerged age. Pause guarded work if space remains critical. | `test_pressure_bypasses_schedule_and_shortens_only_merged_and_build_age`, `test_pressure_keeps_fresh_worktree_and_outputs`, `test_terminal_admission_replies_with_worst_disk_on_critical` |
| Give missing worktree metadata a safe prune opportunity before dropping gone records. Preserve staged work and keep removal audits durable. | `test_settles_gone_records_without_repeating_them`, `test_prune_only_when_every_missing_worktree_is_owned`, `test_missing_worktree_with_staged_work_keeps_git_metadata`, `test_interrupted_removal_has_a_durable_audit_entry` |
| Report removes, keeps, and ledger drops. Record the main or bare repository, branch, and HEAD for restoration. | `test_merged_local_worktree_grace_and_recreation_audit`, `test_audit_uses_main_repository_when_recorded_from_a_linked_checkout`, `test_cli_defaults_to_preview_and_audit_names_creator`, `test_cleanup_settings_load_registered_defaults_and_yaml_lists` |

## Safety changes

- Checkout ownership can come from a reserved root plus live Git registration. For a verified checkout, the configured names authorize deletion of the entire ignored build directory, even if it was recreated or changed since its old ledger record. The former `test_provenance_and_worktree_activity_protect_outputs` now exercises live ignore, index, path, and inactivity checks in `test_rebuildable_directory_uses_live_git_and_activity`.
- Live removal uses Git's ordinary `worktree remove` and preserves durable refs. The manual-only policy case now tests automatic eligibility. The previous pushed-only, stash, and pull-request cases in `test_worktree_protections_hold_on_apply` are covered by specific branch, stash, and cached-ref tests. The ignored-content case uses `.env` and the recent case uses the merged grace period. Clean, safely referenced checkouts can be removed even when a hosting service reports an open pull request or its status is unavailable. The conservative missing-metadata prune still checks pull requests.
- Stashes from either checkout keep their commits, reflog, and optional untracked-file parent in the common repository. `test_repository_stashes_survive_removal_from_both_checkouts` verifies the stash IDs and saved content after removal. For detached HEAD, only branches, tags, or remote-tracking refs establish durable reachability.
- `test_prune_only_when_every_missing_worktree_is_owned` now previews its initial blocked prune. An applied pass would settle the missing row after giving the prune its chance.
- The former 2 GiB action threshold could only warn at the reported 2.8 GB. The new 3 GiB default enables a pressure pass there, including with an empty ledger. One hour of inactivity provides a quiet period between processes before merged worktrees or builds become urgent. The critical guard still rechecks free space before admitting heavy work.

## Gates

- The requested test set plus config, generated-contract, scheduler, and worktree-sweep coverage passed. **410 passed across 18 files, 4 Windows-only skips, 0 failures.** The janitor file contributed **85 passes**. All **24 selected regression cases** failed against the unmodified base.
- `scripts/check --base 99198bffb865` passed **26 of 26 checks**, with zero code-health findings.
- A scratch `HERMES_HOME` dry run kept a newly merged checkout during its 24-hour grace period and kept a second checkout because it contained an ignored `.env`. The preview left the ledger absent. A scratch-only `--apply --purge` removed one checkout and reported **12,288 estimated bytes**. `--status` and `--audit` reported the removal, and Git confirmed that the branch and recorded HEAD survived.
- Two additional checks reproduced base failures. The docs drift ratchet reports three undocumented `delegation.*` settings. The profile marker test assumes the directory's reported size stays constant when an entry is added, which fails on this filesystem.

## Open

Noah's shared `~/GitHub/.worktrees` directory needs an explicit entry in `cleanup.worktree_roots` before deployment can reclaim those external lanes. Host-side reclaimed space remains to be measured. Git metadata that fails the existing prune checks stays in place even after gone ledger rows settle.
