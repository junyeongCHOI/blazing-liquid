//! What `Template::variables` leaves out must make no difference to any template.
use blazing_liquid::{Arena, Options, Template};
use std::collections::BTreeSet;

const NAMES: [&str; 5] = ["a", "b", "c", "l", "forloop"];

struct Random(u64);
impl Random {
    fn next(&mut self, n: usize) -> usize {
        self.0 ^= self.0 << 13;
        self.0 ^= self.0 >> 7;
        self.0 ^= self.0 << 17;
        (self.0 >> 20) as usize % n
    }
    fn name(&mut self) -> &'static str {
        NAMES[self.next(NAMES.len())]
    }
    fn value(&mut self) -> String {
        let (a, b) = (self.name(), self.name());
        match self.next(8) {
            0 => "1".into(),
            1 => format!("self.{a}"),
            2 => format!("self['{a}']"),
            3 => format!("{a}[{b}]"),
            4 => format!("(1..{a})"),
            _ => a.into(),
        }
    }
    fn output(&mut self) -> String {
        let (a, b) = (self.value(), self.value());
        match self.next(3) {
            0 => format!("{a} | default: {b}"),
            1 => format!("{a} | append: {b}"),
            _ => a,
        }
    }
    fn body(&mut self, depth: usize) -> String {
        (0..self.next(4) + 1).map(|_| self.node(depth)).collect()
    }
    fn node(&mut self, depth: usize) -> String {
        let (name, value, output) = (self.name(), self.value(), self.output());
        let kind = self.next(if depth == 0 { 6 } else { 13 });
        if kind < 6 {
            return match kind {
                0 => format!("{{% assign {name} = {output} %}}"),
                1 => format!("{{% increment {name} %}}"),
                2 => format!("{{% cycle {name}: {value}, 'x' %}}"),
                _ => format!("{{{{ {output} }}}},"),
            };
        }
        let (x, y) = (self.body(depth - 1), self.body(depth - 1));
        let (left, right) = (self.value(), self.value());
        match kind {
            6 => format!("{{% if {left} == {right} %}}{x}{{% elsif {value} %}}{y}{{% endif %}}"),
            7 => format!("{{% unless {left} %}}{x}{{% else %}}{y}{{% endunless %}}"),
            8 => format!("{{% case {left} %}}{{% when {right}, 1 %}}{x}{{% else %}}{y}{{% endcase %}}"),
            9 => format!("{{% for {name} in {left} limit: {right} %}}{x}{{% break %}}{{% else %}}{y}{{% endfor %}}"),
            10 => format!("{{% tablerow {name} in {left} limit: {right} %}}{x}{{% endtablerow %}}{y}"),
            11 => format!("{{% capture {name} %}}{x}{{% endcapture %}}"),
            _ => format!("{{% ifchanged %}}{x}{{% endifchanged %}}"),
        }
    }
}

#[test]
fn what_is_left_out_makes_no_difference() {
    let mut r = Random(std::time::UNIX_EPOCH.elapsed().unwrap().as_nanos() as u64 | 1);
    let (mut arena, mut compared) = (Arena::new(), 0);
    for _ in 0..10_000 {
        let source = r.body(3);
        let t = Template::parse(&source).unwrap();
        let names: BTreeSet<_> = t.variables().into_iter().collect();
        let all: Vec<_> = NAMES
            .iter()
            .map(|n| (*n, ["null", "1", "2", "\"s\"", "[]", "[3, \"t\"]", "{\"1\": 4}"][r.next(7)]))
            .collect();
        let json = |all: &[(&str, &str)]| {
            format!("{{{}}}", all.iter().map(|(k, v)| format!("\"{k}\": {v}")).collect::<Vec<_>>().join(", "))
        };
        let listed: Vec<_> = all.iter().copied().filter(|d| names.contains(d.0)).collect();
        let (whole, part) = (json(&all), json(&listed));
        let opts = Options { strict_errors: true, ..Default::default() };
        // An assignment that fails leaves its variable to the data.
        if !names.contains("self")
            && listed.len() < all.len()
            && let Ok(want) = t.render(&arena, arena.json(&whole).unwrap(), &opts)
        {
            compared += 1;
            let got = t.render(&arena, arena.json(&part).unwrap(), &opts);
            assert_eq!(got.ok(), Some(want), "{source}\n{names:?} of {whole}");
        }
        arena.reset();
    }
    assert!(compared > 1_000, "only {compared}");
}
