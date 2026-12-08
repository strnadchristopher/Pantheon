//! Bounded expression interpreter. Never executes Rust/Python/JavaScript from a board.
use super::*;
use std::collections::BTreeMap;
struct Parser<'a> {
    s: &'a [u8],
    at: usize,
    vars: &'a BTreeMap<String, f64>,
    fuel: usize,
}
impl Parser<'_> {
    fn ws(&mut self) {
        while self.s.get(self.at).is_some_and(u8::is_ascii_whitespace) {
            self.at += 1;
        }
    }
    fn take(&mut self, c: u8) -> bool {
        self.ws();
        if self.s.get(self.at) == Some(&c) {
            self.at += 1;
            true
        } else {
            false
        }
    }
    fn expr(&mut self, min: u8) -> Result<f64, ()> {
        if self.fuel == 0 {
            return Err(());
        }
        self.fuel -= 1;
        self.ws();
        let mut left = if self.take(b'-') {
            -self.expr(4)?
        } else if self.take(b'+') {
            self.expr(4)?
        } else if self.take(b'(') {
            let n = self.expr(0)?;
            if !self.take(b')') {
                return Err(());
            }
            n
        } else {
            self.ws();
            let start = self.at;
            while self
                .s
                .get(self.at)
                .is_some_and(|c| c.is_ascii_alphanumeric() || *c == b'_' || *c == b'.')
            {
                self.at += 1;
            }
            if start == self.at {
                return Err(());
            }
            let token = std::str::from_utf8(&self.s[start..self.at]).map_err(|_| ())?;
            if let Ok(n) = token.parse::<f64>() {
                n
            } else if self.take(b'(') {
                let mut args = vec![];
                if !self.take(b')') {
                    loop {
                        args.push(self.expr(0)?);
                        if args.len() > 8 {
                            return Err(());
                        }
                        if self.take(b')') {
                            break;
                        }
                        if !self.take(b',') {
                            return Err(());
                        }
                    }
                }
                helper(token, &args)?
            } else {
                *self.vars.get(token).ok_or(())?
            }
        };
        loop {
            self.ws();
            let Some(&op) = self.s.get(self.at) else {
                break;
            };
            let prec = match op {
                b'+' | b'-' => 1,
                b'*' | b'/' => 2,
                b'^' => 3,
                _ => break,
            };
            if prec < min {
                break;
            }
            self.at += 1;
            let right = self.expr(if op == b'^' { prec } else { prec + 1 })?;
            left = match op {
                b'+' => left + right,
                b'-' => left - right,
                b'*' => left * right,
                b'/' => left / right,
                b'^' => left.powf(right),
                _ => unreachable!(),
            };
        }
        if left.is_finite() { Ok(left) } else { Err(()) }
    }
}
fn helper(name: &str, a: &[f64]) -> Result<f64, ()> {
    let n = match (name, a) {
        ("min", [x, y]) => x.min(*y),
        ("max", [x, y]) => x.max(*y),
        ("abs", [x]) => x.abs(),
        ("round", [x]) => x.round(),
        ("floor", [x]) => x.floor(),
        ("ceil", [x]) => x.ceil(),
        ("sqrt", [x]) => x.sqrt(),
        ("pow", [x, y]) => x.powf(*y),
        ("log", [x]) => x.ln(),
        ("exp", [x]) => x.exp(),
        ("emi", [p, r, n]) => {
            let m = r / 1200.;
            let months = n * 12.;
            if m == 0. {
                p / months
            } else {
                p * m * (1. + m).powf(months) / ((1. + m).powf(months) - 1.)
            }
        }
        ("balance", [p, r, n, y]) => {
            let m = r / 1200.;
            let pay = helper("emi", &[*p, *r, *n])?;
            if m == 0. {
                (p - pay * y * 12.).max(0.)
            } else {
                (p * (1. + m).powf(y * 12.) - pay * ((1. + m).powf(y * 12.) - 1.) / m).max(0.)
            }
        }
        ("interest_paid", [p, r, n, y]) => {
            helper("emi", &[*p, *r, *n])? * y * 12. - (p - helper("balance", a)?)
        }
        _ => return Err(()),
    };
    if n.is_finite() { Ok(n) } else { Err(()) }
}
pub fn evaluate(s: &str, vars: &BTreeMap<String, f64>) -> Option<f64> {
    if s.len() > 2048 {
        return None;
    }
    let mut p = Parser {
        s: s.as_bytes(),
        at: 0,
        vars,
        fuel: 256,
    };
    let n = p.expr(0).ok()?;
    p.ws();
    (p.at == p.s.len()).then_some(n)
}
pub(super) fn draw(b: &Value, path: &str, view: &View) -> Node {
    let mut vars: BTreeMap<String, f64> = b["values"]
        .as_object()
        .into_iter()
        .flatten()
        .filter_map(|(k, v)| v.as_f64().map(|n| (k.clone(), n)))
        .collect();
    let mut root = Node::new(path, Kind::Column, "").children([Node::new(
        format!("{path}/title"),
        Kind::Heading,
        title(b),
    )]);
    for (i, input) in list(b, &["inputs", "sliders"]).iter().take(6).enumerate() {
        let id = word(input, &["id", "name", "key"]);
        let key = format!("{path}/input/{id}");
        let min = value(input, &["min"], 0.);
        let max = value(input, &["max"], 100.);
        let n = view
            .local
            .get(&key)
            .and_then(|v| {
                v.as_f64()
                    .or_else(|| v.as_str().and_then(|s| s.parse().ok()))
            })
            .unwrap_or(value(input, &["value", "default"], min))
            .clamp(min, max.max(min));
        vars.insert(id, n);
        root.children.push(
            Node::new(
                format!("{path}/input/{i}"),
                Kind::Input {
                    value: n.to_string(),
                    multiline: false,
                },
                named(input),
            )
            .action("select", json!({"key":key})),
        );
    }
    if b["type"] == "simulate" {
        let name = word(&b["t"], &["name"]);
        let key = format!("{path}/time");
        let t = view
            .local
            .get(&key)
            .and_then(|v| {
                v.as_f64()
                    .or_else(|| v.as_str().and_then(|s| s.parse().ok()))
            })
            .unwrap_or(0.)
            .clamp(0., value(&b["t"], &["to"], 30.));
        vars.insert(name, t);
        root.children.push(
            Node::new(
                format!("{path}/time"),
                Kind::Input {
                    value: t.to_string(),
                    multiline: false,
                },
                "Time",
            )
            .action("select", json!({"key":key})),
        );
        for (i, pile) in list(&b["view"], &["piles"]).iter().enumerate() {
            root.children
                .push(output(pile, &format!("{path}/pile/{i}"), &vars));
        }
    } else {
        for (i, o) in list(b, &["outputs", "results"]).iter().take(6).enumerate() {
            root.children
                .push(output(o, &format!("{path}/output/{i}"), &vars));
        }
    }
    root
}
fn output(o: &Value, key: &str, vars: &BTreeMap<String, f64>) -> Node {
    Node::new(
        key,
        Kind::Metric,
        format!(
            "{}: {} {}",
            named(o),
            evaluate(&word(o, &["formula", "expr", "value"]), vars)
                .map(|n| format!("{n:.2}"))
                .unwrap_or_else(|| "No data".into()),
            text(&o["unit"])
        ),
    )
}
