//! Templates and data made to crash the engine or to use far more than they should.
use blazing_liquid::{Arena, Limits, Options, Template};
use std::time::{Duration, Instant};

const LIMITS: Limits = Limits {
    render_length: 100_000,
    render_score: 100_000,
    assign_score: 100_000,
    cumulative_render_score: 100_000,
    cumulative_assign_score: 100_000,
};
fn render(source: &str, data: &str, opts: &Options) -> String {
    let arena = Arena::new();
    match Template::parse(source) {
        Ok(t) => t.render(&arena, arena.json(data).unwrap(), opts).unwrap(),
        Err(e) => e.to_string(),
    }
}
/// Every one of these took seconds to minutes. The bound is generous, for slow machines.
fn quick<T>(name: &str, f: impl FnOnce() -> T) -> T {
    let start = Instant::now();
    let r = f();
    let bound = if cfg!(debug_assertions) { 20 } else { 2 };
    assert!(start.elapsed() < Duration::from_secs(bound), "{name}: {:?}", start.elapsed());
    r
}

#[test]
fn signs_without_digits() {
    for s in ["{{ a['][-]'] }}", "{{ a['][-'] }}", "{{ a[-] }}", "{{ - }}", "{{ -. }}", "{{ (-..-) }}"] {
        render(s, "{}", &Options::default());
    }
}

#[test]
fn parsing_takes_linear_time() {
    let parse = |name: &str, s: String| quick(name, || Template::parse(&s).map(|_| ()).map_err(|e| e.to_string()));
    let _ = parse("blank lines", format!("{{% liquid {} echo a %}}", "\n".repeat(400_000)));
    let _ = parse("open tags in a comment", "{% comment %}".to_string() + &"{%".repeat(400_000));
    let _ = parse("open tags in raw", "{% raw %}".to_string() + &"{%".repeat(400_000));
    let _ = parse("open tags in variables", "{{ {%".repeat(400_000));
    parse("variables", (0..100_000).map(|i| format!("{{{{v{i}}}}}")).collect()).unwrap();
    let args: String = (0..50_000).map(|i| format!(", k{i}: 1")).collect();
    let _ = parse("named arguments", format!("{{{{ a | default: 1{args} }}}}"));
    let _ = parse("attributes", format!("{{% render 'p'{args} %}}"));
}

#[test]
fn names_beyond_the_first_few() {
    let set: String = (0..200).map(|i| format!("{{% assign v{i} = {i} %}}")).collect();
    let get: String = (0..200).map(|i| format!("{{{{ v{i} }}}},")).collect();
    let want: String = (0..200).map(|i| format!("{i},")).collect();
    assert_eq!(render(&(set + &get), "{}", &Options::default()), want);
}

#[test]
fn rounding_drops_digits() {
    let opts = Options { limits: LIMITS, ..Default::default() };
    let long = format!(r#"{{"v": "1.{}1", "n": "-1.{}1"}}"#, "0".repeat(400_000), "0".repeat(400_000));
    let source = "{{ v | ceil }} {{ v | floor }} {{ v | round }} {{ n | ceil }} {{ n | floor }} {{ n | round }}";
    assert_eq!(quick("long decimals", || render(source, &long, &opts)), "2 1 1 -1 -2 -1");
    let source =
        "{{ 1 | round: -100000000 }} {{ 15 | round: -1 }} {{ -15 | round: -1 }} {{ 1 | round: -9223372036854775807 }}";
    assert_eq!(quick("many places", || render(source, "{}", &opts)), "0 20 -20 0");
}

#[test]
fn limits_apply_before_the_work_is_done() {
    let opts = Options { limits: LIMITS, ..Default::default() };
    let grow = |filter: &str, n| format!("{{% assign x = 'a' {} %}}{{{{ x | size }}}}", filter.repeat(n));
    let data = format!(r#"{{"a": [{}1]}}"#, "1,".repeat(1_000_000));
    let slow = "{% for i in (1..1000) %}{% for x in a %}{% endfor %}{% endfor %}";
    for (name, s) in [
        ("replace", grow("| replace: 'a', 'aaaaaaaaaa'", 12)),
        ("replace empty", grow("| replace: '', 'aaaaaaaaaa'", 12)),
        ("split and join", grow("| append: 'aaaaaaaaa' | split: '' | join: 'aaaaaaaaaa'", 12)),
        ("empty loop", slow.to_string()),
        ("empty table", slow.replace("for x", "tablerow x").replacen("endfor", "endtablerow", 1)),
        ("range", "{% assign x = (1..16000000) | reverse %}{{ x | size }}".to_string()),
    ] {
        let out = quick(name, || render(&s, &data, &opts));
        assert!(out.contains("Memory limits exceeded"), "{name}: {out:.200}");
    }
    // Intermediate results may be larger than the output.
    let small = Options { limits: Limits { render_length: 100, ..Limits::NONE }, ..Default::default() };
    let s = "{% assign x = 'a' | replace: 'a', 'aaaaaaaaaa' | replace: 'a', 'bbbbbbbbbbbbbbbbbbbb' %}{{ x | size }}";
    assert_eq!(render(s, "{}", &small), "200");
}

#[test]
fn uniq_compares_little() {
    let list: String = (0..60_000).map(|i| format!(r#"{{"id": {}, "t": "x"}},"#, i % 50_000)).collect();
    let data = format!(r#"{{"a": [{}{{"t": "x", "id": 0.0}}], "b": [1, 1.0, [1], "1", true, true]}}"#, list);
    assert_eq!(quick("uniq", || render("{{ a | uniq | size }}", &data, &Options::default())), "50000");
    // A float is never the same as an integer, not even beyond 64 bits.
    let big = r#"{"a": [10000000000000000000, 1e19, 10000000000000000000, 1e19]}"#;
    assert_eq!(render("{{ a | uniq | size }}", big, &Options::default()), "2");
    assert_eq!(render("{{ b | uniq | json }}{{ b | uniq | size }}", &data, &Options::default()), "11.01true4");
}

#[test]
fn offsets_beyond_a_day() {
    for utc_offset in [32_400_000, -32_400_000, i64::MAX, i64::MIN, 86_400] {
        let out = render("{{ 'now' | date: '%z %H' }}", "{}", &Options { utc_offset, ..Default::default() });
        assert!(out.is_ascii() && std::str::from_utf8(out.as_bytes()).is_ok(), "{out:?}");
    }
}

/// As many blocks inside `liquid` as outside.
#[test]
fn liquid_tags_are_not_blocks() {
    let s = |n| format!("{{% liquid\n{}echo 'x'\n{}%}}", "if true\n".repeat(n), "endif\n".repeat(n));
    assert_eq!(render(&s(100), "{}", &Options::default()), "x");
    assert!(render(&s(101), "{}", &Options::default()).contains("too deep"));
}
