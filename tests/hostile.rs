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
fn letters_of_any_script() {
    for s in ["{{ a['x]가'] }}", "{{ a['x]é b'] }}", "{{ a['x]“'] }}", "{% assign “ = 1 %}", "{% assign 가) = 1 %}"]
    {
        render(s, "{}", &Options::default());
    }
    // Other characters are still errors, among them quotes that a text editor has replaced.
    for (s, c) in [
        ("{{ a | append: “b” }}", "“"),
        ("{{ 가✅ }}", "✅"),
        ("{{ a\u{a0}}}", "\u{a0}"),
        ("{{ １ }}", "１"),
        ("{{ \u{301}a }}", "\u{301}"),
        ("{{ a\u{200b} }}", "\u{200b}"),
    ] {
        assert!(render(s, "{}", &Options::default()).contains(&format!("Unexpected character {c}")), "{s}");
    }
    assert_eq!(render("{% 가 %}", "{}", &Options::default()), "Liquid syntax error (line 1): Unknown tag '{% 가 %}'");
}

#[test]
fn parsing_takes_linear_time() {
    let parse = |name: &str, s: String| quick(name, || Template::parse(&s).map(|_| ()).map_err(|e| e.to_string()));
    let _ = parse("blank lines", format!("{{% liquid {} echo a %}}", "\n".repeat(400_000)));
    let _ = parse("open tags in a comment", "{% comment %}".to_string() + &"{%".repeat(400_000));
    let _ = parse("open tags in raw", "{% raw %}".to_string() + &"{%".repeat(400_000));
    let _ = parse("open tags in variables", "{{ {%".repeat(400_000));
    parse("variables", (0..100_000).map(|i| format!("{{{{v{i}}}}}")).collect()).unwrap();
    let _ = parse("a long name", format!("{{{{ {} }}}}", "가".repeat(400_000)));
    let _ = parse("a long assignment", format!("{{% assign {}“ = 1 %}}", "가=".repeat(100_000)));
    let assigned = (0..100_000).map(|i| format!("{{% assign v{i} = v{} %}}", i + 1)).collect::<String>();
    let assigned = Template::parse(&assigned).unwrap();
    assert_eq!(quick("variables of many assignments", || assigned.variables().len()), 100_000);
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
    // Large integers, nested containers and values chosen for a hash without a seed.
    let odd = 0xf1de_83e1_9937_733du64; // the inverse of the first multiplier
    let makes: [(&str, fn(u64, u64) -> String); 7] = [
        ("64 bits", |i, _| format!("{}", 9_500_000_000_000_000_000 + i * 7)),
        ("negative", |i, _| format!("-{}", 9_100_000_000_000_000_000 + i)),
        ("80 digits", |i, _| format!("1{:079}", i)),
        ("large member", |i, _| format!(r#"{{"id": {}}}"#, 9_500_000_000_000_000_000 + i)),
        ("one level", |i, _| format!(r#"{{"node": {{"id": {i}}}}}"#)),
        ("two levels", |i, _| format!(r#"{{"a": {{"b": {{"id": {i}}}}}}}"#)),
        ("chosen", |i, odd| format!("{}", (i + 1).wrapping_mul(odd) as i64)),
    ];
    for (name, make) in makes {
        let list: Vec<String> = (0..40_000).map(|i| make(i % 30_000, odd)).collect();
        let nested = format!(r#"{{"a": [{}]}}"#, list.join(","));
        assert_eq!(quick(name, || render("{{ a | uniq | size }}", &nested, &Options::default())), "30000", "{name}");
    }
    // Large members, in the same order and in reverse.
    let member = |i: usize, k: usize, back: bool| {
        let mut all: Vec<String> = (0..k).map(|j| format!(r#""k{j}": {}"#, if j + 1 == k { i } else { 0 })).collect();
        if back {
            all.reverse();
        }
        format!("{{{}}}", all.join(","))
    };
    for back in [false, true] {
        let list: Vec<String> =
            (0..4000).map(|i| format!(r#"{{"d": {}}}"#, member(i / 2, 100, back && i % 2 == 1))).collect();
        let nested = format!(r#"{{"a": [{}]}}"#, list.join(","));
        assert_eq!(quick("members", || render("{{ a | uniq | size }}", &nested, &Options::default())), "2000");
    }
    let two = format!(
        r#"{{"a": {}, "b": {}, "c": {}}}"#,
        member(1, 50_000, false),
        member(1, 50_000, true),
        member(2, 50_000, true)
    );
    let source = "{% if a == b %}same{% endif %}{% if a != c %} other{% endif %}";
    assert_eq!(quick("reverse", || render(source, &two, &Options::default())), "same other");
    // Beyond what the hash looks at, limits end the search.
    let list: Vec<String> = (0..20_000).map(|i| format!(r#"[{{"a": {{"b": {{"c": {{"id": {i}}}}}}}}}]"#)).collect();
    let nested = format!(r#"{{"a": [{}]}}"#, list.join(","));
    let opts = Options { limits: LIMITS, ..Default::default() };
    assert!(quick("deep", || render("{{ a | uniq | size }}", &nested, &opts)).contains("Memory limits exceeded"));
    // Equal members share a hash, whatever their type.
    let list = r#"{"a": [{"x": 1e80}, {"x": 1_}, {"x": 1e19}, {"x": 10000000000000000000}, {"x": 9223372036854775807},
        {"x": 9223372036854775807.0}, {"x": 9223372036854775808}, {"x": 4}, {"x": 4.0}, {"x": 0.0}, {"x": -0.0}]}"#;
    let list = list.replace("1_", &format!("1{}", "0".repeat(80)));
    assert_eq!(render("{{ a | uniq | size }}", &list, &Options::default()), "6");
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
