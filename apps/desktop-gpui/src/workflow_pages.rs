use super::{Operation, Workspace};
use crate::pages::{Page, PageContent};
use gpui::Context;
use hermes_desktop_gpui::{
    gateway::Reply,
    workflow_reads::{LibraryIndex, LibrarySession, LibrarySessions, LibraryTranscript, Routines},
};
use std::collections::VecDeque;

pub(super) enum WorkflowRead {
    LibrarySessions,
    LibraryTranscript(Box<LibraryLoad>),
    Routines,
}

impl WorkflowRead {
    fn page(&self) -> Page {
        match self {
            Self::LibrarySessions | Self::LibraryTranscript(_) => Page::Library,
            Self::Routines => Page::Routines,
        }
    }
}

pub(super) struct LibraryLoad {
    remaining: VecDeque<LibrarySession>,
    chat: LibrarySession,
    offset: usize,
    index: LibraryIndex,
    failure: Option<String>,
}

impl Workspace {
    pub(super) fn start_workflow(&mut self, page: Page, cx: &mut Context<Self>) -> bool {
        self.workflow_revision += 1;
        let revision = self.workflow_revision;
        match page {
            Page::Library => self.call(
                Operation::Workflow(revision, WorkflowRead::LibrarySessions),
                LibrarySessions::default(),
                cx,
            ),
            Page::Routines => self.call(
                Operation::Workflow(revision, WorkflowRead::Routines),
                Routines {},
                cx,
            ),
            _ => unreachable!(),
        }
    }

    pub(super) fn finish_workflow(
        &mut self,
        revision: u64,
        read: WorkflowRead,
        reply: Reply,
        cx: &mut Context<Self>,
    ) {
        let page = read.page();
        if revision != self.workflow_revision || self.visible_page() != Some(page) {
            return;
        }
        let result = match read {
            WorkflowRead::Routines => reply.decode::<Routines>().map(|jobs| {
                jobs.into_iter()
                    .map(|job| job.row())
                    .collect::<Vec<_>>()
                    .into()
            }),
            WorkflowRead::LibrarySessions => match reply.decode::<LibrarySessions>() {
                Ok(list) => {
                    let failure = list.errors.first().map(|error| {
                        format!("Session history for {}: {}", error.profile, error.error)
                    });
                    self.read_library(
                        revision,
                        list.sessions,
                        LibraryIndex::default(),
                        failure,
                        cx,
                    );
                    return;
                }
                Err(error) => Err(error),
            },
            WorkflowRead::LibraryTranscript(mut load) => {
                match reply
                    .decode::<LibraryTranscript<'_>>()
                    .and_then(|transcript| load.index.read(&load.chat, load.offset, transcript))
                {
                    Ok(Some(offset)) => {
                        load.offset = offset;
                        self.read_library_chat(revision, load, cx);
                        return;
                    }
                    Ok(None) => load.index.finish_chat(true),
                    Err(error) => {
                        load.index.finish_chat(false);
                        load.failure.get_or_insert(error);
                    }
                }
                self.read_library(revision, load.remaining, load.index, load.failure, cx);
                return;
            }
        };
        self.page_data.0.insert(page, result);
    }

    fn read_library(
        &mut self,
        revision: u64,
        mut remaining: VecDeque<LibrarySession>,
        index: LibraryIndex,
        failure: Option<String>,
        cx: &mut Context<Self>,
    ) {
        if let Some(chat) = remaining.pop_front() {
            self.read_library_chat(
                revision,
                Box::new(LibraryLoad {
                    remaining,
                    chat,
                    offset: 0,
                    index,
                    failure,
                }),
                cx,
            );
        } else {
            let rows = index.rows();
            let result = match failure {
                Some(error) if rows.is_empty() => Err(error),
                Some(error) => Ok(PageContent {
                    rows,
                    warning: Some(format!("Some chats could not be read · {error}")),
                }),
                None => Ok(rows.into()),
            };
            self.page_data.0.insert(Page::Library, result);
        }
    }

    fn read_library_chat(&mut self, revision: u64, load: Box<LibraryLoad>, cx: &mut Context<Self>) {
        let session_id = load.chat.id.clone();
        let offset = load.offset;
        if !self.call(
            Operation::Workflow(revision, WorkflowRead::LibraryTranscript(load)),
            LibraryTranscript::new(&session_id, offset),
            cx,
        ) {
            self.page_data
                .0
                .insert(Page::Library, Err("Gateway unavailable".into()));
        }
    }
}
