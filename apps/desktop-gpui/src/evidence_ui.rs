//! Evidence above a chat's outputs: its proof of work, and its project's decisions.
use super::*;
use hermes_desktop_gpui::{
    project_decisions::{
        self as decisions, ActDecision, Decision, ListDecisions, SaveDecision, Write,
    },
    proof::{self, Changes, Check, Outcome, Proof},
};
use std::cell::RefCell;

/// How many changed files the drawer lists before handing off to Changes.
const FILES_SHOWN: usize = 8;

#[derive(Clone, Debug)]
pub(in crate::workspace) enum DecisionOp {
    Read {
        project: String,
        fence: u64,
    },
    Write {
        write: Write,
        submission: Option<DecisionSubmission>,
    },
}

#[derive(Clone, Debug)]
pub(in crate::workspace) struct DecisionSubmission {
    editor: gpui::EntityId,
    text: String,
    why: String,
}

/// The record/correct form. `target` names the row being corrected at the revision read.
pub(super) struct DecisionForm {
    target: Option<(String, u64)>,
    text: Entity<Editor>,
    why: Entity<Editor>,
}

/// The proof is derived from the transcript; recompute only when what it reads changes.
#[derive(Default)]
pub(super) struct ProofCache(
    RefCell<Option<((u64, usize, bool, Option<u64>, Changes, usize), Proof)>>,
);

#[derive(Default)]
pub(super) struct Evidence {
    pub(super) proof_open: bool,
    proof: ProofCache,
    pub(super) decisions: decisions::Ledger,
    pub(super) form: Option<DecisionForm>,
}

impl Evidence {
    /// A decision field has focus: a click in the panel must not take it back to the chat.
    pub(super) fn editing(&self, window: &Window, cx: &App) -> bool {
        self.form.as_ref().is_some_and(|form| {
            form.text.read(cx).focus.is_focused(window)
                || form.why.read(cx).focus.is_focused(window)
        })
    }

    /// The socket closed: nothing in flight will answer. Typed text stays in its form.
    pub(super) fn disconnect(&mut self) {
        let ledger = &mut self.decisions;
        if ledger.loading {
            ledger.loading = false;
            ledger.error = Some("Connection lost.".into());
        }
        if ledger.writing.take().is_some() {
            ledger.notice = Some(
                "Connection lost before this finished. Check the list, then try again.".into(),
            );
        }
    }
}

impl Workspace {
    fn changes_for(&self, tile: &crate::workspace::Tile) -> Changes {
        if tile.cwd.as_deref().is_none_or(str::is_empty) {
            Changes::NoFolder
        } else {
            tile.live_activity
                .git
                .as_ref()
                .map_or(Changes::Unknown, |git| Changes::Files(git.changed))
        }
    }

    pub(super) fn tile_proof(&self) -> Proof {
        let tile = self.tile();
        let changes = self.changes_for(tile);
        let key = (
            tile.key,
            tile.messages.len(),
            tile.running,
            tile.messages.last().and_then(|m| m.row_id),
            changes,
            tile.live_activity.todo_revision as usize,
        );
        let cache = &self.right_sidebar.evidence.proof.0;
        if let Some((known, proof)) = cache.borrow().as_ref()
            && *known == key
        {
            return proof.clone();
        }
        let proof = proof::proof(
            &tile.messages,
            tile.running,
            changes,
            &tile.live_activity.todos,
        );
        *cache.borrow_mut() = Some((key, proof.clone()));
        proof
    }

    fn open_check_output(&mut self, check: Check, cx: &mut Context<Self>) {
        let item = Artifact {
            id: format!("check:{}", check.index),
            title: check.short(),
            meta: check.status(),
            output: Output::Code {
                language: "text".into(),
                text: if check.output.trim().is_empty() {
                    "The tool recorded no output for this run.".into()
                } else {
                    check.output
                },
            },
        };
        self.open_artifact(self.active, item, cx);
    }

    fn review_change(&mut self, path: Option<String>, cx: &mut Context<Self>) {
        self.open_right_sidebar(RightTab::Changes, cx);
        if let Some(path) = path {
            self.select_right_diff(path, cx);
        }
    }

    /// The collapsed headline, and when open: changes, checks, what to verify, outputs.
    pub(super) fn proof_drawer(&self, palette: Palette, cx: &mut Context<Self>) -> Option<Div> {
        let tile = self.tile();
        if tile.session.is_none() && tile.stored.is_none() {
            return None;
        }
        let proof = self.tile_proof();
        let open = self.right_sidebar.evidence.proof_open;
        let headline =
            if tile.messages.is_empty() && !matches!(proof.changes, Changes::Files(n) if n > 0) {
                "Nothing recorded yet".to_owned()
            } else {
                proof.headline()
            };
        let tone = if proof.failed() > 0 {
            palette.error
        } else if !proof.uncertain.is_empty() {
            palette.brand_ink
        } else if proof.passed() > 0 {
            palette.online
        } else {
            palette.muted
        };
        let mut drawer = column()
            .w_full()
            .mb(px(10.))
            .rounded(px(9.))
            .bg(palette.ink.opacity(0.025))
            .child(
                row()
                    .id("proof-toggle")
                    .w_full()
                    .px(px(10.))
                    .py(px(10.))
                    .gap(px(10.))
                    .rounded(px(9.))
                    .cursor_pointer()
                    .hover(|s| s.bg(palette.hover))
                    .children(probe::region(&self.probe, "proof-toggle", None))
                    .child(div().size(px(7.)).rounded_full().flex_none().bg(tone))
                    .child(
                        column()
                            .flex_1()
                            .min_w_0()
                            .gap(px(3.))
                            .child(
                                div()
                                    .text_size(px(13.))
                                    .font_weight(FontWeight::SEMIBOLD)
                                    .child("Proof of work"),
                            )
                            .child(muted(headline, palette).text_size(px(12.)).line_clamp(2)),
                    )
                    .child(crate::activity_rows::disclosure(open, palette))
                    .on_click(cx.listener(|app, _, _, cx| {
                        app.right_sidebar.evidence.proof_open =
                            !app.right_sidebar.evidence.proof_open;
                        cx.notify();
                    })),
            );
        if !open {
            return Some(drawer);
        }
        let mut body = column()
            .px(px(10.))
            .pb(px(12.))
            .gap(px(10.))
            .children(probe::region(&self.probe, "proof-body", None));

        // Changes: the chat folder's working tree as the status shelf last read it.
        let files = tile.live_activity.files.clone().unwrap_or_default();
        let mut changes = column().gap(px(4.)).child(
            row()
                .justify_between()
                .child(section_label("Changes", palette))
                .when(matches!(proof.changes, Changes::Files(n) if n > 0), |r| {
                    r.child(
                        button("proof-review", "Review changes", palette)
                            .h(px(26.))
                            .text_size(px(12.))
                            .children(probe::region(&self.probe, "proof-review", None))
                            .on_click(cx.listener(|app, _, _, cx| app.review_change(None, cx))),
                    )
                }),
        );
        changes = match proof.changes {
            Changes::NoFolder => changes.child(small("This chat has no project folder.", palette)),
            Changes::Unknown => changes.child(small(
                "Not read yet. Open Changes to read this folder.",
                palette,
            )),
            Changes::Files(0) => changes.child(small("No uncommitted changes.", palette)),
            Changes::Files(n) if files.is_empty() => changes.child(small(
                format!("{n} files changed. Open Changes for the list."),
                palette,
            )),
            Changes::Files(_) => changes
                .children(
                    files
                        .iter()
                        .take(FILES_SHOWN)
                        .enumerate()
                        .map(|(index, file)| {
                            let path = file.path.clone();
                            row()
                                .id(("proof-file", index))
                                .h(px(24.))
                                .px(px(6.))
                                .gap(px(8.))
                                .rounded(px(5.))
                                .cursor_pointer()
                                .hover(|s| s.bg(palette.hover))
                                .children(probe::region(
                                    &self.probe,
                                    format!("proof-file-{index}"),
                                    None,
                                ))
                                .child(
                                    muted(file.status.clone(), palette)
                                        .text_size(px(11.))
                                        .w(px(12.)),
                                )
                                .child(
                                    row_title(file.path.clone())
                                        .text_size(px(12.))
                                        .font_family("JetBrains Mono"),
                                )
                                .child(
                                    div()
                                        .text_size(px(11.))
                                        .text_color(palette.online)
                                        .child(format!("+{}", file.added)),
                                )
                                .child(
                                    div()
                                        .text_size(px(11.))
                                        .text_color(palette.error)
                                        .child(format!("−{}", file.removed)),
                                )
                                .on_click(cx.listener(move |app, _, _, cx| {
                                    app.review_change(Some(path.clone()), cx)
                                }))
                        }),
                )
                .when(files.len() > FILES_SHOWN, |c| {
                    c.child(small(
                        format!("and {} more in Changes", files.len() - FILES_SHOWN),
                        palette,
                    ))
                }),
        };
        body = body.child(changes);

        // Checks: test and build commands with their recorded outcome.
        let mut checks = column().gap(px(4.)).child(section_label("Checks", palette));
        if proof.checks.is_empty() {
            checks = checks.child(small("No tests or builds ran in this chat.", palette));
        }
        for (index, check) in proof.checks.iter().enumerate() {
            let color = match check.outcome {
                Outcome::Passed if check.edited_after => palette.brand_ink,
                Outcome::Passed => palette.online,
                Outcome::Failed(_) => palette.error,
                Outcome::Running | Outcome::Unrecorded => palette.muted,
            };
            let mut status = check.status();
            if check.runs > 1 {
                status.push_str(&format!(" · ran {}×", check.runs));
            }
            if check.outcome == Outcome::Passed && check.edited_after {
                status.push_str(" · before later edits");
            }
            let target = check.clone();
            checks = checks.child(
                row()
                    .id(("proof-check", index))
                    .w_full()
                    .px(px(6.))
                    .py(px(5.))
                    .gap(px(8.))
                    .rounded(px(5.))
                    .cursor_pointer()
                    .hover(|s| s.bg(palette.hover))
                    .children(probe::region(
                        &self.probe,
                        format!("proof-check-{index}"),
                        None,
                    ))
                    .tooltip(crate::shell_widgets::tooltip(
                        "Show this run's output",
                        palette,
                    ))
                    .child(div().size(px(6.)).rounded_full().flex_none().bg(color))
                    .child(
                        column()
                            .flex_1()
                            .min_w_0()
                            .gap(px(2.))
                            .child(div().text_size(px(12.)).text_color(color).child(status))
                            .child(
                                row_title(check.command.clone())
                                    .text_size(px(11.))
                                    .text_color(palette.muted)
                                    .font_family("JetBrains Mono"),
                            ),
                    )
                    .on_click(
                        cx.listener(move |app, _, _, cx| app.open_check_output(target.clone(), cx)),
                    ),
            );
        }
        body = body.child(checks);

        if !proof.uncertain.is_empty() {
            body = body.child(
                column()
                    .gap(px(4.))
                    .children(probe::region(&self.probe, "proof-uncertain", None))
                    .child(section_label("To verify", palette))
                    .children(proof.uncertain.iter().enumerate().map(|(index, line)| {
                        // The line shrinks to the drawer and wraps instead of running past its edge.
                        row()
                            .w_full()
                            .gap(px(6.))
                            .items_start()
                            .child(small("·", palette).flex_none())
                            .child(
                                small(line.clone(), palette)
                                    .relative()
                                    .text_color(palette.ink.opacity(0.8))
                                    .flex_1()
                                    .min_w_0()
                                    .children(probe::region(
                                        &self.probe,
                                        format!("proof-uncertain-{index}"),
                                        None,
                                    )),
                            )
                    })),
            );
        }
        let outputs = tile.artifacts.len();
        body = body.child(
            column()
                .gap(px(4.))
                .child(section_label("Outputs", palette))
                .child(small(
                    match outputs {
                        0 => "No outputs in this chat yet.".to_owned(),
                        1 => "1 output, listed below.".to_owned(),
                        n => format!("{n} outputs, listed below."),
                    },
                    palette,
                )),
        );
        drawer = drawer.child(body);
        Some(drawer)
    }

    // ── Project decisions ───────────────────────────────────────────────────────────────────

    pub(crate) fn decisions_supported(&self) -> bool {
        self.runtime_capability(decisions::CAPABILITY)
    }

    pub(crate) fn runtime_capability(&self, capability: &str) -> bool {
        self.runtime
            .as_ref()
            .is_some_and(|runtime| runtime.capabilities.iter().any(|known| known == capability))
    }

    fn decision_project(&self) -> Option<hermes_desktop_gpui::wire::ProjectRef> {
        self.decisions_supported()
            .then(|| self.tile_project(self.tile()))
            .flatten()
    }

    /// Keeps the ledger on the active chat's project. Called every frame; reads only on change.
    pub(crate) fn sync_decisions(&mut self, cx: &mut Context<Self>) {
        if !self.right_sidebar.prefs.open || self.right_sidebar.prefs.tab != RightTab::Artifacts {
            return;
        }
        let project = self.decision_project().map(|p| p.id);
        let ledger = &self.right_sidebar.evidence.decisions;
        match project {
            None => {
                if ledger.project.is_some() {
                    self.right_sidebar.evidence.decisions = Default::default();
                    self.right_sidebar.evidence.form = None;
                }
            }
            Some(project) => {
                let changed = ledger.project.as_deref() != Some(&project);
                let unread = !ledger.loaded && !ledger.loading && ledger.error.is_none();
                if changed {
                    // A form belongs to its project; another project's ledger starts clean.
                    self.right_sidebar.evidence.form = None;
                }
                if changed || unread {
                    self.read_decisions(project, cx);
                }
            }
        }
    }

    fn read_decisions(&mut self, project: String, cx: &mut Context<Self>) {
        let fence = self.right_sidebar.evidence.decisions.begin_read(&project);
        if !self.call(
            Operation::Decisions(DecisionOp::Read {
                project: project.clone(),
                fence,
            }),
            ListDecisions {
                project_id: project.clone(),
            },
            cx,
        ) {
            self.right_sidebar.evidence.decisions.finish_read(
                &project,
                fence,
                Err("Reconnect to load this project's decisions.".into()),
            );
        }
        cx.notify();
    }

    pub(in crate::workspace) fn finish_decisions(
        &mut self,
        op: DecisionOp,
        reply: Reply,
        cx: &mut Context<Self>,
    ) {
        let ledger = &mut self.right_sidebar.evidence.decisions;
        match op {
            DecisionOp::Read { project, fence } => {
                let result = reply
                    .decode::<ListDecisions>()
                    .map(|page| page.decisions)
                    .map_err(|reason| {
                        format!("Decisions couldn't be loaded: {}", first_line(&reason))
                    });
                ledger.finish_read(&project, fence, result);
            }
            DecisionOp::Write { write, submission } => {
                let result = reply
                    .decode::<SaveDecision>()
                    .map(|reply| reply.decision)
                    .map_err(|reason| decisions::refusal(&reason));
                let saved_target = result
                    .as_ref()
                    .ok()
                    .map(|row| (row.id.clone(), row.revision));
                let conflict = result
                    .as_ref()
                    .is_err_and(|r| r.contains("changed elsewhere"));
                if ledger.finish_write(&write, result)
                    && let (Some(submission), Some(target)) = (submission, saved_target)
                    && let Some(form) = &mut self.right_sidebar.evidence.form
                    && form.text.entity_id() == submission.editor
                {
                    if form.text.read(cx).text == submission.text
                        && form.why.read(cx).text == submission.why
                    {
                        self.right_sidebar.evidence.form = None;
                    } else {
                        // The next save corrects the row that was just stored.
                        form.target = Some(target);
                    }
                }
                if conflict
                    && let Write::Save { project, .. }
                    | Write::Dismiss { project, .. }
                    | Write::Restore { project, .. } = write
                {
                    self.read_decisions(project, cx);
                }
            }
        }
        cx.notify();
    }

    fn open_decision_form(
        &mut self,
        target: Option<&Decision>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let text = cx.new(|cx| Editor::new(cx, "What was decided", true));
        let why = cx.new(|cx| Editor::new(cx, "Why (optional)", true));
        cx.observe(&text, |_, _, cx| cx.notify()).detach();
        cx.observe(&why, |_, _, cx| cx.notify()).detach();
        if let Some(decision) = target {
            text.update(cx, |editor, cx| {
                editor.set_text(decision.decision.clone(), cx)
            });
            why.update(cx, |editor, cx| {
                editor.set_text(decision.rationale.clone(), cx)
            });
        }
        text.read(cx).focus.focus(window);
        self.right_sidebar.evidence.decisions.notice = None;
        self.right_sidebar.evidence.form = Some(DecisionForm {
            target: target.map(|d| (d.id.clone(), d.revision)),
            text,
            why,
        });
        cx.notify();
    }

    fn save_decision(&mut self, cx: &mut Context<Self>) {
        let Some(project) = self.right_sidebar.evidence.decisions.project.clone() else {
            return;
        };
        let Some(form) = &self.right_sidebar.evidence.form else {
            return;
        };
        let submission = DecisionSubmission {
            editor: form.text.entity_id(),
            text: form.text.read(cx).text.clone(),
            why: form.why.read(cx).text.clone(),
        };
        let decision = submission.text.trim().to_owned();
        if decision.is_empty() {
            return;
        }
        let rationale = submission.why.trim().to_owned();
        let (id, revision) = match &form.target {
            Some((id, revision)) => (id.clone(), Some(*revision)),
            None => (format!("d-{}", uuid::Uuid::new_v4().simple()), None),
        };
        let write = Write::Save {
            project: project.clone(),
            id: id.clone(),
        };
        if !self
            .right_sidebar
            .evidence
            .decisions
            .begin_write(write.clone())
        {
            return;
        }
        if !self.call(
            Operation::Decisions(DecisionOp::Write {
                write: write.clone(),
                submission: Some(submission),
            }),
            SaveDecision {
                project_id: project,
                id,
                decision,
                rationale,
                revision,
            },
            cx,
        ) {
            self.right_sidebar
                .evidence
                .decisions
                .finish_write(&write, Err("Reconnect to save. Your text is kept.".into()));
        }
        cx.notify();
    }

    fn act_decision(&mut self, decision: &Decision, action: &'static str, cx: &mut Context<Self>) {
        let project = decision.project_id.clone();
        let id = decision.id.clone();
        let write = if action == "dismiss" {
            Write::Dismiss {
                project: project.clone(),
                id: id.clone(),
            }
        } else {
            Write::Restore {
                project: project.clone(),
                id: id.clone(),
            }
        };
        if !self
            .right_sidebar
            .evidence
            .decisions
            .begin_write(write.clone())
        {
            return;
        }
        if !self.call(
            Operation::Decisions(DecisionOp::Write {
                write: write.clone(),
                submission: None,
            }),
            ActDecision {
                project_id: project,
                id,
                revision: decision.revision,
                action,
            },
            cx,
        ) {
            self.right_sidebar
                .evidence
                .decisions
                .finish_write(&write, Err("Reconnect to change this decision.".into()));
        }
        cx.notify();
    }

    fn decision_form(&self, form: &DecisionForm, palette: Palette, cx: &mut Context<Self>) -> Div {
        let saving = self.right_sidebar.evidence.decisions.busy();
        let ready = !form.text.read(cx).text.trim().is_empty() && !saving;
        let field = |editor: &Entity<Editor>, id: &'static str| {
            div()
                .w_full()
                .px(px(8.))
                .py(px(6.))
                .rounded(px(6.))
                .bg(palette.composer)
                .children(probe::region(&self.probe, id, None))
                .on_action(cx.listener(|app, _: &crate::ui::Send, _, cx| {
                    app.save_decision(cx);
                    cx.stop_propagation();
                }))
                .child(editor.clone())
        };
        column()
            .gap(px(6.))
            .py(px(6.))
            .child(field(&form.text, "decision-text"))
            .child(field(&form.why, "decision-why"))
            .child(
                row()
                    .gap(px(6.))
                    .child(
                        button(
                            "decision-save",
                            if saving { "Saving…" } else { "Save" },
                            palette,
                        )
                        .h(px(26.))
                        .text_size(px(12.))
                        .when(ready, |b| b.bg(palette.brand).text_color(palette.on_brand))
                        .when(!ready, |b| b.opacity(0.55))
                        .children(probe::region(&self.probe, "decision-save", None))
                        .when(ready, |b| {
                            b.on_click(cx.listener(|app, _, _, cx| app.save_decision(cx)))
                        }),
                    )
                    .child(
                        button("decision-cancel", "Cancel", palette)
                            .h(px(26.))
                            .text_size(px(12.))
                            .children(probe::region(&self.probe, "decision-cancel", None))
                            .on_click(cx.listener(|app, _, window, cx| {
                                app.right_sidebar.evidence.form = None;
                                app.right_sidebar.evidence.decisions.notice = None;
                                app.focus_draft(window, cx);
                                cx.notify();
                            })),
                    ),
            )
    }

    /// The active chat's project decisions: what was decided, and why.
    pub(super) fn decision_ledger(&self, palette: Palette, cx: &mut Context<Self>) -> Option<Div> {
        let project = self.decision_project()?;
        let evidence = &self.right_sidebar.evidence;
        let ledger = &evidence.decisions;
        if ledger.project.as_deref() != Some(project.id.as_str()) {
            return None;
        }
        let active: Vec<Decision> = ledger.active().cloned().collect();
        let busy = ledger.busy();
        let editing = evidence
            .form
            .as_ref()
            .and_then(|form| form.target.as_ref().map(|t| t.0.clone()));
        let mut ledger_view = column()
            .w_full()
            .mb(px(10.))
            .px(px(10.))
            .py(px(10.))
            .gap(px(8.))
            .rounded(px(9.))
            .bg(palette.ink.opacity(0.025))
            .children(probe::region(&self.probe, "decisions", None))
            .child(
                row()
                    .gap(px(8.))
                    .child(crate::ui::pantheon_ui::project_dot(&project.color, palette))
                    .child(
                        column()
                            .flex_1()
                            .min_w_0()
                            .gap(px(2.))
                            .child(div().text_size(px(13.)).font_weight(FontWeight::SEMIBOLD).child("Decisions"))
                            .child(muted(project.name.clone(), palette).text_size(px(12.)).line_clamp(1)),
                    )
                    .when(evidence.form.as_ref().is_none_or(|f| f.target.is_some()), |r| {
                        r.child(
                            button("decision-new", "Record", palette)
                                .h(px(26.))
                                .text_size(px(12.))
                                .children(probe::region(&self.probe, "decision-new", None))
                                .tooltip(crate::shell_widgets::tooltip(
                                    "Record a decision and why, so later work in this project follows it",
                                    palette,
                                ))
                                .when(!busy, |b| {
                                    b.on_click(cx.listener(|app, _, window, cx| app.open_decision_form(None, window, cx)))
                                }),
                        )
                    }),
            );
        let shown = if ledger.show_all {
            active.len()
        } else {
            decisions::FIRST.min(active.len())
        };
        if let Some(form) = evidence.form.as_ref()
            && !active[..shown]
                .iter()
                .any(|decision| editing.as_deref() == Some(decision.id.as_str()))
        {
            ledger_view = ledger_view.child(self.decision_form(form, palette, cx));
        }
        if let Some(notice) = &ledger.notice {
            ledger_view = ledger_view.child(
                small(notice.clone(), palette)
                    .text_color(palette.error)
                    .children(probe::region(&self.probe, "decision-notice", None)),
            );
        }
        if ledger.loading && !ledger.loaded {
            ledger_view = ledger_view.child(small("Loading decisions…", palette));
        }
        if let Some(error) = &ledger.error {
            let project_id = project.id.clone();
            ledger_view = ledger_view.child(
                row()
                    .gap(px(8.))
                    .children(probe::region(&self.probe, "decisions-error", None))
                    .child(
                        small(
                            if ledger.loaded {
                                format!("{error} Showing the last list.")
                            } else {
                                error.clone()
                            },
                            palette,
                        )
                        .text_color(palette.error)
                        .flex_1(),
                    )
                    .child(
                        button("decisions-retry", "Retry", palette)
                            .h(px(26.))
                            .text_size(px(12.))
                            .children(probe::region(&self.probe, "decisions-retry", None))
                            .on_click(cx.listener(move |app, _, _, cx| {
                                app.read_decisions(project_id.clone(), cx)
                            })),
                    ),
            );
        }
        if ledger.loaded && active.is_empty() && evidence.form.is_none() {
            ledger_view = ledger_view.child(small(
                "Nothing recorded yet. Record a decision so later work in this project follows it.",
                palette,
            ));
        }
        for (index, decision) in active.iter().take(shown).enumerate() {
            if editing.as_deref() == Some(decision.id.as_str()) {
                if let Some(form) = &evidence.form {
                    ledger_view = ledger_view.child(self.decision_form(form, palette, cx));
                }
                continue;
            }
            let correct = decision.clone();
            let dismiss = decision.clone();
            ledger_view = ledger_view.child(
                column()
                    .w_full()
                    .gap(px(3.))
                    .pt(px(6.))
                    .border_t_1()
                    .border_color(palette.line)
                    .children(probe::region(
                        &self.probe,
                        format!("decision-{index}"),
                        None,
                    ))
                    .child(
                        div()
                            .text_size(px(13.))
                            .text_color(palette.ink.opacity(0.9))
                            .child(decision.decision.clone()),
                    )
                    .when(!decision.rationale.is_empty(), |c| {
                        c.child(small(decision.rationale.clone(), palette))
                    })
                    .child(
                        row()
                            .gap(px(2.))
                            .child(
                                button(("decision-correct", index), "Correct", palette)
                                    .h(px(24.))
                                    .px(px(6.))
                                    .text_size(px(12.))
                                    .text_color(palette.muted)
                                    .children(probe::region(
                                        &self.probe,
                                        format!("decision-correct-{index}"),
                                        None,
                                    ))
                                    .when(!busy, |b| {
                                        b.on_click(cx.listener(move |app, _, window, cx| {
                                            app.open_decision_form(Some(&correct), window, cx)
                                        }))
                                    }),
                            )
                            .child(
                                button(("decision-dismiss", index), "Dismiss", palette)
                                    .h(px(24.))
                                    .px(px(6.))
                                    .text_size(px(12.))
                                    .text_color(palette.muted)
                                    .children(probe::region(
                                        &self.probe,
                                        format!("decision-dismiss-{index}"),
                                        None,
                                    ))
                                    .tooltip(crate::shell_widgets::tooltip(
                                        "Hide this decision. You can restore it right after.",
                                        palette,
                                    ))
                                    .when(!busy, |b| {
                                        b.on_click(cx.listener(move |app, _, _, cx| {
                                            app.act_decision(&dismiss, "dismiss", cx)
                                        }))
                                    }),
                            ),
                    ),
            );
        }
        if active.len() > shown {
            ledger_view = ledger_view.child(
                button(
                    "decisions-more",
                    format!("Show all {}", active.len()),
                    palette,
                )
                .h(px(26.))
                .text_size(px(12.))
                .children(probe::region(&self.probe, "decisions-more", None))
                .on_click(cx.listener(|app, _, _, cx| {
                    app.right_sidebar.evidence.decisions.show_all = true;
                    cx.notify();
                })),
            );
        }
        if let Some(dismissed) = ledger.dismissed.clone() {
            ledger_view = ledger_view.child(
                row()
                    .gap(px(8.))
                    .pt(px(6.))
                    .border_t_1()
                    .border_color(palette.line)
                    .children(probe::region(&self.probe, "decision-dismissed", None))
                    .child(
                        small(
                            format!("Dismissed “{}”", short_text(&dismissed.decision)),
                            palette,
                        )
                        .flex_1()
                        .line_clamp(1),
                    )
                    .child(
                        button("decision-restore", "Restore", palette)
                            .h(px(26.))
                            .text_size(px(12.))
                            .children(probe::region(&self.probe, "decision-restore", None))
                            .when(!busy, |b| {
                                b.on_click(cx.listener(move |app, _, _, cx| {
                                    app.act_decision(&dismissed, "restore", cx)
                                }))
                            }),
                    ),
            );
        }
        Some(ledger_view)
    }

    pub(crate) fn evidence_observation(&self, cx: &App) -> serde_json::Value {
        let form = self.right_sidebar.evidence.form.as_ref();
        let typed = form.map(|f| (f.text.read(cx).text.clone(), f.why.read(cx).text.clone()));
        let mut value = self.evidence_state();
        value["decisionTyped"] = serde_json::json!(typed);
        value
    }

    fn evidence_state(&self) -> serde_json::Value {
        let proof = self.tile_proof();
        let ledger = &self.right_sidebar.evidence.decisions;
        serde_json::json!({
            "proofOpen": self.right_sidebar.evidence.proof_open,
            "proofHeadline": proof.headline(),
            "checks": proof.checks.iter().map(|c| serde_json::json!({
                "command": c.command, "status": c.status(), "editedAfter": c.edited_after, "runs": c.runs,
            })).collect::<Vec<_>>(),
            "uncertain": proof.uncertain,
            "decisionsProject": ledger.project,
            "decisions": ledger.active().map(|d| serde_json::json!({
                "id": d.id, "decision": d.decision, "rationale": d.rationale, "revision": d.revision,
            })).collect::<Vec<_>>(),
            "decisionsLoading": ledger.loading,
            "decisionsError": ledger.error,
            "decisionNotice": ledger.notice,
            "decisionDismissed": ledger.dismissed.as_ref().map(|d| d.id.clone()),
            "decisionForm": self.right_sidebar.evidence.form.as_ref().map(|f| f.target.as_ref().map(|t| t.0.clone())),
        })
    }
}

fn section_label(text: &'static str, palette: Palette) -> Div {
    div()
        .text_size(px(11.))
        .font_weight(FontWeight::SEMIBOLD)
        .text_color(palette.muted)
        .child(text)
}

fn small(text: impl Into<SharedString>, palette: Palette) -> Div {
    muted(text, palette).text_size(px(12.))
}

fn short_text(text: &str) -> String {
    if text.chars().count() <= 48 {
        text.to_owned()
    } else {
        format!("{}…", text.chars().take(47).collect::<String>())
    }
}

fn first_line(text: &str) -> &str {
    text.lines().next().unwrap_or(text)
}
