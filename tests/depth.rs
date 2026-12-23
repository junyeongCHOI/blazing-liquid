//! Hostile nesting must end in an error, on the small stacks that hosts run us on.
use blazing_liquid::{Arena, Options, Partials, Template};

/// Overflowing the stack aborts the whole test run.
fn on_stack(kib: usize, f: impl FnOnce() + Send + 'static) {
    std::thread::Builder::new().stack_size(kib << 10).spawn(f).unwrap().join().unwrap();
}
fn render(partials: &[(&str, String)], source: &str) -> String {
    let mut all = Partials::new();
    for (name, s) in partials {
        let _ = all.insert(name, s);
    }
    let t = Template::parse(source).map_err(|e| e.to_string());
    let data = r#"{"a": {"a": 1}, "list": [1]}"#;
    let arena = Arena::new();
    match t {
        Ok(t) => t
            .render(&arena, arena.json(data).unwrap(), &Options { partials: Some(&all), ..Default::default() })
            .unwrap(),
        Err(e) => e,
    }
}

#[test]
fn deep_nesting_fails_cleanly() {
    // Threads get 512 KiB on macOS by default; unoptimised frames are far larger.
    let kib = std::env::var("KIB").map_or(if cfg!(debug_assertions) { 8192 } else { 384 }, |s| s.parse().unwrap());
    on_stack(kib, || {
        for tag in [
            "if a",
            "unless b",
            "for x in list",
            "tablerow x in list",
            "capture a",
            "case a",
            "ifchanged",
            "comment",
            "liquid if a\n",
        ] {
            let end = tag.split(' ').next().unwrap();
            let when = if end == "case" { "{% when a %}" } else { "" };
            for n in [50, 99, 100, 101, 5000] {
                let s = format!("{{% {tag} %}}{when}").repeat(n) + "x" + &format!("{{% end{end} %}}").repeat(n);
                render(&[], &s);
            }
        }
        for include in ["{% render 'p' %}", "{% include 'p' %}", "{% render 'p' for list %}", "{% render 'p' with a %}"]
        {
            for n in [0, 10, 99] {
                for (open, close) in [
                    ("{% for x in list %}", "{% endfor %}"),
                    ("{% if true %}", "{% endif %}"),
                    ("{% capture a %}", "{% endcapture %}{{ a }}"),
                ] {
                    let body = open.repeat(n) + include + &close.repeat(n);
                    let out = render(
                        &[("p", body)],
                        "{% assign list = 'a,b' | split: ',' | slice: 0, 1 %}{% render 'p' %}{% include 'p' %}",
                    );
                    // A failed `capture` prints nothing and leaves the variable alone.
                    assert!(open.contains("capture") || out.contains("too deep"), "{include} {n}: {out:.200}");
                }
            }
        }
        let expr = format!("{{{{ {}a{} }}}}", "a[".repeat(5000), "]".repeat(5000));
        render(&[], &expr);
        // Brackets in strings are only found when the string is read again.
        for n in [90, 101, 200_000] {
            render(&[], &format!("{{{{ a[']{}x{}'] }}}}", "[".repeat(n), "]".repeat(n)));
            render(&[], &format!("{{{{ a[']{}'] }}}}", "[".repeat(n)));
            render(&[], &format!("{{% {}echo a %}}", "liquid ".repeat(n)));
        }
        assert!(Arena::new().json(&"[".repeat(100_000)).is_none());
    });
}
