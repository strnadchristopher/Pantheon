//! Settings → Voice: which account each subscription-capable live engine bills.
//!
//! GPT-Live and Grok can run on the user's ChatGPT or SuperGrok plan or on a metered API key, and
//! GPT-Live also on the user's Nous credits (upstream #169675). `voice.<engine>.auth` picks: the
//! plan first (the default: plan, then key, then Nous credits), the plan only, the key only, or
//! (GPT-Live) the Nous credits only. A call never switches accounts on its own: the voice consent
//! panel names the account the next call uses, and the gateway bills exactly that one.
use super::{Operation, Workspace};
use crate::{
    probe,
    shell_widgets::{section, segmented},
    theme::Palette,
    ui::{column, muted, row},
};
use gpui::{prelude::*, *};
use hermes_desktop_gpui::{
    gateway::Reply,
    voice::Billing,
    wire::{EngineAccess, LiveAccess, ReadLiveAccess, SetLiveAuth},
};

pub(crate) const VOICE_TAB: usize = 4;
pub(super) const CAPABILITY: &str = "native-live-voice-accounts-v1";

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum Engine {
    Gpt,
    Grok,
}

impl Engine {
    const ALL: [Self; 2] = [Self::Gpt, Self::Grok];

    fn wire(self) -> &'static str {
        match self {
            Self::Gpt => "gpt-live",
            Self::Grok => "grok-live",
        }
    }

    fn key(self) -> &'static str {
        match self {
            Self::Gpt => "voice.gpt_live.auth",
            Self::Grok => "voice.grok_live.auth",
        }
    }

    fn name(self) -> &'static str {
        match self {
            Self::Gpt => "GPT-Live",
            Self::Grok => "Grok",
        }
    }

    fn plan(self) -> &'static str {
        match self {
            Self::Gpt => "ChatGPT",
            Self::Grok => "SuperGrok",
        }
    }

    fn vendor(self) -> &'static str {
        match self {
            Self::Gpt => "OpenAI",
            Self::Grok => "xAI",
        }
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum Choice {
    PlanFirst,
    PlanOnly,
    ApiKey,
    /// GPT-Live only: the Nous credits through the Nous tool gateway.
    Nous,
}

impl Choice {
    const ALL: [(Self, &'static str); 4] = [
        (Self::PlanFirst, "Plan first"),
        (Self::PlanOnly, "Plan only"),
        (Self::ApiKey, "API key"),
        (Self::Nous, "Nous credits"),
    ];

    /// The choices `engine`'s row offers: Nous credits only where the gateway reports a Nous route.
    fn offered(nous: bool) -> &'static [(Self, &'static str)] {
        if nous { &Self::ALL } else { &Self::ALL[..3] }
    }

    fn wire(self) -> &'static str {
        match self {
            Self::PlanFirst => "auto",
            Self::PlanOnly => "subscription",
            Self::ApiKey => "api_key",
            Self::Nous => "nous",
        }
    }

    fn parse(auth: &str) -> Self {
        match auth {
            "subscription" => Self::PlanOnly,
            "api_key" => Self::ApiKey,
            "nous" => Self::Nous,
            _ => Self::PlanFirst,
        }
    }
}

#[derive(Clone, Copy)]
pub(crate) enum Action {
    Read,
    Set(Engine, Choice),
}

#[derive(Default)]
pub(super) struct State {
    access: Option<LiveAccess>,
    pending: bool,
    error: Option<String>,
}

impl State {
    /// What the next native call on `engine` bills, when the gateway said.
    pub(super) fn next(&self, engine: &str) -> Option<Billing> {
        Billing::parse(self.access.as_ref()?.engines.get(engine)?.next.as_deref())
    }
}

impl Workspace {
    pub(crate) fn request_voice_access(&mut self, action: Action, cx: &mut Context<Self>) {
        if self.voice_access.pending || !self.voice_accounts_supported() {
            return;
        }
        self.voice_access.error = None;
        let operation = Operation::VoiceAccess(action);
        self.voice_access.pending = match action {
            Action::Read => self.call(
                operation,
                ReadLiveAccess {
                    key: "voice.live_access",
                },
                cx,
            ),
            Action::Set(engine, choice) => {
                // Show the choice at once; a refusal puts the gateway's value back.
                if let Some(access) = &mut self.voice_access.access {
                    access.engines.entry(engine.wire().into()).or_default().auth =
                        choice.wire().into();
                }
                self.call(
                    operation,
                    SetLiveAuth {
                        key: engine.key(),
                        value: choice.wire(),
                    },
                    cx,
                )
            }
        };
        if !self.voice_access.pending {
            self.voice_access.error = Some("Could not reach the gateway".into());
        }
        cx.notify();
    }

    pub(super) fn finish_voice_access(
        &mut self,
        action: Action,
        reply: Reply,
        cx: &mut Context<Self>,
    ) {
        self.voice_access.pending = false;
        match action {
            Action::Read => match reply.decode::<ReadLiveAccess>() {
                Ok(access) => {
                    self.voice_access.access = Some(access);
                    self.voice_access_loaded();
                }
                Err(error) => self.voice_access.error = Some(error),
            },
            Action::Set(..) => {
                if let Err(error) = reply.decode::<SetLiveAuth>() {
                    self.voice_access.error = Some(error);
                }
                // Which credential the next call uses follows the new choice.
                self.request_voice_access(Action::Read, cx);
            }
        }
        cx.notify();
    }

    pub(super) fn voice_accounts_supported(&self) -> bool {
        self.runtime.as_ref().is_some_and(|runtime| {
            runtime
                .capabilities
                .iter()
                .any(|advertised| advertised == CAPABILITY)
        })
    }

    pub(crate) fn live_voice_account_rows(
        &self,
        palette: Palette,
        cx: &mut Context<Self>,
    ) -> Vec<AnyElement> {
        let mut rows = vec![
            section("Live voice accounts", palette).into_any_element(),
            muted(
                "GPT-Live and Grok can run on your ChatGPT or SuperGrok plan instead of a metered API key, and GPT-Live on your Nous credits. Before a call starts, voice names the account it uses, and a call never switches accounts on its own.",
                palette,
            )
            .px(px(10.))
            .pb(px(6.))
            .text_size(crate::theme::scaled(12.))
            .into_any_element(),
        ];
        if !self.voice_accounts_supported() {
            rows.push(
                muted("This gateway does not report live voice accounts.", palette)
                    .px(px(10.))
                    .text_size(crate::theme::scaled(12.))
                    .into_any_element(),
            );
            return rows;
        }
        let state = &self.voice_access;
        for engine in Engine::ALL {
            let access = state
                .access
                .as_ref()
                .and_then(|access| access.engines.get(engine.wire()));
            rows.push(self.voice_engine_row(engine, access, palette, cx));
        }
        rows.push(
            muted(
                "Gemini and ElevenLabs always use the profile’s API key: no plan covers their live voice.",
                palette,
            )
            .px(px(10.))
            .pt(px(10.))
            .text_size(crate::theme::scaled(12.))
            .into_any_element(),
        );
        if let Some(error) = state.error.clone() {
            rows.push(
                muted(error, palette)
                    .px(px(10.))
                    .text_size(crate::theme::scaled(12.))
                    .into_any_element(),
            );
        }
        rows
    }

    fn voice_engine_row(
        &self,
        engine: Engine,
        access: Option<&EngineAccess>,
        palette: Palette,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let id = match engine {
            Engine::Gpt => "voice-auth-gpt",
            Engine::Grok => "voice-auth-grok",
        };
        let selected = Choice::parse(access.map_or("auto", |access| access.auth.as_str()));
        let choices =
            Choice::offered(access.is_some_and(|access| access.credentials.nous.is_some()));
        let (credentials, next) = access.map_or_else(
            || ("Checking…".to_owned(), String::new()),
            |access| status_lines(engine, access),
        );
        let this = cx.entity().downgrade();
        row()
            .relative()
            .items_center()
            .justify_between()
            .gap(px(12.))
            .px(px(10.))
            .py(px(6.))
            .children(probe::region(&self.probe, format!("{id}-row"), None))
            .child(
                column()
                    .flex_1()
                    .min_w_0()
                    .gap(px(2.))
                    .child(
                        div()
                            .text_size(crate::theme::scaled(13.))
                            .child(engine.name()),
                    )
                    .child(muted(credentials, palette).text_size(crate::theme::scaled(12.)))
                    .when(!next.is_empty(), |column| {
                        column.child(muted(next, palette).text_size(crate::theme::scaled(12.)))
                    }),
            )
            .child(
                div()
                    .flex_none()
                    .w(px(84. * choices.len() as f32))
                    .child(segmented(
                        id,
                        choices,
                        selected,
                        palette,
                        |label| {
                            probe::region(
                                &self.probe,
                                format!("{id}-{}", label.to_lowercase().replace(' ', "-")),
                                None,
                            )
                        },
                        move |choice, _, cx| {
                            let _ = this.update(cx, |app, cx| {
                                app.request_voice_access(Action::Set(engine, choice), cx)
                            });
                        },
                    )),
            )
            .into_any_element()
    }
}

/// ("ChatGPT signed in · OpenAI key added", "Next call: ChatGPT plan")
fn status_lines(engine: Engine, access: &EngineAccess) -> (String, String) {
    let plan = if access.credentials.subscription {
        format!("{} signed in", engine.plan())
    } else {
        format!("{} not signed in", engine.plan())
    };
    let key = if access.credentials.api_key {
        format!("{} key added", engine.vendor())
    } else {
        format!("no {} key", engine.vendor())
    };
    let next = match access.next.as_deref() {
        Some("subscription") => format!("Next call: {} plan", engine.plan()),
        Some("api_key") => format!("Next call: {} API key", engine.vendor()),
        Some("nous") => "Next call: Nous credits".to_owned(),
        _ => "No call can start with this choice".to_owned(),
    };
    let nous = match access.credentials.nous {
        Some(true) => " · Nous signed in",
        Some(false) => " · Nous not signed in",
        None => "",
    };
    (format!("{plan} · {key}{nous}"), next)
}

#[cfg(test)]
mod tests {
    use super::{Billing, Choice, Engine, EngineAccess, LiveAccess, State, status_lines};

    fn access(auth: &str, subscription: bool, api_key: bool, next: Option<&str>) -> EngineAccess {
        serde_json::from_value(serde_json::json!({
            "auth": auth, "credentials": {"subscription": subscription, "api_key": api_key}, "next": next,
        }))
        .unwrap()
    }

    #[test]
    fn the_status_names_each_credential_and_the_account_the_next_call_bills() {
        let lines = |engine, access| {
            let (credentials, next) = status_lines(engine, &access);
            format!("{credentials} | {next}")
        };
        assert_eq!(
            lines(
                Engine::Gpt,
                access("auto", true, true, Some("subscription"))
            ),
            "ChatGPT signed in · OpenAI key added | Next call: ChatGPT plan"
        );
        assert_eq!(
            lines(Engine::Grok, access("subscription", false, true, None)),
            "SuperGrok not signed in · xAI key added | No call can start with this choice"
        );
        assert_eq!(Choice::parse("auto"), Choice::PlanFirst);
        assert_eq!(Choice::parse(""), Choice::PlanFirst);
        assert_eq!(Choice::parse("api_key").wire(), "api_key");
        let mut state = State::default();
        assert_eq!(state.next("grok-live"), None);
        state.access = Some(LiveAccess {
            engines: [(
                "grok-live".into(),
                access("auto", true, true, Some("subscription")),
            )]
            .into(),
        });
        assert_eq!(state.next("grok-live"), Some(Billing::Subscription));
    }

    #[test]
    fn gpt_live_offers_nous_credits_where_the_gateway_reports_a_nous_route() {
        // Upstream #169675: a Nous sign-in alone makes GPT-Live ready, on the Nous credits.
        let nous: EngineAccess = serde_json::from_value(serde_json::json!({
            "auth": "auto",
            "credentials": {"subscription": false, "api_key": false, "nous": true},
            "next": "nous",
        }))
        .unwrap();
        let (credentials, next) = status_lines(Engine::Gpt, &nous);
        assert_eq!(
            credentials,
            "ChatGPT not signed in · no OpenAI key · Nous signed in"
        );
        assert_eq!(next, "Next call: Nous credits");
        assert_eq!(Choice::offered(true).len(), 4);
        assert_eq!(Choice::offered(false).len(), 3);
        assert_eq!(Choice::parse("nous"), Choice::Nous);
        assert_eq!(Choice::Nous.wire(), "nous");
        // A gateway without a Nous route reports no Nous field: the row reads as before.
        let (credentials, _) = status_lines(Engine::Grok, &access("auto", true, false, None));
        assert!(!credentials.contains("Nous"));
        let mut state = State::default();
        state.access = Some(LiveAccess {
            engines: [("gpt-live".into(), nous)].into(),
        });
        assert_eq!(state.next("gpt-live"), Some(Billing::Nous));
    }
}
