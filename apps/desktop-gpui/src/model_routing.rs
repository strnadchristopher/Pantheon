//! Composer model routing: picker rows, favorites, effort levels and the
//! subscription Auto choice. Pure functions over the gateway's `model.options`
//! catalog and `fork.subscriptions` readings, so they are tested without a window.
use crate::{
    landing::model_label,
    model_catalog::{Headroom, ModelCatalog, QuotaAccount},
    wire::Effort,
};

/// Claude subscription seats, in the backend's preference order
/// (`hermes_cli/fork_subscriptions.py` `CLAUDE_SEATS`). Only these share a
/// model row; other providers keep their own rows and never stand in for a seat.
pub const CLAUDE_SEATS: [&str; 3] = ["claude-max", "claude-1", "claude-2"];

/// What the model picker's Auto row does, in the backend's own terms
/// (`auto_pick`): one short sentence for its tooltip.
pub const AUTO_MODEL_HINT: &str = "Prefers Claude Max, then other Claude plans, then ChatGPT.";

/// The subscription dropdown's Auto choice.
pub const AUTO_SUBSCRIPTION_HINT: &str = "Uses the subscription with the most quota left.";

pub fn is_seat(provider: &str) -> bool {
    CLAUDE_SEATS.contains(&provider)
}

/// A login already paid for. Any other can cost money per message.
pub fn is_subscription(provider: &str) -> bool {
    is_seat(provider) || matches!(provider, "fork-openai" | "openai-codex")
}

/// Picker section order: provider families, never individual subscriptions.
const GROUP_ORDER: [&str; 3] = ["Claude", "ChatGPT", "Local Inference"];

/// The picker section a provider's rows belong to: its family (Claude,
/// ChatGPT, Local Inference), not which subscription seat serves it.
pub fn provider_group(slug: &str, name: &str) -> String {
    match slug {
        _ if is_seat(slug) => "Claude",
        "fork-openai" | "openai-codex" => "ChatGPT",
        "fork-switchboard" => "Local Inference",
        _ => name,
    }
    .to_owned()
}

fn group_rank(group: &str) -> usize {
    GROUP_ORDER
        .iter()
        .position(|g| *g == group)
        .unwrap_or(GROUP_ORDER.len())
}

/// One picker row. Claude seats that offer the same model id share a row.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct ModelRow {
    pub model: String,
    pub label: String,
    /// Group heading: the provider's name, or "Claude" for the shared seat rows.
    pub group: String,
    /// Providers that can run this row, in preference order. Seats only when grouped.
    pub providers: Vec<String>,
    pub favorite: bool,
}

impl ModelRow {
    /// The persisted favorite key: the model id for shared seat rows, so a
    /// star survives a seat appearing or disappearing; `provider:model` otherwise.
    pub fn favorite_key(&self) -> String {
        favorite_key(&self.model, &self.providers[0])
    }
}

pub fn favorite_key(model: &str, provider: &str) -> String {
    if is_seat(provider) {
        model.to_owned()
    } else {
        format!("{provider}:{model}")
    }
}

fn offers(provider: &crate::model_catalog::ModelProvider, model: &str) -> bool {
    provider.models.iter().any(|m| m == model)
        && !provider
            .unavailable_models
            .as_ref()
            .is_some_and(|models| models.iter().any(|m| m == model))
}

/// A runtime may expose the shared Claude transport instead of the seat.
/// An explicit different provider or model never authorizes a held send.
pub fn seat_matches(
    choice: &crate::model_catalog::ModelChoice,
    model: Option<&str>,
    provider: Option<&str>,
) -> bool {
    !is_seat(&choice.provider)
        || (model.is_none_or(|m| m == choice.model)
            && provider.is_none_or(|p| {
                p == choice.provider || p == "claude-subscription-directsdk-experimental"
            }))
}

/// The seat the gateway committed in place of a picked one. The gateway never runs a
/// model on a seat whose plan refuses it, so a pick of (model, seat) may come back on
/// another seat with the same model: that is the pick, moved, not a different route.
pub fn seat_moved(
    choice: &crate::model_catalog::ModelChoice,
    model: Option<&str>,
    provider: Option<&str>,
) -> Option<String> {
    let provider = provider?;
    (is_seat(&choice.provider)
        && is_seat(provider)
        && provider != choice.provider
        && model.is_none_or(|m| m == choice.model))
    .then(|| provider.to_owned())
}

/// The one quiet line a seat move shows: `Switched to Claude Max for Claude Fable 5.2`.
pub fn seat_move_note(catalog: Option<&ModelCatalog>, seat: &str, model: &str) -> String {
    let name = catalog.map_or_else(|| seat.to_owned(), |c| seat_name(c, seat));
    format!("Switched to {name} for {}", model_label(model))
}

/// The Claude seats that offer `model` and do not mark it unavailable, in seat order.
pub fn eligible_seats(catalog: &ModelCatalog, model: &str) -> Vec<String> {
    CLAUDE_SEATS
        .iter()
        .filter(|seat| {
            catalog
                .providers
                .iter()
                .any(|provider| provider.slug == **seat && offers(provider, model))
        })
        .map(|seat| (*seat).to_owned())
        .collect()
}

/// Picker rows filtered by `query` (label, id or provider name), favorites
/// first in catalog order, then the rest in catalog order.
pub fn model_rows(catalog: &ModelCatalog, query: &str, favorites: &[String]) -> Vec<ModelRow> {
    let query = query.trim().to_lowercase();
    let mut rows: Vec<ModelRow> = Vec::new();
    for provider in &catalog.providers {
        let seat = is_seat(&provider.slug);
        for model in &provider.models {
            if provider.slug == "fork-auto" || !offers(provider, model) {
                continue;
            }
            if rows
                .iter()
                .any(|r| r.model == *model && r.providers.contains(&provider.slug))
            {
                continue;
            }
            if seat {
                if let Some(row) = rows
                    .iter_mut()
                    .find(|row| row.model == *model && is_seat(&row.providers[0]))
                {
                    row.providers.push(provider.slug.clone());
                    continue;
                }
            }
            rows.push(ModelRow {
                model: model.clone(),
                label: model_label(model),
                group: provider_group(&provider.slug, &provider.name),
                providers: vec![provider.slug.clone()],
                favorite: false,
            });
        }
    }
    // Filter after grouping, so a query naming one seat still finds the shared row.
    rows.retain(|row| {
        let mut terms = format!("{} {} {}", row.model, row.label, row.group);
        for slug in &row.providers {
            terms.push_str(&format!(" {slug} {}", seat_name(catalog, slug)));
        }
        let terms = terms.to_lowercase();
        query.split_whitespace().all(|part| terms.contains(part))
    });
    for row in &mut rows {
        row.providers
            .sort_by_key(|slug| CLAUDE_SEATS.iter().position(|seat| seat == slug));
        row.favorite = favorites.contains(&row.favorite_key());
    }
    // Favorites first, then each block grouped by provider family; the stable
    // sort keeps catalog order inside a group.
    rows.sort_by_key(|row| (!row.favorite, group_rank(&row.group)));
    rows
}

/// Adds or removes a favorite, keeping the stored order stable.
pub fn toggle_favorite(favorites: &mut Vec<String>, key: String) {
    if let Some(index) = favorites.iter().position(|f| *f == key) {
        favorites.remove(index);
    } else {
        favorites.push(key);
    }
}

/// The effort levels the catalog advertises for `model` on `provider`. When
/// that provider is not in the catalog (an applied session reports its runtime
/// provider), the matching listings must agree. `None` means the catalog
/// says nothing, so the composer shows no levels rather than inventing some.
pub fn reasoning_efforts(
    catalog: &ModelCatalog,
    model: &str,
    provider: Option<&str>,
) -> Option<Vec<Effort>> {
    let offered = |p: &&crate::model_catalog::ModelProvider| offers(p, model);
    let exact = catalog
        .providers
        .iter()
        .find(|p| Some(p.slug.as_str()) == provider);
    let levels = |p: &crate::model_catalog::ModelProvider| {
        p.capabilities.get(model).map(|caps| {
            if caps.reasoning {
                caps.reasoning_efforts.clone()
            } else {
                Vec::new()
            }
        })
    };
    if let Some(p) = exact {
        return offers(p, model).then(|| levels(p)).flatten();
    }
    if provider.is_some_and(is_seat) {
        return None;
    }
    // A runtime provider can differ from its catalog slug. Only infer
    // unambiguous capabilities, never borrow an unrelated provider's rail.
    let mut candidates = catalog
        .providers
        .iter()
        .filter(offered)
        .filter(|p| match provider {
            Some("openai-codex") => p.slug == "fork-openai",
            Some("claude-subscription-directsdk-experimental") => is_seat(&p.slug),
            _ => true,
        })
        .map(levels);
    let first = candidates.next()??;
    candidates
        .all(|other| other.as_ref() == Some(&first))
        .then_some(first)
}

/// The subscription Auto choice among `seats` (already filtered to the model).
///
/// The seat with the most fresh headroom wins; ties go to `current`, then to
/// seat order. Exhausted, stale and unread seats are passed over while any
/// fresh seat has room. With no fresh reading the current seat stays (if it is
/// still eligible and not known spent), so a missing reading never moves a chat.
/// Only seats are candidates: Auto never routes to a differently billed provider.
pub fn pick_seat(
    seats: &[String],
    accounts: &[QuotaAccount],
    current: Option<&str>,
) -> Option<String> {
    let headroom = |seat: &str| {
        accounts
            .iter()
            .find(|account| account.id == seat)
            .map_or(Headroom::Unknown, QuotaAccount::headroom)
    };
    let mut best = None;
    let mut score = 0.;
    for seat in seats {
        if let Headroom::Fresh(pct) = headroom(seat)
            && (pct > score || (pct == score && Some(seat.as_str()) == current))
        {
            best = Some(seat.clone());
            score = pct;
        }
    }
    if best.is_some() {
        return best;
    }
    let current = current.filter(|seat| seats.iter().any(|s| s == seat));
    if let Some(seat) = current.filter(|seat| headroom(seat) != Headroom::Exhausted) {
        return Some(seat.to_owned());
    }
    seats
        .iter()
        .find(|seat| headroom(seat) != Headroom::Exhausted)
        .or_else(|| current.and_then(|c| seats.iter().find(|s| *s == c)))
        .or_else(|| seats.first())
        .cloned()
}

/// A seat's display name for the subscription dropdown, from the catalog.
pub fn seat_name(catalog: &ModelCatalog, slug: &str) -> String {
    catalog
        .providers
        .iter()
        .find(|p| p.slug == slug)
        .map_or_else(|| slug.to_owned(), |p| p.name.clone())
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::model_catalog::ModelCatalog;
    use serde_json::json;

    fn catalog() -> ModelCatalog {
        serde_json::from_value(json!({
            "providers": [
                {"slug": "claude-max", "name": "Claude Max", "models": ["claude-opus-5-5", "claude-sonnet-5-5"],
                 "capabilities": {"claude-opus-5-5": {"reasoning": true, "reasoning_efforts": ["low", "medium", "high", "max"]}}},
                {"slug": "claude-1", "name": "Claude 1", "models": ["claude-opus-5-5", "claude-haiku-5-5"],
                 "unavailable_models": null,
                 "capabilities": {"claude-opus-5-5": {"reasoning": true, "reasoning_efforts": ["low", "medium", "high", "max"]}}},
                {"slug": "claude-2", "name": "Claude 2", "models": ["claude-opus-5-5", "claude-sonnet-5-5"],
                 "unavailable_models": ["claude-opus-5-5"]},
                {"slug": "fork-openai", "name": "OpenAI", "models": ["claude-opus-5-5", "gpt-6.2-sol"],
                 "unavailable_models": null,
                 "capabilities": {"gpt-6.2-sol": {"reasoning": true, "reasoning_efforts": ["low", "high"]},
                                  "claude-opus-5-5": {"reasoning": false}}},
            ]
        }))
        .unwrap()
    }

    fn account(id: &str, five: (&str, Option<f64>), week: (&str, Option<f64>)) -> QuotaAccount {
        serde_json::from_value(json!({
            "id": id, "label": "Claude",
            "five_hour": {"status": five.0, "remaining_pct": five.1},
            "weekly": {"status": week.0, "remaining_pct": week.1},
        }))
        .unwrap()
    }

    fn seats(list: &[&str]) -> Vec<String> {
        list.iter().map(|s| (*s).to_owned()).collect()
    }

    #[test]
    fn seat_rows_group_by_model_id_but_other_providers_stay_separate() {
        let rows = model_rows(&catalog(), "", &[]);
        let opus: Vec<_> = rows
            .iter()
            .filter(|r| r.model == "claude-opus-5-5")
            .collect();
        assert_eq!(
            opus.len(),
            2,
            "one Claude row and one unrelated provider row"
        );
        assert_eq!(opus[0].group, "Claude");
        // claude-2 marks Opus unavailable, so it is not a candidate.
        assert_eq!(opus[0].providers, seats(&["claude-max", "claude-1"]));
        assert_eq!(opus[1].providers, seats(&["fork-openai"]));
        let haiku = rows.iter().find(|r| r.model == "claude-haiku-5-5").unwrap();
        assert_eq!(
            haiku.providers,
            seats(&["claude-1"]),
            "a singleton seat row"
        );
    }

    #[test]
    fn rows_group_by_provider_family_inside_favorites_and_the_rest() {
        let favorites = vec![
            "fork-openai:gpt-6.2-sol".to_owned(),
            "claude-haiku-5-5".to_owned(),
        ];
        let rows = model_rows(&catalog(), "", &favorites);
        let shape: Vec<_> = rows
            .iter()
            .map(|r| (r.favorite, r.group.as_str(), r.model.as_str()))
            .collect();
        assert_eq!(
            shape,
            vec![
                (true, "Claude", "claude-haiku-5-5"),
                (true, "ChatGPT", "gpt-6.2-sol"),
                (false, "Claude", "claude-opus-5-5"),
                (false, "Claude", "claude-sonnet-5-5"),
                (false, "ChatGPT", "claude-opus-5-5"),
            ]
        );
        assert!(!model_rows(&catalog(), "chatgpt", &[]).is_empty());
    }

    #[test]
    fn eligible_seats_skip_restricted_and_missing_models() {
        assert_eq!(
            eligible_seats(&catalog(), "claude-opus-5-5"),
            seats(&["claude-max", "claude-1"])
        );
        assert_eq!(
            eligible_seats(&catalog(), "claude-sonnet-5-5"),
            seats(&["claude-max", "claude-2"])
        );
        assert!(eligible_seats(&catalog(), "gone-model").is_empty());
        assert!(eligible_seats(&catalog(), "gpt-6.2-sol").is_empty());
    }

    #[test]
    fn favorites_come_first_and_persist_by_stable_key() {
        let mut favorites = Vec::new();
        toggle_favorite(&mut favorites, "fork-openai:gpt-6.2-sol".into());
        toggle_favorite(&mut favorites, "claude-haiku-5-5".into());
        let rows = model_rows(&catalog(), "", &favorites);
        assert!(rows[0].favorite && rows[1].favorite && !rows[2].favorite);
        // Favorites keep catalog order among themselves.
        assert_eq!(rows[0].model, "claude-haiku-5-5");
        assert_eq!(rows[1].model, "gpt-6.2-sol");
        toggle_favorite(&mut favorites, "claude-haiku-5-5".into());
        assert_eq!(favorites, vec!["fork-openai:gpt-6.2-sol".to_owned()]);
    }

    #[test]
    fn search_matches_label_id_and_provider() {
        assert_eq!(model_rows(&catalog(), "sol", &[]).len(), 1);
        assert!(
            model_rows(&catalog(), "OPUS 5.5", &[])
                .iter()
                .all(|r| r.model == "claude-opus-5-5")
        );
        assert_eq!(model_rows(&catalog(), "openai", &[]).len(), 2);
        assert!(model_rows(&catalog(), "nothing-like-this", &[]).is_empty());
    }

    #[test]
    fn efforts_come_from_the_catalog_for_the_right_provider() {
        let c = catalog();
        let all = Some(vec![Effort::Low, Effort::Medium, Effort::High, Effort::Max]);
        assert_eq!(
            reasoning_efforts(&c, "claude-opus-5-5", Some("claude-1")),
            all
        );
        // The same id on an unrelated provider has its own (absent) reasoning.
        assert_eq!(
            reasoning_efforts(&c, "claude-opus-5-5", Some("fork-openai")),
            Some(vec![])
        );
        // Runtime OpenAI resolves through the matching subscription catalog row.
        assert_eq!(
            reasoning_efforts(&c, "gpt-6.2-sol", Some("openai-codex")),
            Some(vec![Effort::Low, Effort::High])
        );
        // Auto / unknown models: nothing is invented.
        assert_eq!(reasoning_efforts(&c, "Auto", None), None);
        assert_eq!(
            reasoning_efforts(&c, "claude-sonnet-5-5", Some("claude-max")),
            None
        );
    }

    #[test]
    fn auto_picks_the_seat_with_the_most_fresh_headroom_by_account_id() {
        let accounts = [
            account("claude-max", ("known", Some(20.)), ("known", Some(90.))),
            account("claude-1", ("known", Some(70.)), ("known", Some(40.))),
            account("claude-2", ("known", Some(95.)), ("known", Some(10.))),
        ];
        let all = seats(&CLAUDE_SEATS);
        // Min across windows: max 20, claude-1 40, claude-2 10.
        assert_eq!(
            pick_seat(&all, &accounts, Some("claude-max")).as_deref(),
            Some("claude-1")
        );
    }

    #[test]
    fn stale_unknown_and_exhausted_seats_lose_to_any_fresh_seat() {
        let accounts = [
            account("claude-max", ("stale", Some(99.)), ("stale", Some(99.))),
            account("claude-1", ("known", Some(0.)), ("known", Some(99.))),
            account("claude-2", ("known", Some(12.)), ("unsupported", None)),
        ];
        assert_eq!(
            pick_seat(&seats(&CLAUDE_SEATS), &accounts, Some("claude-max")).as_deref(),
            Some("claude-2")
        );
    }

    #[test]
    fn ties_prefer_the_current_seat_then_seat_order() {
        let accounts = [
            account("claude-max", ("known", Some(50.2)), ("unsupported", None)),
            account("claude-1", ("known", Some(50.2)), ("unsupported", None)),
        ];
        let two = seats(&["claude-max", "claude-1"]);
        assert_eq!(
            pick_seat(&two, &accounts, Some("claude-1")).as_deref(),
            Some("claude-1")
        );
        assert_eq!(
            pick_seat(&two, &accounts, None).as_deref(),
            Some("claude-max")
        );
    }

    #[test]
    fn without_fresh_readings_the_current_eligible_seat_stays() {
        let unread = [account("claude-max", ("unknown", None), ("unknown", None))];
        let two = seats(&["claude-max", "claude-1"]);
        assert_eq!(
            pick_seat(&two, &unread, Some("claude-1")).as_deref(),
            Some("claude-1")
        );
        assert_eq!(pick_seat(&two, &[], None).as_deref(), Some("claude-max"));
        // A current seat that is no longer eligible is not kept.
        assert_eq!(
            pick_seat(&two, &[], Some("claude-2")).as_deref(),
            Some("claude-max")
        );
        // A known-spent current seat moves to an unread one instead.
        let spent = [account(
            "claude-1",
            ("known", Some(0.)),
            ("known", Some(50.)),
        )];
        assert_eq!(
            pick_seat(&two, &spent, Some("claude-1")).as_deref(),
            Some("claude-max")
        );
        // Everything spent: stay put rather than leave the subscription.
        let both = [
            account("claude-max", ("known", Some(0.)), ("known", Some(5.))),
            account("claude-1", ("known", Some(3.)), ("known", Some(0.))),
        ];
        assert_eq!(
            pick_seat(&two, &both, Some("claude-1")).as_deref(),
            Some("claude-1")
        );
        assert_eq!(pick_seat(&[], &both, Some("claude-1")), None);
    }

    #[test]
    fn precise_headroom_and_capability_boundaries() {
        let readings = [
            account("claude-max", ("known", Some(49.8)), ("unsupported", None)),
            account("claude-1", ("known", Some(50.2)), ("unsupported", None)),
        ];
        assert_eq!(
            pick_seat(&seats(&CLAUDE_SEATS), &readings, Some("claude-max")).as_deref(),
            Some("claude-1")
        );
        let c:ModelCatalog=serde_json::from_value(json!({"providers":[
            {"slug":"claude-1","name":"Claude 1","models":["shared","shared","other"],
            "capabilities":{"shared":{"reasoning_efforts":["auto","high","high","future"]},
                "other":{"reasoning_efforts":null}}},
            {"slug":"other","name":"Other","models":["shared"],"capabilities":{"shared":{"reasoning_efforts":["medium"]}}}
        ]})).unwrap();
        assert_eq!(model_rows(&c, "shared claude-1", &[]).len(), 1);
        assert_eq!(
            reasoning_efforts(&c, "shared", Some("claude-1")),
            Some(vec![Effort::Auto, Effort::High])
        );
        assert_eq!(reasoning_efforts(&c, "shared", Some("claude-max")), None);
        assert_eq!(reasoning_efforts(&c, "shared", None), None);
        assert_eq!(
            reasoning_efforts(&c, "other", Some("claude-1")),
            Some(vec![
                Effort::Minimal,
                Effort::Low,
                Effort::Medium,
                Effort::High,
                Effort::Xhigh,
                Effort::Max
            ])
        );
        let decode =
            |v| serde_json::from_value::<crate::model_catalog::ModelCapabilities>(v).unwrap();
        assert!(
            decode(json!({"reasoning":true, "reasoning_efforts":[]}))
                .reasoning_efforts
                .is_empty()
        );
        assert!(
            decode(json!({"reasoning":true}))
                .reasoning_efforts
                .contains(&Effort::High)
        );
    }

    #[test]
    fn refuse_a_different_concrete_route() {
        let choice = crate::model_catalog::ModelChoice {
            provider: "claude-max".into(),
            model: "opus".into(),
        };
        assert!(seat_matches(&choice, Some("opus"), Some("claude-max")));
        assert!(!seat_matches(&choice, Some("opus"), Some("claude-2")));
        assert!(!seat_matches(&choice, Some("opus"), Some("unrelated")));
        assert!(!seat_matches(&choice, Some("other"), Some("claude-max")));
    }

    #[test]
    fn a_seat_the_gateway_moved_is_the_same_pick() {
        let choice = crate::model_catalog::ModelChoice {
            provider: "claude-2".into(),
            model: "claude-fable-5-2".into(),
        };
        assert_eq!(
            seat_moved(&choice, Some("claude-fable-5-2"), Some("claude-max")).as_deref(),
            Some("claude-max")
        );
        assert_eq!(
            seat_moved(&choice, Some("claude-fable-5-2"), Some("claude-2")),
            None
        );
        assert_eq!(
            seat_moved(&choice, Some("claude-opus-5-5"), Some("claude-max")),
            None
        );
        assert_eq!(
            seat_moved(&choice, Some("claude-fable-5-2"), Some("fork-openai")),
            None
        );
        assert_eq!(
            seat_move_note(Some(&catalog()), "claude-max", "claude-fable-5-2[1m]"),
            "Switched to Claude Max for Claude Fable 5.2 1M"
        );
    }

    #[test]
    fn labels_never_route() {
        // Same label everywhere; only the id decides.
        let accounts = [account(
            "not-a-seat",
            ("known", Some(99.)),
            ("known", Some(99.)),
        )];
        let two = seats(&["claude-max", "claude-1"]);
        assert_eq!(
            pick_seat(&two, &accounts, Some("claude-1")).as_deref(),
            Some("claude-1")
        );
    }
}
