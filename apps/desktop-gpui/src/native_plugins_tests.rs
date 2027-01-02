use super::*;
use serde_json::json;
fn scope() -> Scope {
    Scope {
        connection: "fixture".into(),
        profile: "/fixture/home".into(),
        epoch: 1,
    }
}
fn host() -> Host {
    let mut h = Host::default();
    h.bind(scope(), "local".into());
    h.inventory(serde_json::from_value(json!({"plugins":registry().iter().map(|p|json!({"name":p.id(),"status":"enabled"})).collect::<Vec<_>>()})).unwrap());
    h
}
#[test]
fn inventory_is_authority_and_missing_disabled_plugins_have_no_contributions() {
    let mut h = host();
    assert!(
        h.contributions(Area::Directive)
            .iter()
            .any(|(id, c)| *id == "hermes-genui" && c.id == "blocks")
    );
    h.inventory(Inventory::default());
    assert!(h.contributions(Area::Directive).is_empty());
    assert!(h.handle("quota").is_err());
}
#[test]
fn rpc_refuses_encoded_scope_escapes_and_foreign_cli() {
    let h = host();
    let rpc = h.handle("hermes-genui").unwrap();
    for p in [
        "//evil",
        "/../config",
        "/%2e%2e/config",
        "/%2Fconfig",
        "/%252e%252e",
        "/a\\b",
        "/a#frag",
        "/a?profile=foreign",
        "/a?%70rofile=foreign",
        "/%xx",
    ] {
        assert!(rpc.get::<Value>(p).is_err(), "{p}");
    }
    assert!(rpc.quota::<Value>(false).is_err());
    assert!(rpc.get::<Value>("/blocks/7f3a09bc").is_ok());
}
#[test]
fn old_scope_and_disabled_request_cannot_commit() {
    let mut h = host();
    let key = ViewKey::new("quota", "page", "", None);
    h.open(key.clone()).unwrap();
    let request = h
        .handle("quota")
        .unwrap()
        .quota::<Value>(false)
        .unwrap()
        .erase();
    assert!(h.admits(&request));
    let mut next = scope();
    next.epoch += 1;
    h.bind(next, "local".into());
    assert!(!h.admits(&request));
    h.finish(&key, &scope(), "data", Ok(json!({"providers":{}})));
    assert!(h.views[&key].view.data.is_null());
}
#[test]
fn every_catalog_block_has_a_native_tree() {
    let h = host();
    let p = h.plugin("hermes-genui").unwrap();
    let data: Value =
        serde_json::from_str(include_str!("../tests/fixtures/genui/all-blocks.json")).unwrap();
    let blocks = data["blocks"].as_array().unwrap();
    let types = hermes_native_genui::PUBLIC_TYPES
        .iter()
        .chain(hermes_native_genui::PAGE_TYPES);
    for t in types {
        let b = blocks
            .iter()
            .find(|b| b["type"] == *t)
            .unwrap_or_else(|| panic!("Missing {t}"));
        let node = p.render(&View {
            data: json!({"blocks":[b]}),
            ..View::default()
        });
        let expected = match *t {
            "chart" => "Revenue vs profit",
            "kpis" => "72275",
            "timeline" => "Fushimi Inari",
            "images" => "Fushimi Inari",
            "table" => "Pixel 10a",
            "callout" => "Pixel for photos",
            "source" => "Screener",
            "list" => "Third Wave",
            "progress" => "32000",
            "streak" => "Mon",
            "heatmap" => "JPM",
            "flip" => "Most golds?",
            "actions" => "Analyze",
            "tiles" => "Arashiyama",
            "checklist" => "Jacket",
            "calendar" => "Standup",
            "upnext" => "Emma's birthday",
            "weather" => "Pune",
            "calculator" => "34712.93",
            "simulate" => "1744940",
            "form" => "Weekend",
            "app" => "Each pays: $33.98",
            "drawing" => "Your phone sends",
            "mockup" => "A chat with a call bar",
            "draft" => "Email to Sam",
            "flow" => "Tokens",
            "steps" => "Into",
            "layers" => "Routes packets",
            "row" => "18400",
            "section" => "Getting there",
            "grid" => "7200",
            "columns" => "Revenue, $B",
            "tabs" => "45000",
            "include" => "7f3a09bc",
            "heading" => "Ooty",
            "text" => "Leaves at 7:10",
            "stat" => "12500",
            "badge" => "Open now",
            "link" => "Book on IRCTC",
            "button" => "Plan day 2",
            "bar" => "62",
            "briefing" => "2 need you",
            "tracker" => "Fixture task",
            "prepared" => "Park walk",
            "divider" | "image" => "",
            _ => panic!("Missing render contract for {t}"),
        };
        assert!(
            node.walk().any(|n| n.text.contains(expected)),
            "{t} lost its fixture content: {expected}"
        );
        if *t == "divider" {
            assert!(node.walk().any(|n| n.kind == Kind::Divider));
        }
        if *t == "image" {
            assert!(node.walk().any(|n| matches!(n.kind, Kind::Image { .. })));
        }
        assert!(
            !node.walk().any(|n| n.text.starts_with("Unsupported block")),
            "{t}"
        );
    }
}
#[test]
fn checklist_saves_exact_positional_wire_state() {
    let mut h = host();
    let key = ViewKey::new("hermes-genui", "blocks", "7f3a09bc", Some("s1".into()));
    h.open(key.clone()).unwrap();
    h.finish(
        &key,
        &scope(),
        "data",
        Ok(json!({"blocks":[{"type":"checklist","items":["One","Two"]}]})),
    );
    h.finish(&key, &scope(), "saved", Ok(json!({"state":{"0":[1]}})));
    let node = h.render(&key);
    let tick = node
        .walk()
        .find(|n| n.kind == Kind::Check(false))
        .unwrap()
        .action
        .clone()
        .unwrap();
    let effects = h.act(&key, &tick).unwrap();
    assert!(matches!(&effects[0],Effect::Save{key,value} if key=="0"&&*value==json!([0,1])));
}
#[test]
fn structured_table_tick_sends_its_rows_and_aggregates() {
    let mut h = host();
    let key = ViewKey::new("hermes-genui", "blocks", "7f3a09bc", Some("s1".into()));
    h.open(key.clone()).unwrap();
    h.finish(&key,&scope(),"data",Ok(json!({"blocks":[{"type":"table","interactive":true,"columns":[{"id":"name","label":"Name"},{"id":"price","label":"Price","kind":"currency","unit":"$"}],"rows":[{"name":"A","price":2},{"name":"B","price":3}],"aggregates":[{"column":"price","op":"sum","label":"Total"}]}]})));
    assert!(h.render(&key).walk().any(|n| n.text == "Total: 5.00"));
    h.local(&key, "0/selected".into(), json!([1]));
    let effects = h
        .act(&key, &Action::new("table-send", json!({"path":"0"})))
        .unwrap();
    assert!(
        matches!(&effects[0],Effect::Send{text,force:true} if text.contains("Name: B")&&text.contains("Price: $3")&&!text.contains("Name: A"))
    );
}
#[test]
fn form_required_validation_edit_submit_and_sent_guard() {
    let mut h = host();
    let key = ViewKey::new("hermes-genui", "blocks", "7f3a09bc", Some("s1".into()));
    h.open(key.clone()).unwrap();
    h.finish(&key,&scope(),"data",Ok(json!({"blocks":[{"type":"form","id":"trip","fields":[{"id":"name","kind":"text","required":true}]}]})));
    let submit = Action::new("form-submit", json!({"path":"0"}));
    assert!(h.act(&key, &submit).is_err());
    let effects = h
        .act(
            &key,
            &Action::new(
                "form-field",
                json!({"path":"0","field":"name","value":"Asha"}),
            ),
        )
        .unwrap();
    for e in effects {
        if let Effect::Local { key: k, value } = e {
            h.local(&key, k, value);
        }
    }
    let effects = h.act(&key, &submit).unwrap();
    assert!(matches!(&effects[0],Effect::Send{text,..} if text=="Form: trip\nname: Asha"));
    for e in effects {
        if let Effect::Save { key: k, value } = e {
            h.saved(&key, k, value);
        }
    }
    assert!(h.act(&key, &submit).is_err());
}
#[test]
fn quota_parses_diagnostics_preserves_unknown_and_accounts() {
    let p = hermes_native_quota::Quota;
    let data = json!({"code":0,"output":"diagnostic [\n{\"providers\":{\"openai-codex\":{\"accounts\":[{\"label\":\"Fixture\",\"windows\":[{\"label\":\"Weekly\",\"used_percent\":18}]},{\"unavailable_reason\":\"unsupported\"}]}}}"});
    let n = p.render(&View {
        data,
        ..View::default()
    });
    assert!(n.walk().any(|n| n.text == "Weekly: 82% left"));
    assert!(n.walk().any(|n| n.text == "1 unavailable"));
    assert!(!n.walk().any(|n| n.text.contains("unsupported")));
    assert!(hermes_native_quota::payload(json!({"code":1,"output":""})).is_err());
}
#[test]
fn quota_status_chip_hover_says_the_percent_is_what_is_left() {
    let p = hermes_native_quota::Quota;
    // The source reports `used_percent`; the chip shows what is left in the tightest window.
    let data = json!({"providers":{
        "anthropic":{"windows":[{"label":"5-hour","used_percent":27}]},
        "openai-codex":{"windows":[{"label":"Session","used_percent":18},{"label":"Weekly","used_percent":63}]}}});
    let n = p.render(&View {
        surface: "status".into(),
        data,
        ..View::default()
    });
    let chip = |key: &str| n.walk().find(|n| n.key == key).cloned().unwrap();
    let anthropic = chip("quota-status/anthropic");
    assert_eq!(anthropic.text, "anthropic: 73%");
    assert_eq!(
        anthropic.tooltip.as_deref(),
        Some("anthropic: 73% left in the 5-hour window")
    );
    let codex = chip("quota-status/openai-codex");
    assert_eq!(codex.text, "openai-codex: 37%");
    assert_eq!(
        codex.tooltip.as_deref(),
        Some("openai-codex: 37% left in the weekly window · 82% left in the session window")
    );
}
#[test]
fn memory_filters_are_encoded_and_queries_stay_in_namespace() {
    let h = host();
    let p = h.plugin("hermes-memory-ui").unwrap();
    let mut v = View::default();
    v.local.insert("search".into(), json!("a&profile=foreign"));
    let e = p.load(&v, &h.handle(p.id()).unwrap()).unwrap();
    assert!(
        matches!(&e[0],Effect::Request{request,..} if matches!(request.route(),Route::Rest{path,..} if path.contains("a%26profile%3Dforeign")))
    );
    let n=p.render(&View{data:json!({"builtin":{"stores":[{"entries":["Synthetic memory"]}]},"mem0":{"provider_configured":true,"entries":["Provider entry"]}}),..View::default()});
    assert!(n.walk().any(|n| n.text == "Synthetic memory"));
    assert!(n.walk().any(|n| n.text == "Provider entry"));
}
#[test]
fn appearance_uses_session_scoped_maps_and_rejects_bad_colors() {
    let h = host();
    let p = h.plugin("better-session-appearance").unwrap();
    let v = View {
        session: Some("s1".into()),
        ..View::default()
    };
    assert!(
        p.act(
            &v,
            &Action::new("color", json!("red;script")),
            &h.handle(p.id()).unwrap()
        )
        .is_err()
    );
    let e = p
        .act(
            &v,
            &Action::new("glyph", json!("heart")),
            &h.handle(p.id()).unwrap(),
        )
        .unwrap();
    assert!(matches!(&e[0],Effect::Save{key,value} if key=="glyphs"&&value["s1"]=="heart"));
}
#[test]
fn directive_parser_is_literal_and_fence_parser_keeps_examples_as_code() {
    assert_eq!(
        directive("::blocks{id=\"7f3a09bc\"}"),
        Some(("blocks", "7f3a09bc".into()))
    );
    assert!(directive("::blocks{id=../config}").is_none());
    assert!(matches!(
        crate::markdown::parse("```\n::blocks{id=7f3a09bc}\n```")[0],
        crate::markdown::MdBlock::Code { .. }
    ));
}

#[test]
fn typed_request_rejects_wrong_wire_shape_before_commit() {
    let h = host();
    let rpc = h.handle("hermes-genui").unwrap();
    let request = rpc
        .get::<hermes_native_genui::Board>("/blocks/7f3a09bc")
        .unwrap()
        .erase();
    assert!(request.decode(json!({"blocks":"broken"})).is_err());
    assert!(request.decode(json!({"blocks":[]})).is_ok());
}

#[test]
fn living_checklist_and_form_keys_match_electron_vectors() {
    let h = host();
    let p = h.plugin("hermes-genui").unwrap();
    let rpc = h.handle(p.id()).unwrap();
    let vectors: Value = serde_json::from_str(include_str!(
        "../tests/fixtures/genui/identity-vectors.json"
    ))
    .unwrap();
    for vector in vectors.as_array().unwrap() {
        let mut data = vector["board"].clone();
        data["version"] = json!(2);
        let view = View {
            data,
            ..View::default()
        };
        let node = p.render(&view);
        for slot in vector["slots"].as_array().unwrap() {
            let action = if slot["kind"] == "checklist" {
                node.walk()
                    .find(|n| n.action.as_ref().is_some_and(|a| a.name == "tick"))
                    .unwrap()
                    .action
                    .clone()
                    .unwrap()
            } else {
                node.walk()
                    .find(|n| n.action.as_ref().is_some_and(|a| a.name == "form-submit"))
                    .unwrap()
                    .action
                    .clone()
                    .unwrap()
            };
            let mut view = view.clone();
            if slot["kind"] == "form" {
                let path = action.value["path"].as_str().unwrap();
                view.local
                    .insert(format!("{path}/draft"), json!({"name":"Asha"}));
            }
            let effects = p.act(&view, &action, &rpc).unwrap();
            let key = effects
                .iter()
                .find_map(|e| {
                    if let Effect::Save { key, .. } = e {
                        Some(key)
                    } else {
                        None
                    }
                })
                .unwrap();
            assert_eq!(
                key,
                slot["key"].as_str().unwrap(),
                "{} control identity",
                slot["kind"]
            );
        }
    }
}

#[test]
fn response_revision_preserves_newer_refresh_intent() {
    let mut h = host();
    let key = ViewKey::new("quota", "page", "", None);
    h.open(key.clone()).unwrap();
    let req = h
        .handle("quota")
        .unwrap()
        .quota::<Value>(false)
        .unwrap()
        .erase();
    let first = h.start(&key, "data", &req).unwrap();
    let second = h.start(&key, "data", &req).unwrap();
    h.finish_revision(
        &key,
        &scope(),
        "data",
        second,
        Ok(json!({"providers":{"new":{}}})),
    );
    h.finish_revision(
        &key,
        &scope(),
        "data",
        first,
        Ok(json!({"providers":{"old":{}}})),
    );
    assert!(h.views[&key].view.data["providers"]["new"].is_object());
    assert!(h.views[&key].view.data["providers"].get("old").is_none());
}

#[test]
fn desktop_only_local_enable_cannot_override_gateway_disable() {
    let mut h = Host::default();
    h.bind(scope(), "local".into());
    h.inventory(Inventory::default());
    h.storage
        .entry("better-session-appearance".into())
        .or_default()
        .insert("host.enabled".into(), json!(true));
    h.inventory(Inventory::default());
    assert!(h.plugin("better-session-appearance").is_some());
    h.inventory(
        serde_json::from_value(
            json!({"plugins":[{"name":"better-session-appearance","status":"disabled"}]}),
        )
        .unwrap(),
    );
    assert!(h.plugin("better-session-appearance").is_none());
}

#[test]
fn calculator_grammar_matches_financial_helpers_and_has_a_work_budget() {
    use hermes_native_genui::evaluate_formula as eval;
    let vars = BTreeMap::new();
    for (formula, want) in [
        ("2+3*4", 14.),
        ("2^3^2", 512.),
        ("if(2>1, 42, 1/0)", 42.),
        ("pct(25,200)", 12.5),
        ("round(2.345,2)", 2.35),
        ("emi(1200,0,1)", 100.),
        ("balance(1200,0,1,0.5)", 600.),
        ("principal_paid(1200,0,1,0.5)", 600.),
        ("sip(100,0,1)", 1200.),
        ("1e3+2", 1002.),
    ] {
        assert!(
            (eval(formula, &vars).unwrap() - want).abs() < 0.001,
            "{formula}"
        );
    }
    assert!(eval("window.run()", &vars).is_none());
    assert!(eval("prepay_years(1000,8,101,0)", &vars).is_none());
    assert!(eval(&"(".repeat(300), &vars).is_none());
}

#[test]
fn plugin_view_cannot_admit_another_plugins_handle() {
    let mut h = host();
    let key = ViewKey::new("hermes-memory-ui", "page", "", None);
    h.open(key.clone()).unwrap();
    let foreign = h
        .handle("quota")
        .unwrap()
        .quota::<Value>(false)
        .unwrap()
        .erase();
    assert!(h.admits(&foreign));
    assert!(h.start(&key, "data", &foreign).is_none());
}

#[test]
fn reopen_never_reuses_an_earlier_requests_revision() {
    let mut h = host();
    let key = ViewKey::new("quota", "page", "", None);
    h.open(key.clone()).unwrap();
    let req = h
        .handle("quota")
        .unwrap()
        .quota::<Value>(false)
        .unwrap()
        .erase();
    let old = h.start(&key, "data", &req).unwrap();
    h.open(key.clone()).unwrap();
    let new = h.start(&key, "data", &req).unwrap();
    assert!(new > old);
    h.finish_revision(
        &key,
        &scope(),
        "data",
        old,
        Ok(json!({"providers":{"old":{}}})),
    );
    assert!(h.views[&key].view.data.is_null());
}

#[test]
fn quota_balance_keeps_endpoint_decimal_precision() {
    let p = hermes_native_quota::Quota;
    let tree=p.render(&View{data:json!({"providers":{"balance":{"account_balances":[{"currency":"USD","total_balance":"9007199254740993.00001"}],"api_calls_available":true}}}),..View::default()});
    assert!(tree.walk().any(|n| n.text == "USD 9007199254740993.00001"));
    assert!(tree.walk().any(|n| n.text == "API calls available: Yes"));
}

#[test]
fn calculator_graph_samples_the_same_financial_formula_as_its_readout() {
    let h = host();
    let p = h.plugin("hermes-genui").unwrap();
    let fixture: Value =
        serde_json::from_str(include_str!("../tests/fixtures/genui/all-blocks.json")).unwrap();
    let b = fixture["blocks"]
        .as_array()
        .unwrap()
        .iter()
        .find(|b| b["type"] == "calculator")
        .unwrap();
    let tree = p.render(&View {
        data: json!({"blocks":[b]}),
        ..View::default()
    });
    let (_, values) = tree
        .walk()
        .find_map(|n| {
            if let Kind::Chart { labels, series, .. } = &n.kind {
                Some((labels, series))
            } else {
                None
            }
        })
        .unwrap();
    assert_eq!(values[0].name, "Balance (₹)");
    assert_eq!(values[0].values.len(), 21);
    assert_eq!(values[0].values[0], Some(4_000_000.));
    assert!(values[0].values[20].unwrap().abs() < 0.01);
    assert!(values[1].values[20].unwrap() > 4_000_000.);
}
#[test]
fn financial_change_and_file_sources_keep_their_meaning() {
    let h = host();
    let p = h.plugin("hermes-genui").unwrap();
    let tree=p.render(&View{data:json!({"blocks":[{"type":"kpis","items":[{"label":"Churn","value":2.4,"previous":3.1,"unit":"%"}]},{"type":"source","items":[{"label":"Export","kind":"file","accessed":"2026-11-18","note":"Screener CSV"}]}]}),..View::default()});
    assert!(tree.walk().any(|n| matches!(&n.kind, Kind::Stat { delta: Some(delta), direction: -1, .. } if delta == "-0.70 pt")));
    assert!(tree.walk().any(
        |n| n.text.contains("Export · file · 2026-11-18 · Screener CSV") && n.action.is_none()
    ));
    assert!(!tree.walk().any(|n| n.kind == Kind::Error));
}

#[test]
fn a_picture_this_build_cannot_read_says_what_it_shows() {
    let h = host();
    let p = h.plugin("hermes-genui").unwrap();
    for b in [
        json!({"type":"drawing","title":"Path","alt":"Two boxes and an arrow.","svg":"<svg/>"}),
        json!({"type":"mockup","alt":"Two boxes and an arrow.","body":[{"blob":1}]}),
        json!({"type":"hologram","alt":"Two boxes and an arrow."}),
    ] {
        let tree = p.render(&View {
            data: json!({"blocks":[b]}),
            ..View::default()
        });
        assert!(
            tree.walk()
                .any(|n| n.kind == Kind::Text && n.text == "Two boxes and an arrow.")
        );
        assert!(!tree.walk().any(|n| n.text.contains("svg")));
    }
}

#[test]
fn a_draft_keeps_what_was_typed_and_goes_back_whole() {
    let mut h = host();
    let key = ViewKey::new("hermes-genui", "blocks", "7f3a09bc", Some("s1".into()));
    h.open(key.clone()).unwrap();
    h.finish(&key, &scope(), "saved", Ok(json!({"state":{}})));
    h.finish(&key,&scope(),"data",Ok(json!({"blocks":[{"type":"draft","title":"Email to Sam","text":"Hi","send":"Send it"}],"follow_ups":[{"label":"Shorter","run":"Make it shorter."}]})));
    let action = |h: &Host, node: &str| {
        h.render(&key)
            .walk()
            .find(|n| n.key == node)
            .unwrap()
            .action
            .clone()
            .unwrap()
    };
    let mut edit = action(&h, "0/text");
    edit.value["value"] = json!("Hi Sam,\n\nYes.");
    for effect in h.act(&key, &edit).unwrap() {
        match effect {
            Effect::Local { key: k, value } => h.local(&key, k, value),
            Effect::Save { key: k, value } => h.saved(&key, k, value),
            _ => panic!("unexpected effect"),
        }
    }
    let sent = h.act(&key, &action(&h, "0/send")).unwrap();
    assert!(matches!(&sent[..], [Effect::Send { text, force: true }]
        if text == "Send it: Email to Sam\n\nHi Sam,\n\nYes."));
    let copied = h.act(&key, &action(&h, "0/copy")).unwrap();
    assert!(matches!(&copied[..], [Effect::Copy(text)] if text == "Hi Sam,\n\nYes."));
    let next = h.act(&key, &action(&h, "follow-up/0")).unwrap();
    assert!(
        matches!(&next[..], [Effect::Send { text, force: false }] if text == "Make it shorter.")
    );
    edit.value["value"] = json!("x".repeat(8_001));
    assert!(h.act(&key, &edit).is_err());
}

#[test]
fn board_navigation_changes_tabs_and_the_flow_owned_by_steps() {
    let mut h = host();
    let key = ViewKey::new("hermes-genui", "blocks", "7f3a09bc", Some("s1".into()));
    h.open(key.clone()).unwrap();
    h.finish(&key, &scope(), "saved", Ok(json!({"state":{}})));
    h.finish(
        &key,
        &scope(),
        "data",
        Ok(serde_json::from_str(include_str!("../tests/fixtures/genui/all-blocks.json")).unwrap()),
    );
    for target in ["13/1", "28/tab/1"] {
        let action = h
            .render(&key)
            .walk()
            .find(|n| n.key == target)
            .unwrap()
            .action
            .clone()
            .unwrap();
        for effect in h.act(&key, &action).unwrap() {
            if let Effect::Local { key: k, value } = effect {
                h.local(&key, k, value);
            }
        }
    }
    let tree = h.render(&key);
    assert!(tree.walk().any(|n| n.text == "Attention"
        && n.kind
            == Kind::Tile {
                marker: "2".into(),
                active: true
            }));
    assert!(
        tree.walk()
            .any(|n| n.key == "12/1/holds" && n.text == "mixed")
    );
    assert!(tree.walk().any(|n| n.text.contains("52000")));
    assert!(!tree.walk().any(|n| n.text.contains("45000")));
}

#[test]
fn structured_table_pages_keep_global_aggregates_and_selected_row_identity() {
    let mut h = host();
    let key = ViewKey::new("hermes-genui", "blocks", "7f3a09bc", Some("s1".into()));
    h.open(key.clone()).unwrap();
    h.finish(&key, &scope(), "saved", Ok(json!({"state":{}})));
    let rows: Vec<_> = (0..12)
        .map(|i| json!({"cells":{"name":format!("Item {i}"),"amount":i}}))
        .collect();
    h.finish(&key,&scope(),"data",Ok(json!({"blocks":[{"type":"table","page":2,"interactive":true,"columns":[{"id":"name","label":"Name"},{"id":"amount","label":"Amount"}],"rows":rows,"aggregates":[{"column":"amount","op":"sum","label":"Total"}]}]})));
    let tree = h.render(&key);
    assert!(tree.walk().any(|n| n.text == "Item 10"));
    assert!(!tree.walk().any(|n| n.text == "Item 0"));
    assert!(tree.walk().any(|n| n.text == "Total: 66.00"));
    let tick = tree
        .walk()
        .find(|n| n.key == "0/tick10")
        .unwrap()
        .action
        .clone()
        .unwrap();
    for effect in h.act(&key, &tick).unwrap() {
        if let Effect::Local { key: k, value } = effect {
            h.local(&key, k, value);
        }
    }
    let send = h
        .render(&key)
        .walk()
        .find(|n| n.key == "0/send")
        .unwrap()
        .action
        .clone()
        .unwrap();
    assert!(
        matches!(&h.act(&key,&send).unwrap()[0],Effect::Send{text,force:true} if text.contains("Item 10")&&!text.contains("Item 0"))
    );
}

#[test]
fn preferences_survive_gateway_restart_and_remain_profile_scoped() {
    let original = scope();
    let mut changed = original.clone();
    changed.epoch += 1;
    assert_eq!(storage_key(&original), storage_key(&changed));
    changed.connection = "restarted-gateway-instance".into();
    assert_eq!(storage_key(&original), storage_key(&changed));
    changed = original.clone();
    changed.profile = "another-profile".into();
    assert_ne!(storage_key(&original), storage_key(&changed));
}

#[test]
fn simulation_visualizes_compounding_over_time_with_the_same_formula_values() {
    let h = host();
    let p = h.plugin("hermes-genui").unwrap();
    let fixture: Value =
        serde_json::from_str(include_str!("../tests/fixtures/genui/all-blocks.json")).unwrap();
    let block = fixture["blocks"]
        .as_array()
        .unwrap()
        .iter()
        .find(|b| b["type"] == "simulate")
        .unwrap();
    let tree = p.render(&View {
        data: json!({"blocks":[block]}),
        ..View::default()
    });
    let series = tree
        .walk()
        .find_map(|n| {
            if let Kind::Chart { series, .. } = &n.kind {
                Some(series)
            } else {
                None
            }
        })
        .unwrap();
    assert_eq!(series[0].values.first(), Some(&Some(100_000.)));
    assert_eq!(series[0].values.last(), Some(&Some(400_000.)));
    assert!((series[1].values.last().unwrap().unwrap() - 1_744_940.226888645).abs() < 0.01);
}

#[test]
fn board_poll_keeps_controls_visible_and_replaces_stale_transient_bindings() {
    let mut h = host();
    let key = ViewKey::new("hermes-genui", "board", "7f3a09bc", Some("s1".into()));
    h.open(key.clone()).unwrap();
    h.finish(&key, &scope(), "saved", Ok(json!({"state":{}})));
    h.finish(
        &key,
        &scope(),
        "data",
        Ok(json!({"blocks":[{"type":"form","id":"old","fields":[{"id":"old","kind":"text"}]}]})),
    );
    h.local(&key, "0/draft".into(), json!({"old":"Owned draft"}));
    h.saved(&key, "persisted".into(), json!(true));
    let p = h.plugin("hermes-genui").unwrap();
    let effects = p
        .poll(&h.views[&key].view, &h.handle(p.id()).unwrap())
        .unwrap();
    assert_eq!(effects.len(), 1);
    let Effect::Request { slot, request } = &effects[0] else {
        panic!("poll must request data")
    };
    assert_eq!(slot, "data");
    let revision = h.start(&key, slot, request).unwrap();
    assert!(!h.render(&key).walk().any(|n| n.key == "loading"));
    h.finish_revision(
        &key,
        &scope(),
        slot,
        revision,
        Ok(json!({"blocks":[{"type":"form","id":"new","fields":[{"id":"new","kind":"text"}]}]})),
    );
    assert!(!h.views[&key].view.local.contains_key("0/draft"));
    assert_eq!(h.views[&key].view.saved["persisted"], true);
}

#[test]
fn saved_state_retry_recovers_without_overwriting_owned_ticks() {
    let mut h = host();
    let key = ViewKey::new("hermes-genui", "blocks", "7f3a09bc", Some("s1".into()));
    h.open(key.clone()).unwrap();
    h.finish(&key, &scope(), "saved", Ok(json!({"state":{}})));
    h.finish(
        &key,
        &scope(),
        "data",
        Ok(json!({"blocks":[{"type":"checklist","items":["A"]}]})),
    );
    h.saved(&key, "0".into(), json!([0]));
    h.finish(&key, &scope(), "saved", Err("offline".into()));
    let action = h
        .render(&key)
        .walk()
        .find(|n| n.action.as_ref().is_some_and(|a| a.name == "tick"))
        .unwrap()
        .action
        .clone()
        .unwrap();
    assert!(h.act(&key, &action).is_err());
    h.finish(&key, &scope(), "saved", Ok(json!({"state":{"0":[]}})));
    assert_eq!(h.views[&key].view.saved["0"], json!([0]));
    assert!(h.act(&key, &action).is_ok());
}

/// The live `plugins.manage list` row shape (`_plugin_rows`): no boolean
/// `enabled`, a `status` string, the canonical `key`, and `install_dir`.
fn live_row(name: &str, key: &str, dir: &str, status: &str) -> Value {
    json!({"name":name,"key":key,"install_dir":dir,"status":status,"source":"user"})
}

#[test]
fn inventory_joins_a_port_by_install_folder_like_electron() {
    let mut h = Host::default();
    h.bind(scope(), "local".into());
    // A hand-installed package whose manifest name differs from its folder.
    h.inventory(
        serde_json::from_value(json!({"plugins":[
            live_row("hermes-quota-plugin", "hermes-quota-plugin", "/synthetic/home/plugins/quota", "enabled"),
        ]}))
        .unwrap(),
    );
    assert!(
        h.plugin("quota").is_some(),
        "the installed quota package was not admitted"
    );
    assert_eq!(h.backend_key("quota"), Some("hermes-quota-plugin"));
    // Disabled still wins, and the toggle addresses the row's own key.
    h.inventory(
        serde_json::from_value(json!({"plugins":[
            live_row("hermes-quota-plugin", "hermes-quota-plugin", "/synthetic/home/plugins/quota", "disabled"),
        ]}))
        .unwrap(),
    );
    assert!(h.plugin("quota").is_none());
    assert!(h.backend_owned("quota"));
    // A nested category key stays unique and never claims a bare port id.
    h.inventory(
        serde_json::from_value(json!({"plugins":[
            live_row("quota", "desktop/quota", "/synthetic/home/plugins/desktop/quota", "enabled"),
        ]}))
        .unwrap(),
    );
    assert!(h.plugin("quota").is_none());
    assert!(!h.backend_owned("quota"));
}

#[test]
fn quota_interval_reads_the_cache_and_only_refresh_contacts_providers() {
    let h = host();
    let p = h.plugin("quota").unwrap();
    let rpc = h.handle("quota").unwrap();
    let effects = p.poll(&View::default(), &rpc).unwrap();
    let [Effect::Request { slot, request }] = effects.as_slice() else {
        panic!("quota poll must issue exactly one request")
    };
    assert_eq!(slot, "data");
    assert_eq!(request.route(), &Route::Quota { refresh: false });
    let effects = p
        .act(&View::default(), &Action::new("refresh", Value::Null), &rpc)
        .unwrap();
    let [Effect::Request { slot, request }] = effects.as_slice() else {
        panic!("Refresh must issue exactly one request")
    };
    assert_eq!(slot, "refresh");
    assert_eq!(request.route(), &Route::Quota { refresh: true });
    assert_eq!(
        request.timeout_secs(),
        hermes_native_quota::REFRESH_TIMEOUT_SECS
    );
}

#[test]
fn quota_status_reports_an_unreadable_cache_instead_of_vanishing() {
    let p = hermes_native_quota::Quota;
    let status = |data: Value| {
        p.render(&View {
            surface: "status".into(),
            data,
            ..View::default()
        })
    };
    // Pending: the host owns the loading state.
    assert!(status(Value::Null).children.is_empty());
    for unreadable in [
        json!({"blocked":true,"code":-1,"output":""}),
        json!({"blocked":false,"code":1,"output":"quota: no cache yet"}),
        json!({"blocked":false,"code":0,"output":"(no output)"}),
    ] {
        let tree = status(unreadable);
        let [chip] = tree.children.as_slice() else {
            panic!("an unreadable cache must leave one visible status")
        };
        assert_eq!(chip.text, "Quota unavailable");
        assert_eq!(
            chip.action.as_ref().map(|a| a.name.as_str()),
            Some("open-pane")
        );
    }
    let tree = status(
        json!({"blocked":false,"code":0,"output":"{\"providers\":{\"synthetic\":{\"windows\":[{\"label\":\"5h\",\"used_percent\":25}]}},\"age_s\":30}"}),
    );
    assert_eq!(
        tree.children
            .iter()
            .map(|n| n.text.as_str())
            .collect::<Vec<_>>(),
        ["synthetic: 75%"]
    );
}

#[test]
fn quota_pane_has_single_headings_deduped_rows_and_humane_resets() {
    use hermes_native_quota::{heading, humanize_reset, parse_iso};
    assert_eq!(heading("anthropic", "anthropic"), "anthropic");
    assert_eq!(heading("anthropic", "Anthropic"), "anthropic");
    assert_eq!(heading("anthropic", ""), "anthropic");
    assert_eq!(heading("openai-codex", "Work"), "openai-codex · Work");
    let now = parse_iso("2026-12-09T12:00:00Z").unwrap();
    assert_eq!(
        humanize_reset("2026-12-11T15:30:00Z", now),
        "Resets in 2d 3h"
    );
    assert_eq!(
        humanize_reset("2026-12-09T12:45:10+00:00", now),
        "Resets in 45m"
    );
    assert_eq!(
        humanize_reset("2026-12-09T14:05:00.5Z", now),
        "Resets in 2h 5m"
    );
    assert_eq!(humanize_reset("2026-12-09T11:00:00Z", now), "Reset due");
    assert_eq!(humanize_reset("soon", now), "Resets soon");
    let payload = json!({"providers":{
        "deepseek":{"label":"deepseek","api_calls_available":false,"details":["API calls available: no"],
            "windows":[{"label":"Daily","used_percent":10,"reset_at":"2999-01-01T00:00:00Z"}]},
        "copilot":{"unavailable_reason":"opt-in-disabled"},
        "grok":{"unavailable_reason":"no-credentials"}}});
    let n = hermes_native_quota::Quota.render(&View {
        data: payload,
        ..View::default()
    });
    let texts: Vec<_> = n.walk().map(|n| n.text.clone()).collect();
    assert_eq!(texts.iter().filter(|t| t.as_str() == "deepseek").count(), 1);
    assert_eq!(
        texts
            .iter()
            .filter(|t| t.to_lowercase().starts_with("api calls available"))
            .count(),
        1
    );
    assert!(texts.iter().any(|t| t == "2 unavailable"));
    assert!(!texts.iter().any(|t| t.contains("2999-01-01")));
    // Unknown providers get no status chip.
    let status = hermes_native_quota::Quota.render(&View {
        surface: "status".into(),
        data: json!({"providers":{"deepseek":{"windows":[]},"ok":{"windows":[{"label":"5h","used_percent":3}]}}}),
        ..View::default()
    });
    assert_eq!(status.children.len(), 1);
}

#[test]
fn genui_retry_reissues_requests_keeps_content_and_reports_missing_backend_honestly() {
    let mut h = host();
    let key = ViewKey::new("hermes-genui", "board", "7f3a09bc", None);
    h.open(key.clone()).unwrap();
    h.finish(
        &key,
        &scope(),
        "data",
        Ok(json!({"blocks":[{"type":"heading","text":"Observatory"}]})),
    );
    let rpc = h.handle("hermes-genui").unwrap();
    let read = |h: &Host, name: &str| {
        let effects = match name {
            "poll" => h
                .plugin("hermes-genui")
                .unwrap()
                .poll(&h.views[&key].view, &rpc),
            name => h.act(&key, &Action::new(name, Value::Null)),
        };
        effects
            .unwrap()
            .into_iter()
            .find_map(|e| match e {
                Effect::Request { slot, request } if slot == "data" => Some(request),
                _ => None,
            })
            .unwrap()
    };
    let shows = |h: &Host, wanted: &str| h.render(&key).walk().any(|n| n.key == wanted);
    // The board is still there, so a failed background check has nothing to say.
    let request = read(&h, "poll");
    let revision = h.start_background(&key, "data", &request).unwrap();
    let failed = || Err("plugin_load_failed".into());
    h.finish_revision(&key, &scope(), "data", revision, failed());
    assert!(!shows(&h, "error"));
    // Someone who pressed Refresh is told it failed, over the board they still have.
    let request = read(&h, "refresh");
    let revision = h.start(&key, "data", &request).unwrap();
    h.finish_revision(&key, &scope(), "data", revision, failed());
    assert!(shows(&h, "error") && shows(&h, "retry-plugin"));
    assert!(h.render(&key).walk().any(|n| n.text == "Observatory"));
    let effects = h.act(&key, &Action::new("refresh", Value::Null)).unwrap();
    assert_eq!(effects.len(), 2);
    for e in effects {
        if let Effect::Request { slot, request } = e {
            h.start(&key, &slot, &request);
        }
    }
    assert!(h.render(&key).walk().any(|n| n.text == "Refreshing…"));
    assert!(h.render(&key).walk().any(|n| n.text == "Observatory"));
    h.finish(&key, &scope(), "data", Err("plugin_unavailable".into()));
    assert!(
        !h.render(&key)
            .walk()
            .any(|n| n.key == "retry-plugin" || n.key == "refresh-board")
    );
}

fn python_host() -> Host {
    let mut h = host();
    h.inventory(serde_json::from_value(json!({"plugins":[{"name":"native-example","status":"enabled","native_ui":{
        "version":1,"id":"native-example","name":"Example","poll_interval":5,
        "contributions":[{"id":"page","title":"Example","area":"Page"},{"id":"open","title":"Open example","area":"Command","open":{"surface":"page"}}]
    }}]})).unwrap());
    h
}
fn python_reply(count: u64) -> Value {
    json!({"version":1,"data":null,"effects":[],"tree":Node::new("root", Kind::Column, "").children([
        Node::text("count", count.to_string()),
        Node::button("add", "Add", "add", json!({"payload":count+1,"_local":{"count":count+1},"_patches":{"count":{"text":(count+1).to_string()}}}))
    ])})
}
/// Fake transport exercises the real lifecycle, scoped request, cached renderer and response commit.
fn python_deliver(
    h: &mut Host,
    key: &ViewKey,
    effects: Vec<Effect>,
    reply: Result<Value, String>,
) -> u64 {
    let mut revision = 0;
    for effect in effects {
        match effect {
            Effect::Local { key: field, value } => h.local(key, field, value),
            Effect::Save { key: field, value } => h.saved(key, field, value),
            Effect::Request { slot, request } => {
                assert!(matches!(request.route(), Route::Python { .. }));
                revision = h.start(key, &slot, &request).unwrap();
                h.finish_revision(key, &scope(), &slot, revision, reply.clone());
            }
            _ => panic!("Unexpected fake transport effect"),
        }
    }
    revision
}
#[test]
fn python_plugin_discovery_cached_render_optimistic_action_and_failure_rollback() {
    let mut h = python_host();
    let key = ViewKey::new("native-example", "page", "", Some("s1".into()));
    assert!(
        h.contributions(Area::Command)
            .iter()
            .any(|(id, _)| *id == "native-example")
    );
    let effects = h.open(key.clone()).unwrap();
    python_deliver(&mut h, &key, effects, Ok(python_reply(0)));
    let action = h
        .render(&key)
        .walk()
        .find(|n| n.key == "add")
        .unwrap()
        .action
        .clone()
        .unwrap();
    let effects = h.act(&key, &action).unwrap();
    let mut pending = None;
    for effect in effects {
        match effect {
            Effect::Local { key: field, value } => h.local(&key, field, value),
            Effect::Request { slot, request } => {
                let revision = h.start(&key, &slot, &request).unwrap();
                pending = Some((slot, revision));
            }
            _ => panic!("Unexpected action effect"),
        }
    }
    assert!(
        h.render(&key)
            .walk()
            .any(|n| n.key == "count" && n.text == "1")
    );
    assert!(h.render(&key).walk().any(|n| n.text == "Refreshing…"));
    let (slot, revision) = pending.unwrap();
    h.finish_revision(
        &key,
        &scope(),
        &slot,
        revision,
        Err("plugin_timeout".into()),
    );
    assert!(
        h.render(&key)
            .walk()
            .any(|n| n.key == "count" && n.text == "0")
    );
    assert!(h.render(&key).walk().any(|n| n.key == "retry-plugin"));
    let retry = h.act(&key, &Action::new("refresh", Value::Null)).unwrap();
    python_deliver(&mut h, &key, retry, Ok(python_reply(2)));
    assert!(h.views[&key].error.is_none());
    assert!(
        h.render(&key)
            .walk()
            .any(|n| n.key == "count" && n.text == "2")
    );
}
#[test]
fn python_plugin_disable_scope_fence_and_bad_effect_do_not_touch_other_plugins() {
    let mut h = python_host();
    let key = ViewKey::new("native-example", "page", "", None);
    let effects = h.open(key.clone()).unwrap();
    let mut invalid = python_reply(0);
    invalid["effects"] = json!([{"kind":"request","verb":"GET","path":"/other","slot":"refresh"}]);
    python_deliver(&mut h, &key, effects, Ok(invalid));
    assert!(
        h.views[&key]
            .error
            .as_ref()
            .unwrap()
            .contains("did not declare")
    );
    h.inventory(Inventory::default());
    assert!(h.plugin("native-example").is_none());
    h.finish(&key, &scope(), "data", Ok(python_reply(1)));
    assert!(!h.views.contains_key(&key));
    let mut next = scope();
    next.profile = "/other-home".into();
    h.bind(next, "/other-home".into());
    assert!(h.storage.is_empty());
}
#[test]
fn python_plugin_older_inventory_and_unknown_protocol_fail_closed() {
    let mut h = host();
    h.inventory(
        serde_json::from_value(
            json!({"plugins":[{"name":"old-python-plugin","status":"enabled"}]}),
        )
        .unwrap(),
    );
    assert!(h.plugin("old-python-plugin").is_none());
    assert!(
        python::intern(&json!({"version":99,"id":"future","name":"Future","contributions":[]}))
            .is_none()
    );
}

#[test]
fn python_optimistic_increments_use_current_state_before_any_network_reply() {
    let mut h = python_host();
    let key = ViewKey::new("native-example", "page", "", None);
    let effects = h.open(key.clone()).unwrap();
    python_deliver(&mut h, &key, effects, Ok(python_reply(0)));
    let action = Action::new(
        "add",
        json!({"_local":{"count":{"$add":1}},"_patches":{"count":{"text":{"$template":"{count}"}}}}),
    );
    for expected in [1, 2] {
        for effect in h.act(&key, &action).unwrap() {
            if let Effect::Local { key: field, value } = effect {
                h.local(&key, field, value);
            }
        }
        assert!(
            h.render(&key)
                .walk()
                .any(|n| n.key == "count" && n.text == expected.to_string())
        );
    }
    h.finish(&key, &scope(), "data", Err("plugin_failed".into()));
    assert!(
        h.render(&key)
            .walk()
            .any(|n| n.key == "count" && n.text == "0")
    );
}

#[test]
fn known_genui_directive_names_missing_and_disabled_backends_without_a_retry() {
    let mut waiting = Host::default();
    waiting.bind(scope(), "local".into());
    assert!(
        waiting
            .unavailable_directive("blocks")
            .unwrap()
            .contains("Loading")
    );
    let mut h = host();
    assert!(h.unavailable_directive("blocks").is_none());
    h.inventory(Inventory::default());
    assert!(
        h.unavailable_directive("blocks")
            .unwrap()
            .contains("Install or enable")
    );
    h.inventory(
        serde_json::from_value(json!({"plugins":[{"name":"hermes-genui","status":"disabled"}]}))
            .unwrap(),
    );
    assert!(
        h.unavailable_directive("blocks")
            .unwrap()
            .contains("disabled")
    );
    assert!(h.unavailable_directive("unknown-plugin").is_none());
}

#[test]
fn empty_genui_today_explains_how_to_add_content_without_inventing_an_error() {
    let h = host();
    let plugin = h.plugin("hermes-genui").unwrap();
    let tree = plugin.render(&View {
        surface: "today".into(),
        data: json!({"blocks":[]}),
        ..View::default()
    });
    assert!(tree.walk().any(|n| n.text == "Nothing on Today yet"));
    assert!(
        !tree
            .walk()
            .any(|n| n.kind == Kind::Error || n.key == "retry-plugin")
    );
}

#[test]
fn native_error_messages_survive_the_real_gateway_wire_decoder() {
    let mut h = host();
    let key = ViewKey::new("hermes-genui", "board", "7f3a09bc", None);
    h.open(key.clone()).unwrap();
    for (code, expected, retry) in [
        ("plugin_load_failed", "Could not load board", true),
        ("plugin_unavailable", "does not have this plugin", false),
    ] {
        let frame = json!({"jsonrpc":"2.0","id":7,"error":{"code":-32603,"message":code}});
        let Some(crate::gateway::Incoming::Reply { reply, .. }) =
            crate::gateway::decode(frame.to_string().as_bytes(), false).unwrap()
        else {
            panic!("expected a wire reply")
        };
        h.finish(&key, &scope(), "data", reply.decode::<Call>());
        assert!(h.views[&key].error.as_ref().unwrap().contains(expected));
        assert_eq!(
            h.render(&key).walk().any(|n| n.key == "retry-plugin"),
            retry
        );
    }
}

#[test]
fn python_optimistic_templates_cannot_expand_without_the_native_text_budget() {
    let mut h = python_host();
    let key = ViewKey::new("native-example", "page", "", None);
    let effects = h.open(key.clone()).unwrap();
    python_deliver(&mut h, &key, effects, Ok(python_reply(0)));
    h.local(&key, "a".into(), json!("{b}".repeat(1000)));
    h.local(&key, "b".into(), json!("x".repeat(1000)));
    h.local(
        &key,
        "python.patches".into(),
        json!({"count":{"text":{"$template":"{a}"}}}),
    );
    let tree = h.render(&key);
    assert!(
        tree.walk()
            .any(|n| n.kind == Kind::Error && n.text.contains("too large"))
    );
    assert!(tree.walk().all(|n| n.text.len() <= 64 * 1024));
}

#[test]
fn python_icons_and_json_survive_the_wire_without_accepting_asset_paths() {
    let legacy: Node = serde_json::from_value(json!({
        "key":"old", "kind":"Text", "text":"Existing plugin", "children":[], "action":null
    }))
    .unwrap();
    assert_eq!(legacy.icon, None);
    let mut h = python_host();
    let key = ViewKey::new("native-example", "page", "", None);
    let effects = h.open(key.clone()).unwrap();
    let tree = Node::new("root", Kind::Column, "").children([
        Node::button("record", "Record", "record", Value::Null).icon("check"),
        Node::new("data", Kind::Json, r#"{"checks":3,"ready":true}"#),
    ]);
    python_deliver(
        &mut h,
        &key,
        effects,
        Ok(json!({"version":1,"tree":tree,"effects":[]})),
    );
    assert_eq!(h.views[&key].error, None);
    let rendered = h.render(&key);
    assert!(rendered.walk().any(|n| n.icon.as_deref() == Some("check")));
    assert!(
        rendered
            .walk()
            .any(|n| n.kind == Kind::Json && n.text.contains("checks"))
    );
    let action = Action::new("record", Value::Null);
    let effects = h.act(&key, &action).unwrap();
    let invalid = Node::text("bad", "Blocked asset path").icon("../../private.svg");
    python_deliver(
        &mut h,
        &key,
        effects,
        Ok(json!({"version":1,"tree":invalid,"effects":[]})),
    );
    assert!(h.views[&key].error.is_some());
    assert!(h.render(&key).walk().any(|n| n.kind == Kind::Json));
}

#[test]
fn a_later_reply_pasting_an_open_board_address_refetches_it() {
    // Reply 1 drew board 3830a5e7; reply 2 updated it in place and pasted the same tag.
    let board = ViewKey::new("hermes-genui", "blocks", "3830a5e7", Some("s1".into()));
    let other = ViewKey::new("hermes-genui", "blocks", "4a1b2c3d", Some("s1".into()));
    let open = BTreeSet::from([board.clone()]);
    let is_open = |k: &ViewKey| open.contains(k);
    let seen = BTreeMap::from([(board.clone(), 1)]);
    // A second occurrence (streaming or settled) refetches; a fresh address just opens.
    let now = BTreeMap::from([(board.clone(), 2), (other.clone(), 1)]);
    assert_eq!(
        directive_scan(&seen, &now, is_open),
        (vec![other.clone()], vec![board.clone()])
    );
    // Rescanning the same transcript (every stream frame) refetches nothing.
    assert_eq!(
        directive_scan(&now, &now, |k| k == &board || k == &other),
        (vec![], vec![])
    );
    // A transcript leaving and coming back (tab reopened, history rehydrated) refetches.
    let gone = BTreeMap::new();
    assert_eq!(
        directive_scan(&gone, &seen, is_open),
        (vec![], vec![board.clone()])
    );
    // Distinct boards (fresh ids per round) never disturb each other.
    let rounds = BTreeMap::from([(board.clone(), 1), (other.clone(), 1)]);
    assert_eq!(directive_scan(&rounds, &rounds, |_| true), (vec![], vec![]));
}

fn app_board() -> Value {
    let fixture: Value =
        serde_json::from_str(include_str!("../tests/fixtures/genui/all-blocks.json")).unwrap();
    let app = fixture["blocks"]
        .as_array()
        .unwrap()
        .iter()
        .find(|b| b["type"] == "app")
        .unwrap()
        .clone();
    json!({"version": 2, "blocks": [app]})
}
fn apply(h: &mut Host, key: &ViewKey, action: Action) -> Vec<Effect> {
    let effects = h.act(key, &action).unwrap();
    for effect in &effects {
        if let Effect::Save { key: k, value } = effect {
            h.saved(key, k.clone(), value.clone());
        }
    }
    effects
}
fn reading(h: &Host, key: &ViewKey, label: &str) -> String {
    h.render(key)
        .walk()
        .find(|n| matches!(&n.kind, Kind::Readout { label: l, .. } if l == label))
        .map(|n| n.text.clone())
        .unwrap()
}
fn control(h: &Host, key: &ViewKey, label: &str) -> Node {
    h.render(key)
        .walk()
        .find(|n| matches!(n.kind, Kind::Control { .. }) && n.text == label)
        .cloned()
        .unwrap()
}
fn set(h: &mut Host, key: &ViewKey, label: &str, value: Value) -> Vec<Effect> {
    let mut action = control(h, key, label).action.unwrap();
    action.value["value"] = value;
    apply(h, key, action)
}

#[test]
fn an_app_works_its_results_out_from_controls_and_saves_them_with_the_board() {
    let mut h = host();
    let key = ViewKey::new("hermes-genui", "blocks", "a99b111e", Some("s1".into()));
    h.open(key.clone()).unwrap();
    h.finish(&key, &scope(), "saved", Ok(json!({"state":{}})));
    h.finish(&key, &scope(), "data", Ok(app_board()));
    assert_eq!(reading(&h, &key, "Each pays"), "Each pays: $33.98");
    assert!(matches!(
        control(&h, &key, "Tip").kind,
        Kind::Control { ref style, value, ref options, .. }
            if style == "choice" && value == 18. && options.len() == 4 && options[2].label == "20%"
    ));

    // A stepper and a choice change the state; the results follow.
    set(&mut h, &key, "People", json!(4.));
    set(&mut h, &key, "Tip", json!(20.));
    assert_eq!(reading(&h, &key, "Each pays"), "Each pays: $25.92");
    assert_eq!(reading(&h, &key, "Total"), "Total: $103.68");
    // The toggle rounds up; a bill mid-typing reads as far as it goes, an empty
    // one changes nothing; a range clamps.
    set(&mut h, &key, "Round up", json!(1.));
    assert_eq!(reading(&h, &key, "Each pays"), "Each pays: $26.00");
    assert_eq!(set(&mut h, &key, "Bill", json!("90.")).len(), 1);
    assert!(set(&mut h, &key, "Bill", json!("")).is_empty());
    set(&mut h, &key, "People", json!(99.));
    assert!(
        matches!(control(&h, &key, "People").kind, Kind::Control { value, .. } if value == 20.)
    );
    assert!(
        h.act(&key, &{
            let mut a = control(&h, &key, "Tip").action.unwrap();
            a.value["value"] = json!(17.);
            a
        })
        .is_err()
    );

    // The state is saved under the block's own-content slot, so a reload keeps it.
    let saved = h.views[&key].view.saved.clone();
    let (slot, state) = saved.iter().find(|(k, _)| k.ends_with("~app")).unwrap();
    assert!(slot.starts_with("k:"));
    assert_eq!(state["people"], json!(20.));
    let mut reloaded = host();
    reloaded.open(key.clone()).unwrap();
    reloaded.finish(&key, &scope(), "saved", Ok(json!({"state": saved})));
    reloaded.finish(&key, &scope(), "data", Ok(app_board()));
    assert!(
        matches!(control(&reloaded, &key, "People").kind, Kind::Control { value, .. } if value == 20.)
    );
    // The note shows while its formula holds, with its hole filled.
    assert!(
        reloaded
            .render(&key)
            .walk()
            .any(|n| matches!(n.kind, Kind::Note { .. })
                && n.text == "Big table: many places add a service charge for 20.")
    );

    // A button sets state with formulas worked out on the state before the press.
    let reset = reloaded
        .render(&key)
        .walk()
        .find(|n| n.text == "Reset")
        .and_then(|n| n.action.clone())
        .unwrap();
    apply(&mut reloaded, &key, reset);
    // 3 people, 18% tip, no rounding, on the $90 bill typed above.
    assert_eq!(reading(&reloaded, &key, "Each pays"), "Each pays: $35.40");
    assert!(
        !reloaded
            .render(&key)
            .walk()
            .any(|n| matches!(n.kind, Kind::Note { .. }))
    );
}

#[test]
fn an_app_formula_that_cannot_be_read_shows_a_dash_and_buttons_can_count_and_send() {
    let mut h = host();
    let key = ViewKey::new("hermes-genui", "blocks", "a99b111f", Some("s1".into()));
    h.open(key.clone()).unwrap();
    h.finish(&key, &scope(), "saved", Ok(json!({"state":{}})));
    h.finish(
        &key,
        &scope(),
        "data",
        Ok(json!({"blocks": [{"type": "app", "state": {"score": 0},
        "controls": [{"kind": "toggle", "bind": "hard", "label": "Hard"}],
        "show": [{"label": "Score", "formula": "score", "big": true},
                 {"label": "Broken", "formula": "score >"},
                 {"label": "Ratio", "formula": "score / 0"}],
        "actions": [{"label": "+1", "set": {"score": "score + if(hard, 2, 1)"}},
                    {"label": "Share", "send": "I scored {score}"}],
        "text": "Score {score} of {nothing}"}]})),
    );
    assert_eq!(reading(&h, &key, "Broken"), "Broken: –");
    assert_eq!(reading(&h, &key, "Ratio"), "Ratio: –");
    let press = |h: &Host, label: &str| {
        h.render(&key)
            .walk()
            .find(|n| n.text == label && n.kind == Kind::Button)
            .and_then(|n| n.action.clone())
            .unwrap()
    };
    let plus = press(&h, "+1");
    apply(&mut h, &key, plus.clone());
    set(&mut h, &key, "Hard", json!(1.));
    apply(&mut h, &key, plus);
    assert_eq!(reading(&h, &key, "Score"), "Score: 3");
    assert!(h.render(&key).walk().any(|n| n.text == "Score 3 of –"));
    let share = press(&h, "Share");
    let sent = apply(&mut h, &key, share);
    assert!(matches!(&sent[..], [Effect::Send { text, force: false }] if text == "I scored 3"));
}

/// The Plan board on a project page reloaded on screen every few seconds: each background
/// poll put a "Refreshing…" row above the board until its unchanged answer came back.
/// A quiet minute of polls fetches at the poll interval and never changes what is drawn.
#[test]
fn a_quiet_board_polls_without_redrawing_or_losing_its_open_tab() {
    let mut h = host();
    let key = ViewKey::new("hermes-genui", "blocks", "7f3a09bc", Some("s1".into()));
    h.open(key.clone()).unwrap();
    let board = json!({"blocks":[
        {"type":"heading","text":"Plan"},
        {"type":"tabs","tabs":[{"label":"Now","blocks":[{"type":"text","text":"a"}]},
                               {"label":"Later","blocks":[{"type":"text","text":"b"}]}]}
    ],"version":3});
    h.finish(&key, &scope(), "data", Ok(board.clone()));
    h.finish(&key, &scope(), "saved", Ok(json!({"state":{}})));
    h.local(&key, "1/tab".into(), json!(1));
    let drawn = |h: &Host| {
        h.render(&key)
            .walk()
            .map(|n| format!("{}={}", n.key, n.text))
            .collect::<Vec<_>>()
    };
    let settled = drawn(&h);
    assert!(settled.iter().any(|n| n.ends_with("=b")), "{settled:?}");
    let rpc = h.handle("hermes-genui").unwrap();
    let plugin = h.plugin("hermes-genui").unwrap();
    let interval = plugin.poll_interval(&h.views[&key].view).unwrap();
    let start = std::time::Instant::now();
    let (mut last, mut fetches, mut redraws) = (Some(start), 0, 0);
    for second in 1..=60u64 {
        let now = start + std::time::Duration::from_secs(second);
        if !h.poll_due(&key, last, now, interval) {
            continue;
        }
        last = Some(now);
        for effect in plugin.poll(&h.views[&key].view, &rpc).unwrap() {
            let Effect::Request { slot, request } = effect else {
                continue;
            };
            fetches += 1;
            let revision = h.start_background(&key, &slot, &request).unwrap();
            redraws += usize::from(drawn(&h) != settled);
            h.finish_revision(&key, &scope(), &slot, revision, Ok(board.clone()));
            redraws += usize::from(drawn(&h) != settled);
        }
    }
    assert_eq!(redraws, 0, "a quiet board must not change on screen");
    assert!(fetches <= (60 / interval) as usize, "{fetches} fetches");
    // An explicit Refresh still says so.
    for effect in h.act(&key, &Action::new("refresh", Value::Null)).unwrap() {
        if let Effect::Request { slot, request } = effect {
            h.start(&key, &slot, &request);
        }
    }
    assert!(h.render(&key).walk().any(|n| n.text == "Refreshing…"));
}

/// A real update swaps the content in place: the open tab of a block that is still there stays open.
#[test]
fn a_board_update_keeps_interaction_state_for_blocks_that_remain() {
    let mut h = host();
    let key = ViewKey::new("hermes-genui", "blocks", "7f3a09bc", Some("s1".into()));
    h.open(key.clone()).unwrap();
    let tabs = json!({"type":"tabs","tabs":[{"label":"Now","blocks":[{"type":"text","text":"a"}]},
                                            {"label":"Later","blocks":[{"type":"text","text":"b"}]}]});
    h.finish(
        &key,
        &scope(),
        "data",
        Ok(json!({"blocks":[{"type":"heading","text":"Plan"}, tabs.clone()],"version":3})),
    );
    h.local(&key, "1/tab".into(), json!(1));
    h.local(&key, "0/flip".into(), json!(true));
    h.finish(
        &key,
        &scope(),
        "data",
        Ok(json!({"blocks":[{"type":"callout","text":"Plan v2"}, tabs],"version":4})),
    );
    let local = &h.views[&key].view.local;
    assert_eq!(local.get("1/tab"), Some(&json!(1)), "the open tab survives");
    // The first block changed kind, so its state no longer applies.
    assert_eq!(local.get("0/flip"), None);
}

fn board(h: &mut Host) -> ViewKey {
    let key = ViewKey::new("hermes-genui", "blocks", "7f3a09bc", Some("s1".into()));
    h.open(key.clone()).unwrap();
    key
}
fn drawn(h: &Host, key: &ViewKey) -> Vec<String> {
    h.render(key)
        .walk()
        .map(|n| format!("{}={}", n.key, n.text))
        .collect()
}
/// Runs the poll loop for `seconds` with every read failing, and returns when each round was sent
/// and every distinct frame drawn.
fn failing_polls(h: &mut Host, key: &ViewKey, seconds: u64) -> (Vec<u64>, Vec<Vec<String>>) {
    let plugin = h.plugin(&key.plugin).unwrap();
    let rpc = h.handle(&key.plugin).unwrap();
    let start = std::time::Instant::now();
    let (mut last, mut sent, mut frames) = (Some(start), vec![], vec![drawn(h, key)]);
    for second in 1..=seconds {
        let now = start + std::time::Duration::from_secs(second);
        let interval = plugin.poll_interval(&h.views[key].view).unwrap();
        if !h.poll_due(key, last, now, interval) {
            continue;
        }
        last = Some(now);
        sent.push(second);
        for effect in plugin.poll(&h.views[key].view, &rpc).unwrap() {
            let Effect::Request { slot, request } = effect else {
                continue;
            };
            let revision = h.start_background(key, &slot, &request).unwrap();
            frames.push(drawn(h, key));
            let failed = Err("plugin_load_failed".into());
            h.finish_revision(key, &scope(), &slot, revision, failed);
            frames.push(drawn(h, key));
        }
    }
    frames.dedup();
    (sent, frames)
}

/// "Could not load blocks" came and went every few seconds over boards that had loaded.
#[test]
fn failed_background_reads_leave_a_loaded_board_as_it_was_and_back_off() {
    let mut h = host();
    let key = board(&mut h);
    let content = json!({"blocks":[{"type":"text","text":"Plan"}],"version":1});
    h.finish(&key, &scope(), "data", Ok(content.clone()));
    h.finish(&key, &scope(), "saved", Ok(json!({"state":{}})));
    let (sent, frames) = failing_polls(&mut h, &key, 200);
    assert_eq!(frames.len(), 1, "the board changed on screen: {frames:?}");
    assert_eq!(sent, [5, 15, 35, 75, 135, 195]);
    h.finish(&key, &scope(), "data", Ok(content));
    assert_eq!(h.views[&key].failures, 0, "one answer restores the pace");
    // An answer that asking again cannot change is still said.
    h.finish(&key, &scope(), "data", Err("board_unavailable".into()));
    assert!(h.views[&key].error.is_some());
}

#[test]
fn a_failed_first_load_shows_one_steady_error_until_an_answer() {
    let mut h = host();
    let key = board(&mut h);
    for slot in ["data", "saved"] {
        h.finish(&key, &scope(), slot, Err("gateway_read_failed".into()));
    }
    let (_, frames) = failing_polls(&mut h, &key, 200);
    assert_eq!(frames.len(), 1, "the error blinked: {frames:?}");
    assert!(
        frames[0]
            .iter()
            .any(|n| n.starts_with("error=Could not load blocks"))
    );
    assert!(frames[0].iter().any(|n| n.starts_with("retry-plugin=")));
    // The saved ticks alone are not the board.
    h.finish(&key, &scope(), "saved", Ok(json!({"state":{}})));
    assert!(h.views[&key].error.is_some());
    let content = json!({"blocks":[{"type":"text","text":"Plan"}],"version":1});
    h.finish(&key, &scope(), "data", Ok(content));
    assert!(h.views[&key].error.is_none());
}

/// Ticks stay locked until the saved state loads, so its quiet retry must ask for it too.
#[test]
fn a_board_whose_saved_state_failed_recovers_without_a_manual_retry() {
    let mut h = host();
    let key = board(&mut h);
    let content = json!({"blocks":[{"type":"text","text":"Plan"}],"version":1});
    h.finish(&key, &scope(), "data", Ok(content));
    h.finish(&key, &scope(), "saved", Err("plugin_load_failed".into()));
    assert!(h.views[&key].error.is_none());
    let slots = |h: &Host| -> Vec<String> {
        let rpc = h.handle("hermes-genui").unwrap();
        let effects = h
            .plugin("hermes-genui")
            .unwrap()
            .poll(&h.views[&key].view, &rpc);
        effects
            .unwrap()
            .into_iter()
            .filter_map(|e| match e {
                Effect::Request { slot, .. } => Some(slot),
                _ => None,
            })
            .collect()
    };
    assert_eq!(slots(&h), ["data", "saved"]);
    h.finish(&key, &scope(), "saved", Ok(json!({"state":{}})));
    assert_eq!(slots(&h), ["data"]);
}

#[test]
fn a_gateway_restart_keeps_loaded_boards_and_another_machine_or_profile_does_not() {
    let mut h = host();
    let key = board(&mut h);
    let content = json!({"blocks":[{"type":"text","text":"Plan"}],"version":1});
    h.finish(&key, &scope(), "data", Ok(content));
    h.finish(&key, &scope(), "saved", Ok(json!({"state":{}})));
    let before = drawn(&h, &key);
    h.disconnect();
    assert_eq!(drawn(&h, &key), before, "offline");
    assert!(h.handle("hermes-genui").is_err());
    // A gateway takes a new instance id every time it starts.
    let next = Scope {
        connection: "restarted".into(),
        epoch: 2,
        ..scope()
    };
    assert!(h.bind(next.clone(), "local".into()));
    assert_eq!(drawn(&h, &key), before, "reconnected");
    // A reply from before the drop no longer counts.
    h.finish(&key, &scope(), "data", Ok(json!({"blocks":[]})));
    assert_eq!(drawn(&h, &key), before);
    h.disconnect();
    assert!(!h.bind(next, "https://elsewhere\n/home".into()));
    assert!(h.views.is_empty());
}
