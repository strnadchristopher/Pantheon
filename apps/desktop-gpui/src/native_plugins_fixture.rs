//! Compiled parity probes. Only built with plugin-parity (or library tests),
//! and still require the owning gateway inventory to activate.
use hermes_native_plugin::*;
use serde_json::{Value, json};
pub struct ParityBlock;
pub struct Probe;
const BLOCK_CONTRIBUTIONS: &[Contribution] = &[Contribution::new(
    "parity",
    "Parity transcript block",
    Area::Directive,
)];
const PROBE_CONTRIBUTIONS: &[Contribution] = &[
    Contribution::new("page", "Probe page", Area::Page),
    Contribution::new("workspace", "Probe: open workspace", Area::Command).opens(
        "workspace",
        true,
        false,
    ),
];
impl Plugin for ParityBlock {
    fn id(&self) -> &'static str {
        "parity-block"
    }
    fn name(&self) -> &'static str {
        "Parity transcript block"
    }
    fn contributions(&self) -> &'static [Contribution] {
        BLOCK_CONTRIBUTIONS
    }
    fn load(&self, _: &View, _: &ScopedRpc) -> Result<Vec<Effect>, String> {
        Ok(vec![])
    }
    fn render(&self, v: &View) -> Node {
        let n = v
            .local
            .get("activations")
            .and_then(Value::as_u64)
            .unwrap_or(0);
        Node::new("parity", Kind::Column, "").children([
            Node::button("activate", "Increment fixture", "increment", Value::Null),
            Node::text("count", format!("Activations: {n}")),
        ])
    }
    fn act(&self, v: &View, a: &Action, _: &ScopedRpc) -> Result<Vec<Effect>, String> {
        if a.name != "increment" {
            return Err("Unknown fixture action".into());
        }
        Ok(vec![local(
            "activations",
            json!(
                v.local
                    .get("activations")
                    .and_then(Value::as_u64)
                    .unwrap_or(0)
                    + 1
            ),
        )])
    }
}
impl Plugin for Probe {
    fn id(&self) -> &'static str {
        "contract-probe"
    }
    fn name(&self) -> &'static str {
        "Contract probe"
    }
    fn contributions(&self) -> &'static [Contribution] {
        PROBE_CONTRIBUTIONS
    }
    fn load(&self, _: &View, _: &ScopedRpc) -> Result<Vec<Effect>, String> {
        Ok(vec![])
    }
    fn render(&self, v: &View) -> Node {
        Node::new("probe", Kind::Column, "").children([
            Node::new(
                "title",
                Kind::Heading,
                if v.surface == "workspace" {
                    "Probe workspace"
                } else {
                    "Probe page"
                },
            ),
            Node::text("content", "Native plugin contribution mounted"),
        ])
    }
    fn act(&self, _: &View, _: &Action, _: &ScopedRpc) -> Result<Vec<Effect>, String> {
        Err("No fixture actions".into())
    }
}
