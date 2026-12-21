//! Bounded arithmetic grammar shared by calculator and simulation blocks.
use super::*;
use std::collections::BTreeMap;
#[derive(Debug)]
enum Expr {
    Number(f64),
    Name(String),
    Neg(Box<Expr>),
    Binary(String, Box<Expr>, Box<Expr>),
    Call(String, Vec<Expr>),
}
struct Parser<'a> {
    s: &'a [u8],
    at: usize,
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
    fn expr(&mut self, min: u8) -> Result<Expr, ()> {
        if self.fuel == 0 {
            return Err(());
        }
        self.fuel -= 1;
        self.ws();
        let mut left = if self.take(b'-') {
            Expr::Neg(Box::new(self.expr(4)?))
        } else if self.take(b'+') {
            self.expr(4)?
        } else if self.take(b'(') {
            let n = self.expr(0)?;
            if !self.take(b')') {
                return Err(());
            }
            n
        } else {
            let start = self.at;
            let number = self
                .s
                .get(self.at)
                .is_some_and(|b| b.is_ascii_digit() || *b == b'.');
            if number {
                while self
                    .s
                    .get(self.at)
                    .is_some_and(|c| c.is_ascii_digit() || *c == b'.')
                {
                    self.at += 1;
                }
                if self
                    .s
                    .get(self.at)
                    .is_some_and(|c| *c == b'e' || *c == b'E')
                {
                    self.at += 1;
                    if self
                        .s
                        .get(self.at)
                        .is_some_and(|c| *c == b'+' || *c == b'-')
                    {
                        self.at += 1;
                    }
                    while self.s.get(self.at).is_some_and(u8::is_ascii_digit) {
                        self.at += 1;
                    }
                }
                Expr::Number(
                    std::str::from_utf8(&self.s[start..self.at])
                        .map_err(|_| ())?
                        .parse()
                        .map_err(|_| ())?,
                )
            } else {
                while self
                    .s
                    .get(self.at)
                    .is_some_and(|c| c.is_ascii_alphanumeric() || *c == b'_')
                {
                    self.at += 1;
                }
                if start == self.at {
                    return Err(());
                }
                let token = std::str::from_utf8(&self.s[start..self.at])
                    .map_err(|_| ())?
                    .to_owned();
                if self.take(b'(') {
                    let mut args = vec![];
                    if !self.take(b')') {
                        loop {
                            args.push(self.expr(0)?);
                            if args.len() > 10 {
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
                    Expr::Call(token, args)
                } else {
                    Expr::Name(token)
                }
            }
        };
        loop {
            self.ws();
            let Some(&op) = self.s.get(self.at) else {
                break;
            };
            let prec = match op {
                b'<' | b'>' | b'=' | b'!' => 1,
                b'+' | b'-' => 2,
                b'*' | b'/' => 3,
                b'^' => 4,
                _ => break,
            };
            if prec < min {
                break;
            }
            self.at += 1;
            let mut token = (op as char).to_string();
            if matches!(op, b'<' | b'>' | b'=' | b'!') && self.s.get(self.at) == Some(&b'=') {
                token.push('=');
                self.at += 1;
            }
            if matches!(token.as_str(), "=" | "!") {
                return Err(());
            }
            let right = self.expr(if op == b'^' { prec } else { prec + 1 })?;
            left = Expr::Binary(token, Box::new(left), Box::new(right));
        }
        Ok(left)
    }
}
fn eval(e: &Expr, vars: &BTreeMap<String, f64>, fuel: &mut usize) -> Option<f64> {
    if *fuel == 0 {
        return None;
    }
    *fuel -= 1;
    let n = match e {
        Expr::Number(n) => *n,
        Expr::Name(n) => *vars.get(n)?,
        Expr::Neg(n) => -eval(n, vars, fuel)?,
        Expr::Binary(op, a, b) => {
            let a = eval(a, vars, fuel)?;
            let b = eval(b, vars, fuel)?;
            match op.as_str() {
                "+" => a + b,
                "-" => a - b,
                "*" => a * b,
                "/" if b != 0. => a / b,
                "^" => a.powf(b),
                "<" => u8::from(a < b) as f64,
                "<=" => u8::from(a <= b) as f64,
                ">" => u8::from(a > b) as f64,
                ">=" => u8::from(a >= b) as f64,
                "==" => u8::from(a == b) as f64,
                "!=" => u8::from(a != b) as f64,
                _ => return None,
            }
        }
        Expr::Call(name, args) if name == "if" && args.len() == 3 => {
            let at = if eval(&args[0], vars, fuel)? != 0. {
                1
            } else {
                2
            };
            eval(&args[at], vars, fuel)?
        }
        Expr::Call(name, args) => {
            let a: Option<Vec<_>> = args.iter().map(|e| eval(e, vars, fuel)).collect();
            helper(name, &a?, fuel)?
        }
    };
    n.is_finite().then_some(n)
}
fn helper(name: &str, a: &[f64], fuel: &mut usize) -> Option<f64> {
    let n = match (name, a) {
        ("min", a) if !a.is_empty() => a.iter().copied().reduce(f64::min)?,
        ("max", a) if !a.is_empty() => a.iter().copied().reduce(f64::max)?,
        ("abs", [x]) => x.abs(),
        ("floor", [x]) => x.floor(),
        ("ceil", [x]) => x.ceil(),
        ("clamp", [x, low, high]) if low <= high => x.clamp(*low, *high),
        // Floored like Python's %: the sign follows the divisor, so mod(-1, 3) is 2.
        ("mod", [a, b]) if *b != 0. => a - b * (a / b).floor(),
        ("round", [x]) => x.round(),
        ("round", [x, d]) => {
            let p = 10f64.powf(d.round());
            (x * p).round() / p
        }
        ("pct", [a, b]) if *b != 0. => a / b * 100.,
        ("emi", [p, r, n]) if *n > 0. && *n <= 100. => {
            let m = r / 1200.;
            let months = n * 12.;
            if m == 0. {
                p / months
            } else {
                p * m * (1. + m).powf(months) / ((1. + m).powf(months) - 1.)
            }
        }
        ("sip" | "sip_value", [m, r, y]) if *y >= 0. && *y <= 100. => {
            let i = r / 1200.;
            let n = y * 12.;
            if i == 0. {
                m * n
            } else {
                m * ((1. + i).powf(n) - 1.) / i * (1. + i)
            }
        }
        ("balance", [p, r, n, y]) => {
            if *y <= 0. {
                *p
            } else if y >= n {
                0.
            } else {
                let m = r / 1200.;
                let pay = helper("emi", &[*p, *r, *n], fuel)?;
                if m == 0. {
                    (p - pay * y * 12.).max(0.)
                } else {
                    (p * (1. + m).powf(y * 12.) - pay * ((1. + m).powf(y * 12.) - 1.) / m).max(0.)
                }
            }
        }
        ("principal_paid", [p, _, _, _]) => p - helper("balance", a, fuel)?,
        ("interest_paid", [p, r, n, y]) => {
            helper("emi", &[*p, *r, *n], fuel)? * y.clamp(0., *n) * 12.
                - (p - helper("balance", a, fuel)?)
        }
        ("prepay_years" | "prepay_interest", [p, r, n, extra])
            if *extra >= 0. && *n > 0. && *n <= 100. =>
        {
            let monthly = helper("emi", &[*p, *r, *n], fuel)?;
            let mut owed = *p;
            let mut interest = 0.;
            let mut months = 0;
            while owed > 0.005 && months < (n * 12.).ceil() as usize {
                if *fuel == 0 {
                    return None;
                }
                *fuel -= 1;
                months += 1;
                let cost = owed * r / 1200.;
                interest += cost;
                owed = (owed + cost - monthly).max(0.);
                if months % 12 == 0 {
                    owed = (owed - extra).max(0.);
                }
            }
            if name == "prepay_years" {
                months as f64 / 12.
            } else {
                interest
            }
        }
        _ => return None,
    };
    n.is_finite().then_some(n)
}
pub fn evaluate(s: &str, vars: &BTreeMap<String, f64>) -> Option<f64> {
    if s.len() > 2048 {
        return None;
    }
    let mut p = Parser {
        s: s.as_bytes(),
        at: 0,
        fuel: 256,
    };
    let e = p.expr(0).ok()?;
    p.ws();
    if p.at != p.s.len() {
        return None;
    }
    eval(&e, vars, &mut 5000)
}
// Match the reference calculator/form readers' 1/2/5 step and float-dust policy.
pub(super) fn slider_step(field: &Value, min: f64, max: f64) -> f64 {
    if let Some(step) = field["step"].as_f64().filter(|n| n.is_finite() && *n > 0.) {
        return step;
    }
    let rough = (max - min) / 100.;
    if rough <= 0. || !rough.is_finite() {
        return 1.;
    }
    let power = 10f64.powf(rough.log10().floor());
    let scaled = rough / power;
    power
        * if scaled < 1.5 {
            1.
        } else if scaled < 3.5 {
            2.
        } else if scaled < 7.5 {
            5.
        } else {
            10.
        }
}
pub(super) fn on_step(n: f64, min: f64, max: f64, step: f64) -> f64 {
    let snapped = (min + ((n.clamp(min, max) - min) / step).round() * step).min(max);
    let decimals = |n: f64| {
        n.to_string()
            .split_once('.')
            .map(|(_, tail)| tail.len())
            .unwrap_or(0)
    };
    let factor = 10f64.powi(decimals(step).max(decimals(min)).min(16) as i32);
    (snapped * factor).round() / factor
}
pub(super) fn draw(b: &Value, path: &str, view: &View) -> Node {
    let mut vars: BTreeMap<String, f64> = b["values"]
        .as_object()
        .into_iter()
        .flatten()
        .filter_map(|(k, v)| v.as_f64().map(|n| (k.clone(), n)))
        .collect();
    let mut root = Node::new(path, Kind::Card, "").children([Node::new(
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
        let n = on_step(n, min, max.max(min), slider_step(input, min, max));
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
            .unwrap_or(value(&b["t"], &["to"], 30.))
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
        let time = word(&b["t"], &["name"]);
        let curve = json!({"kind":"line","unit":b["unit"],"title":format!("{} over time",title(b)),"x":{"name":time,"from":0,"to":value(&b["t"],&["to"],30.),"step":value(&b["t"],&["step"],1.)},"series":list(&b["view"],&["piles"])});
        root.children
            .push(sample_chart(&curve, &format!("{path}/simulation"), &vars));
        for (i, pile) in list(&b["view"], &["piles"]).iter().enumerate() {
            root.children
                .push(output(pile, &format!("{path}/pile/{i}"), &vars));
        }
    } else {
        for (i, o) in list(b, &["outputs", "results"]).iter().take(6).enumerate() {
            let mut out = output(o, &format!("{path}/output/{i}"), &vars);
            // The first result is the answer the tool exists for.
            if let Kind::Readout { big, .. } = &mut out.kind {
                *big = i == 0;
            }
            root.children.push(out);
        }
    }
    if b["chart"].is_object() {
        root.children
            .push(sample_chart(&b["chart"], &format!("{path}/chart"), &vars));
    }
    root
}
fn reading(value: &Value, vars: &BTreeMap<String, f64>) -> Option<f64> {
    value
        .as_f64()
        .or_else(|| value.as_str().and_then(|s| evaluate(s, vars)))
}
fn sample_chart(chart: &Value, key: &str, vars: &BTreeMap<String, f64>) -> Node {
    let x = &chart["x"];
    let name = word(x, &["name"]);
    let from = reading(&x["from"], vars).unwrap_or(0.);
    let to = reading(&x["to"], vars).unwrap_or(from);
    let step = reading(&x["step"], vars).filter(|n| *n > 0.).unwrap_or(1.);
    let count = (((to - from) / step).floor() + 1.).clamp(0., 500.) as usize;
    let samples: Vec<_> = (0..count).map(|i| from + i as f64 * step).collect();
    let series = list(chart, &["series"])
        .iter()
        .take(8)
        .map(|s| Series {
            name: series_label(s, chart),
            values: samples
                .iter()
                .map(|n| {
                    let mut vars = vars.clone();
                    vars.insert(name.clone(), *n);
                    evaluate(&word(s, &["formula", "expr"]), &vars)
                })
                .collect(),
            x: vec![],
        })
        .collect();
    Node::new(key, Kind::Column, "").children([Node::new(
        format!("{key}/plot"),
        Kind::Chart {
            kind: word(chart, &["kind"]),
            labels: samples.iter().map(|n| format!("{n}")).collect(),
            series,
            unit: String::new(),
        },
        title(chart),
    )])
}
fn output(o: &Value, key: &str, vars: &BTreeMap<String, f64>) -> Node {
    let unit = text(&o["unit"]);
    let (prefix, suffix) = split_unit(&unit);
    let value = evaluate(&word(o, &["formula", "expr", "value"]), vars);
    Node::new(
        key,
        Kind::Readout {
            label: named(o),
            value,
            prefix,
            unit: suffix,
            decimals: 2,
            big: false,
        },
        format!(
            "{}: {} {}",
            named(o),
            value
                .map(|n| format!("{n:.2}"))
                .unwrap_or_else(|| "No data".into()),
            unit
        ),
    )
}
