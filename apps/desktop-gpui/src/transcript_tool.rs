//! Typed presentation of tool payloads. Copy always retains the complete source.
use serde_json::Value;

pub fn parse(source: &str) -> Value {
    serde_json::from_str(source).unwrap_or_else(|_| Value::String(source.into()))
}

pub fn raw(args: &str, result: &str) -> String {
    serde_json::to_string_pretty(
        &serde_json::json!({"arguments": parse(args), "result": parse(result)}),
    )
    .unwrap_or_default()
}

pub fn summary(args: &str, result: &str) -> String {
    let args = parse(args);
    let result = parse(result);
    let primary = ["command", "query", "pattern", "path", "file_path", "url"]
        .iter()
        .find_map(|key| args[*key].as_str())
        .unwrap_or("");
    let mut text = primary.split_whitespace().collect::<Vec<_>>().join(" ");
    if let Some(code) = result["exit_code"].as_i64() {
        text.push_str(&format!(" · exit {code}"));
    } else if let Some(hits) = result["matches"]
        .as_array()
        .or_else(|| result["results"].as_array())
        .or_else(|| result["hits"].as_array())
    {
        text.push_str(&format!(" · {} hits", hits.len()));
    }
    text.trim_start_matches(" · ").chars().take(180).collect()
}

pub fn error(result: &str) -> String {
    let value = parse(result);
    ["error", "stderr", "message"]
        .iter()
        .find_map(|key| value[*key].as_str())
        .or_else(|| value.as_str())
        .unwrap_or("Tool failed. Expand for details.")
        .lines()
        .next()
        .unwrap_or("Tool failed")
        .chars()
        .take(200)
        .collect()
}

pub fn language(key: &str, path: Option<&str>) -> Option<&'static str> {
    match key {
        "command" | "cmd" => Some("sh"),
        "diff" | "patch" => Some("diff"),
        "content" | "file_content" | "new_string" | "old_string" => Some(
            match path.and_then(|path| path.rsplit('.').next()).unwrap_or("") {
                "rs" => "rust",
                "py" => "python",
                "js" | "jsx" => "javascript",
                "ts" | "tsx" => "typescript",
                "json" => "json",
                "sh" => "sh",
                "md" => "markdown",
                _ => "text",
            },
        ),
        _ => None,
    }
}

pub fn bounded(text: &str, all: bool) -> (String, bool) {
    let limit = if all { 524_288 } else { 16_384 };
    let end = text
        .char_indices()
        .nth(limit)
        .map_or(text.len(), |(i, _)| i);
    (text[..end].into(), end < text.len())
}

/// Live output is addressed by call identity and cannot revive a terminal row.
pub fn append_output(messages: &mut [crate::wire::Message], payload: &Value) -> bool {
    let Some(id) = payload["tool_id"].as_str() else {
        return false;
    };
    let Some(text) = payload["chunk"]
        .as_str()
        .or_else(|| payload["text"].as_str())
        .or_else(|| payload["message"].as_str())
    else {
        return false;
    };
    let Some(row) = messages.iter_mut().find(|m| {
        m.tool_call_id.as_deref() == Some(id) && m.tool_status.as_deref() == Some("running")
    }) else {
        return false;
    };
    let content = row.text.get_or_insert_with(String::new);
    content.push_str(text);
    if payload["message"].is_string() {
        content.push('\n');
    }
    true
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn live_output_updates_only_its_running_call() {
        let mut rows = vec![crate::wire::Message::plain("tool", String::new())];
        rows[0].tool_call_id = Some("call".into());
        rows[0].tool_status = Some("running".into());
        assert!(!append_output(
            &mut rows,
            &serde_json::json!({"tool_id":"other", "chunk":"ignored"})
        ));
        assert!(append_output(
            &mut rows,
            &serde_json::json!({"tool_id":"call", "chunk":"Checking…"})
        ));
        assert!(append_output(
            &mut rows,
            &serde_json::json!({"tool_id":"call", "message":"ready"})
        ));
        assert_eq!(rows[0].text(), "Checking…ready\n");
        rows[0].tool_status = Some("done".into());
        assert!(!append_output(
            &mut rows,
            &serde_json::json!({"tool_id":"call", "chunk":"late"})
        ));
    }

    #[test]
    fn json_preserves_types_and_unescapes_strings() {
        let value = parse(
            r#"{"command":"printf 'hello\\n'","output":"first\nsecond","exit_code":0,"ok":true,"empty":null,"nested":{"hits":[1,2]}}"#,
        );
        assert_eq!(value["output"], "first\nsecond");
        assert!(value["ok"].is_boolean());
        assert!(value["empty"].is_null());
        assert_eq!(value["nested"]["hits"].as_array().unwrap().len(), 2);
        assert!(raw("{}", &value.to_string()).contains("\"exit_code\": 0"));
        assert_eq!(
            parse("live partial output"),
            Value::String("live partial output".into())
        );
    }
    #[test]
    fn summaries_and_languages_are_tool_specific() {
        assert_eq!(
            summary(r#"{"command":"cargo check"}"#, r#"{"exit_code":1}"#),
            "cargo check · exit 1"
        );
        assert_eq!(
            summary(r#"{"query":"needle","path":"src/"}"#, r#"{"hits":[{},{}]}"#),
            "needle · 2 hits"
        );
        assert_eq!(language("content", Some("src/main.rs")), Some("rust"));
        assert_eq!(language("patch", None), Some("diff"));
        assert_eq!(
            error(r#"{"error":"Permission denied\nDetails"}"#),
            "Permission denied"
        );
    }
    #[test]
    fn bounded_output_retains_unicode_and_show_all_recovers_more() {
        let text = "é".repeat(20_000);
        let (preview, clipped) = bounded(&text, false);
        assert!(clipped);
        assert_eq!(preview.chars().count(), 16_384);
        assert_eq!(bounded(&text, true), (text, false));
    }
}
