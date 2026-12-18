//! Transport hooks for the activity stack, always fenced to its owning tile/session.
use super::{Operation, Tile, Workspace};
use gpui::Context;
use hermes_desktop_gpui::{
    activity_state::*,
    gateway::Reply,
    wire::{Message, Method},
};
use serde::Serialize;
use serde_json::Value;

/// `/goal <arg>` through `command.dispatch`, the path a typed slash command takes.
#[derive(Serialize)]
struct DispatchGoal {
    name: &'static str,
    arg: &'static str,
    session_id: String,
}

impl Method for DispatchGoal {
    const NAME: &'static str = "command.dispatch";
    type Reply = Value;
}

pub(super) enum Request {
    Read {
        tile: u64,
        session: String,
        revision: u64,
        kind: ReadKind,
        path: Option<String>,
    },
    Stop {
        tile: u64,
        session: String,
        id: String,
        process: bool,
    },
    Goal {
        tile: u64,
        session: String,
        command: &'static str,
    },
}

impl Workspace {
    /// Re-read Home's roster while it lists a Thrall, so a task that finished
    /// or stalled drops out even when its transcript event never reached us.
    pub(crate) fn refresh_home_roster(&mut self, cx: &mut Context<Self>) {
        let keys: Vec<u64> = self
            .tabs
            .iter()
            .filter(|tile| !tile.refreshing && !self.home_thralls(tile).is_empty())
            .map(|tile| tile.key)
            .collect();
        for key in keys {
            self.refresh_status_stack(key, cx);
        }
    }

    pub(crate) fn refresh_status_stack(&mut self, key: u64, cx: &mut Context<Self>) {
        let Some(tile) = self.tile_ref(key) else {
            return;
        };
        let Some(snapshot) = tile.session.as_ref().filter(|_| !tile.refreshing) else {
            return;
        };
        let session = snapshot.session_id.clone();
        let activity_revision = tile.live_activity.revision;
        let goal_updates = tile.live_activity.goal.updates;
        let cwd = tile.cwd.clone();
        let unsupported = tile.live_activity.unsupported.clone();
        let review_open = tile.live_activity.expanded.contains("review");
        for kind in [
            ReadKind::Subagents,
            ReadKind::Processes,
            ReadKind::Git,
            ReadKind::Control,
        ]
        .into_iter()
        .chain(review_open.then_some(ReadKind::Review))
        {
            // A control read is fenced by live `session.control.update`s, not activity events.
            let revision = if kind == ReadKind::Control {
                goal_updates
            } else {
                activity_revision
            };
            if unsupported.contains(&kind) || (kind == ReadKind::Git && cwd.is_none()) {
                continue;
            }
            if self.requests.values().any(|operation| matches!(operation, Operation::StatusStack(Request::Read { tile, kind: pending, .. }) if *tile == key && *pending == kind)) { continue; }
            // One git read per working directory: a sibling tile's read in flight answers this tile too.
            if kind == ReadKind::Git && self.requests.values().any(|operation| matches!(operation, Operation::StatusStack(Request::Read { kind: ReadKind::Git, path: pending, .. }) if *pending == cwd)) { continue; }
            let operation = Operation::StatusStack(Request::Read {
                tile: key,
                session: session.clone(),
                revision,
                kind,
                path: cwd.clone(),
            });
            match kind {
                ReadKind::Subagents => {
                    self.call(
                        operation,
                        ReadSubagents {
                            session_id: session.clone(),
                        },
                        cx,
                    );
                }
                ReadKind::Processes => {
                    self.call(
                        operation,
                        ReadProcesses {
                            session_id: session.clone(),
                        },
                        cx,
                    );
                }
                ReadKind::Git => {
                    self.call(
                        operation,
                        ReadGit {
                            path: cwd.clone().unwrap_or_default(),
                        },
                        cx,
                    );
                }
                ReadKind::Review => {
                    self.call(
                        operation,
                        ReadReview {
                            path: cwd.clone().unwrap_or_default(),
                            scope: "uncommitted",
                        },
                        cx,
                    );
                }
                ReadKind::Control => {
                    self.call(
                        operation,
                        ReadControl {
                            session_id: session.clone(),
                        },
                        cx,
                    );
                }
            }
        }
    }

    pub(crate) fn toggle_stack(&mut self, key: u64, id: String, cx: &mut Context<Self>) {
        let Some(tile) = self.tile_mut(key) else {
            return;
        };
        tile.live_activity.toggle(&id);
        if id == "review" && tile.live_activity.expanded.contains(&id) {
            tile.live_activity.review_error = false;
            let Some(snapshot) = tile.session.as_ref() else {
                return;
            };
            let (session, revision, path) = (
                snapshot.session_id.clone(),
                tile.live_activity.revision,
                tile.cwd.clone().unwrap_or_default(),
            );
            self.call(
                Operation::StatusStack(Request::Read {
                    tile: key,
                    session,
                    revision,
                    kind: ReadKind::Review,
                    path: Some(path.clone()),
                }),
                ReadReview {
                    path,
                    scope: "uncommitted",
                },
                cx,
            );
        }
        cx.notify();
    }

    pub(crate) fn stop_stack_work(
        &mut self,
        key: u64,
        id: String,
        process: bool,
        cx: &mut Context<Self>,
    ) {
        let Some(tile) = self.tile_mut(key) else {
            return;
        };
        let Some(snapshot) = tile.session.as_ref() else {
            return;
        };
        let session = snapshot.session_id.clone();
        if process {
            let Some(item) = tile
                .live_activity
                .processes
                .iter_mut()
                .find(|item| item.session_id == id && item.running() && !item.stopping)
            else {
                return;
            };
            item.stopping = true;
            item.feedback = None;
        } else {
            let Some(item) = tile
                .live_activity
                .subagents
                .get_mut(&id)
                .filter(|item| !item.terminal() && !item.stopping)
            else {
                return;
            };
            item.stopping = true;
            item.feedback = None;
        }
        let operation = Operation::StatusStack(Request::Stop {
            tile: key,
            session: session.clone(),
            id: id.clone(),
            process,
        });
        let sent = if process {
            self.call(
                operation,
                StopProcess {
                    session_id: session,
                    process_id: id.clone(),
                },
                cx,
            )
        } else {
            self.call(
                operation,
                StopSubagent {
                    session_id: session,
                    subagent_id: id.clone(),
                },
                cx,
            )
        };
        if !sent && let Some(tile) = self.tile_mut(key) {
            tile.stop_feedback(&id, process, false);
        }
        cx.notify();
    }

    /// The goal row's Continue (`/goal continue`) and Dismiss (`/goal clear`): the same command a
    /// typed `/goal` runs. A continue's kickoff is then sent like an expanded skill, the bubble
    /// keeping `/goal continue`; the gateway's `session.control.update` repaints the row.
    pub(crate) fn goal_command(&mut self, key: u64, command: &'static str, cx: &mut Context<Self>) {
        let Some(tile) = self.tile_mut(key) else {
            return;
        };
        let Some(snapshot) = tile.session.as_ref() else {
            return;
        };
        if tile.live_activity.goal.command.is_some() {
            return;
        }
        let session = snapshot.session_id.clone();
        tile.live_activity.goal.command = Some(command);
        tile.notice = None;
        let sent = self.call(
            Operation::StatusStack(Request::Goal {
                tile: key,
                session: session.clone(),
                command,
            }),
            DispatchGoal {
                name: "goal",
                arg: command,
                session_id: session,
            },
            cx,
        );
        if !sent && let Some(tile) = self.tile_mut(key) {
            tile.live_activity.goal.command = None;
        }
        cx.notify();
    }

    fn goal_commanded(
        &mut self,
        key: u64,
        session: String,
        command: &'static str,
        reply: Reply,
        cx: &mut Context<Self>,
    ) {
        let Some(tile) = self.tile_mut(key).filter(|tile| {
            tile.session
                .as_ref()
                .is_some_and(|snapshot| snapshot.session_id == session)
        }) else {
            return;
        };
        tile.live_activity.goal.command = None;
        let failed = if command == "clear" {
            "Couldn't dismiss the goal · try again"
        } else {
            "Couldn't continue the goal · try again"
        };
        match reply.decode::<DispatchGoal>() {
            Ok(value) if value["type"] == "send" => {
                let message = value["message"].as_str().map(str::trim).unwrap_or_default();
                let shown = value["display"]
                    .as_str()
                    .filter(|text| !text.is_empty())
                    .map_or_else(|| format!("/goal {command}"), str::to_owned);
                if message.is_empty()
                    || !self.submit_prompt(key, shown, Some(message.to_owned()), false, cx)
                {
                    if let Some(tile) = self.tile_mut(key) {
                        tile.notice = Some(failed.into());
                    }
                }
            }
            Ok(_) => {}
            Err(_) => tile.notice = Some(failed.into()),
        }
        self.refresh_status_stack(key, cx);
    }

    pub(super) fn finish_status_stack(
        &mut self,
        request: Request,
        reply: Reply,
        cx: &mut Context<Self>,
    ) {
        match request {
            Request::Read {
                tile: key,
                session,
                revision,
                kind,
                path,
            } => {
                let Some(tile) = self.tile_mut(key).filter(|tile| {
                    tile.session
                        .as_ref()
                        .is_some_and(|snapshot| snapshot.session_id == session)
                }) else {
                    return;
                };
                if matches!(kind, ReadKind::Git | ReadKind::Review) && tile.cwd != path {
                    return;
                }
                match kind {
                    ReadKind::Subagents => match reply.decode::<ReadSubagents>() {
                        Ok(snapshot) if tile.live_activity.revision == revision => {
                            tile.live_activity.reconcile_subagents(&snapshot);
                            if tile
                                .child_session
                                .as_ref()
                                .is_some_and(|view| !view.running)
                            {
                                self.poll_child_session(key, cx);
                            }
                        }
                        Ok(_) => {}
                        Err(_) => {
                            tile.live_activity.unsupported.insert(kind);
                        }
                    },
                    ReadKind::Processes => match reply.decode::<ReadProcesses>() {
                        Ok(snapshot) if tile.live_activity.revision == revision => {
                            let mut processes = snapshot.processes;
                            for item in &mut processes {
                                if let Some(previous) = tile
                                    .live_activity
                                    .processes
                                    .iter()
                                    .find(|old| old.session_id == item.session_id)
                                {
                                    item.stopping = previous.stopping && item.running();
                                    item.feedback.clone_from(&previous.feedback);
                                }
                            }
                            tile.live_activity.processes = processes;
                        }
                        Ok(_) => {}
                        Err(_) => {
                            tile.live_activity.unsupported.insert(kind);
                        }
                    },
                    ReadKind::Git => match reply.decode::<ReadGit>() {
                        Ok(status) => {
                            for sibling in &mut self.tabs {
                                if sibling.cwd == path {
                                    sibling.live_activity.git = status.clone();
                                }
                            }
                        }
                        Err(_) => {
                            tile.live_activity.unsupported.insert(kind);
                        }
                    },
                    ReadKind::Review => match reply.decode::<ReadReview>() {
                        Ok(review) => {
                            tile.live_activity.files = Some(review.files);
                            tile.live_activity.review_error = false;
                        }
                        Err(_) => tile.live_activity.review_error = true,
                    },
                    ReadKind::Control => match reply.decode::<ReadControl>() {
                        Ok(snapshot) if tile.live_activity.goal.updates == revision => {
                            tile.live_activity.goal.apply(&snapshot.control["goal"]);
                        }
                        Ok(_) => {}
                        Err(_) => {
                            tile.live_activity.goal.read_failed = true;
                            tile.live_activity.unsupported.insert(kind);
                        }
                    },
                }
            }
            Request::Stop {
                tile: key,
                session,
                id,
                process,
            } => {
                let confirmed = if process {
                    reply.decode::<StopProcess>().is_ok_and(|receipt| {
                        matches!(receipt.status.as_str(), "killed" | "already_exited")
                    })
                } else {
                    reply
                        .decode::<StopSubagent>()
                        .is_ok_and(|receipt| receipt.found)
                };
                if let Some(tile) = self.tile_mut(key).filter(|tile| {
                    tile.session
                        .as_ref()
                        .is_some_and(|snapshot| snapshot.session_id == session)
                }) {
                    tile.stop_feedback(&id, process, confirmed);
                }
                self.refresh_status_stack(key, cx);
            }
            Request::Goal {
                tile,
                session,
                command,
            } => self.goal_commanded(tile, session, command, reply, cx),
        }
        cx.notify();
    }

    pub(crate) fn toggle_activity_row(&mut self, id: String, cx: &mut Context<Self>) {
        crate::activity_rows::toggle(&id, cx);
        for tile in &mut self.tabs {
            tile.reset_activity_list();
        }
        cx.notify();
    }
}

impl Tile {
    pub(super) fn sync_activity_projection(&mut self) {
        let next =
            hermes_desktop_gpui::activity_state::visible_indices(&self.messages, self.running);
        if next != self.visible_messages {
            self.reset_activity_list();
        }
    }

    // Activity updates can regroup rows without opting the reader back into follow.
    pub(super) fn reset_activity_list(&mut self) {
        let position = self
            .is_scrolled_up()
            .then(|| self.list.logical_scroll_top());
        let message = position.and_then(|position| match self.thread_item_at(position.item_ix) {
            Some(super::ThreadItem::Message(index)) => Some(index),
            _ => None,
        });
        self.reset_list();
        if let Some(mut position) = position {
            if let Some(index) = message {
                // A grouped tool sibling is represented by the preceding visible row.
                if let Some(visible) = self.visible_messages.iter().rposition(|&row| row <= index) {
                    position.item_ix = visible + usize::from(self.is_updates());
                }
            }
            self.list.scroll_to(position);
        }
    }

    fn stop_feedback(&mut self, id: &str, process: bool, confirmed: bool) {
        let feedback = Some(
            if confirmed {
                "Stop requested"
            } else {
                "Couldn't stop. Try again."
            }
            .into(),
        );
        if process {
            if let Some(item) = self
                .live_activity
                .processes
                .iter_mut()
                .find(|item| item.session_id == id)
            {
                item.stopping = false;
                item.feedback = feedback;
                if confirmed {
                    item.status = "exited".into();
                }
            }
        } else if let Some(item) = self.live_activity.subagents.get_mut(id) {
            item.stopping = false;
            item.feedback = feedback;
        }
    }

    pub(super) fn activity_event(&mut self, kind: &str, payload: &Value) {
        if matches!(
            kind,
            "subagent.spawn_requested"
                | "subagent.start"
                | "subagent.progress"
                | "subagent.thinking"
                | "subagent.tool"
                | "subagent.complete"
        ) {
            self.live_activity.subagent_event(kind, payload);
        }
        if kind == "todo.updated" || kind == "tool.complete" && payload["todos"].is_array() {
            self.live_activity.todos_event(payload);
        }
        if kind == "session.control.update" {
            self.live_activity.goal.update(&payload["control"]["goal"]);
        }
        if matches!(kind, "agent.terminal.output" | "terminal.close") {
            if let Some(id) = payload["process_id"].as_str() {
                if let Some(process) = self
                    .live_activity
                    .processes
                    .iter_mut()
                    .find(|process| process.session_id == id)
                {
                    if kind == "terminal.close" {
                        process.status = "exited".into();
                    } else if let Some(chunk) = payload["chunk"].as_str() {
                        let tail = process.output_tail.get_or_insert_with(String::new);
                        tail.push_str(chunk);
                        if let Some((cut, _)) = tail.char_indices().rev().nth(16_383) {
                            *tail = tail[cut..].to_owned();
                        }
                    }
                }
            }
            self.live_activity.revision += 1;
        }
        if matches!(kind, "tool.start" | "tool.complete") {
            if self.submission.pending().is_some() {
                self.live_activity
                    .deferred_tools
                    .push((kind.into(), payload.clone()));
            } else {
                self.apply_activity_tool(kind, payload);
            }
        }
        if kind == "message.complete" {
            self.live_activity.goal.turn_settled();
            let mut changed = false;
            for row in &mut self.messages {
                if row.tool_status.as_deref() == Some("running") {
                    changed = true;
                    row.tool_status = Some("interrupted".into());
                    row.tool_duration_s = row
                        .tool_started_at
                        .take()
                        .map(|at| at.elapsed().as_secs_f64());
                }
            }
            if changed {
                self.reset_activity_list();
            }
        }
    }
    pub(super) fn flush_activity_tools(&mut self) {
        for (kind, payload) in std::mem::take(&mut self.live_activity.deferred_tools) {
            self.apply_activity_tool(&kind, &payload);
        }
        self.sync_activity_projection();
    }

    fn apply_activity_tool(&mut self, kind: &str, payload: &Value) {
        let Some(id) = payload["tool_id"].as_str() else {
            return;
        };
        let existing = self
            .messages
            .iter()
            .position(|row| row.role == "tool" && row.tool_call_id.as_deref() == Some(id));
        let mut message = existing
            .map(|index| self.messages[index].clone())
            .unwrap_or_else(|| Message::plain("tool", String::new()));
        message.tool_call_id = Some(id.into());
        message.name = payload["name"].as_str().map(str::to_owned).or(message.name);
        if let Some(args) = payload.get("args") {
            message.tool_args = Some(args.clone());
        }
        if kind == "tool.start" {
            message
                .tool_started_at
                .get_or_insert_with(std::time::Instant::now);
        }
        message.tool_duration_s = payload["duration_s"].as_f64().or_else(|| {
            (kind == "tool.complete")
                .then(|| {
                    message
                        .tool_started_at
                        .take()
                        .map(|at| at.elapsed().as_secs_f64())
                })
                .flatten()
        });
        message.tool_status = Some(
            if kind == "tool.start" {
                "running"
            } else if result_failed(
                payload.get("result"),
                payload["result_text"].as_str().unwrap_or(""),
            ) {
                "failed"
            } else {
                "done"
            }
            .into(),
        );
        if kind == "tool.complete" {
            message.text = Some(
                payload["result_text"]
                    .as_str()
                    .map(str::to_owned)
                    .unwrap_or_else(|| payload.get("result").map(pretty).unwrap_or_default()),
            );
        }
        if let Some(index) = existing {
            self.messages[index] = message;
        } else {
            self.push_message(message);
        }
        self.reset_activity_list();
    }
}
