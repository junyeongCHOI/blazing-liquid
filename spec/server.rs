//! JSON-RPC server that lets Shopify/liquid-spec drive the engine. See `adapter.rb`.
use blazing_liquid::{Arena, Error, Limits, Object, Options, Partials, Template, Value};
use std::io::{Write, stdin, stdout};

/// The drops liquid-spec expects every implementation to provide natively.
enum Standard<'a> {
    Boxed(Value<'a>, &'a str),
    Method,
    Index,
    Sequence,
    Opaque,
    Failing,
    /// A number whose `nested` is itself and whose `square` is another such drop.
    Nested(i64),
}
static SEQUENCE: [&str; 3] = ["first", "second", "third"];
impl Object for Standard<'_> {
    fn get<'a>(&'a self, key: Value<'a>, arena: &'a Arena) -> Result<Value<'a>, Error> {
        Ok(match (self, key) {
            (Standard::Failing, _) => return Err(Error::new("ErrorDrop: access triggered an error")),
            (Standard::Method, Value::Str(s)) => {
                let Some((op, n)) = s.get().split_once('_') else { return Ok(Value::Nil) };
                let n: i64 = n.parse().unwrap_or(0);
                let n = match op {
                    "echo" => n,
                    "square" => n * n,
                    "double" => n * 2,
                    _ => return Ok(Value::Nil),
                };
                Value::str(arena.str(&n.to_string()))
            }
            (Standard::Index, Value::Int(i)) => {
                const WORDS: [&str; 11] =
                    ["zero", "one", "two", "three", "four", "five", "six", "seven", "eight", "nine", "ten"];
                WORDS.get(i as usize).map_or(Value::Nil, |s| Value::str(s))
            }
            (Standard::Index, key) => key,
            (Standard::Nested(n), Value::Str(s)) => match s.get() {
                "nested" => arena.drop_ref(self),
                "square" => arena.drop_ref(arena.one(Standard::Nested(n * n))),
                _ => Value::Nil,
            },
            (Standard::Sequence, Value::Str(s)) => match s.get() {
                "size" => Value::Int(3),
                "first" => Value::str(SEQUENCE[0]),
                "last" => Value::str(SEQUENCE[2]),
                _ => Value::Nil,
            },
            _ => Value::Nil,
        })
    }
    fn value<'a>(&'a self, _: &'a Arena) -> Option<Value<'a>> {
        match self {
            Standard::Boxed(v, _) => Some(*v),
            Standard::Nested(n) => Some(Value::Int(*n)),
            _ => None,
        }
    }
    fn items<'a>(&'a self, arena: &'a Arena) -> Option<&'a [Value<'a>]> {
        matches!(self, Standard::Sequence).then(|| &*arena.slice(&SEQUENCE.map(Value::str)))
    }
    fn text<'a>(&'a self, arena: &'a Arena) -> &'a str {
        match self {
            Standard::Boxed(_, s) => s,
            Standard::Nested(n) => arena.str(&n.to_string()),
            Standard::Opaque => "opaque",
            _ => "StandardDrop",
        }
    }
}

fn get<'a>(v: Value<'a>, key: &str) -> Value<'a> {
    let Value::Object(o) = v else { return Value::Nil };
    o.get().iter().find(|p| text(p[0]) == key).map_or(Value::Nil, |p| p[1])
}
fn text(v: Value<'_>) -> &str {
    if let Value::Str(s) = v { s.get() } else { "" }
}
/// Turns the harness's markers for non-JSON values into real ones.
fn import<'a>(v: Value<'a>, arena: &'a Arena) -> Value<'a> {
    match v {
        Value::Array(s) => arena.array(&s.iter().map(|v| import(*v, arena)).collect::<Vec<_>>()),
        Value::Object(o) => {
            let drop = |d: Standard<'a>| arena.drop_ref(arena.one(d));
            let value = import(get(get(v, "params"), "value"), arena);
            match text(get(v, "_instantiate")) {
                "" => {}
                "BooleanDrop" => {
                    return drop(Standard::Boxed(value, if let Value::Bool(true) = value { "true" } else { "false" }));
                }
                "NumberDrop" => {
                    let Value::Int(n) = value else { return Value::Nil };
                    return drop(Standard::Boxed(value, arena.str(&n.to_string())));
                }
                "StringDrop" => return drop(Standard::Boxed(value, text(value))),
                "MethodDrop" => return drop(Standard::Method),
                "IndexDrop" => return drop(Standard::Index),
                "SequenceDrop" => return drop(Standard::Sequence),
                "NestedDrop" => return drop(Standard::Nested(if let Value::Int(n) = value { n } else { 3 })),
                "OpaqueDrop" => return drop(Standard::Opaque),
                "ErrorDrop" => return drop(Standard::Failing),
                _ => return Value::Nil,
            }
            if text(get(v, "_ruby_type")) == "Range" {
                let (Value::Int(a), Value::Int(b)) = (get(v, "begin"), get(v, "end")) else { return Value::Nil };
                return Value::Range(arena.one([a, b]));
            }
            let pairs: Vec<_> = o.iter().map(|p| [p[0], import(p[1], arena)]).collect();
            Value::object(arena.slice(&pairs))
        }
        v => v,
    }
}

fn quote(s: &str, out: &mut String) {
    out.push('"');
    for c in s.chars() {
        match c {
            '"' | '\\' => out.extend(['\\', c]),
            '\0'..' ' => out.push_str(&format!("\\u{:04x}", c as u32)),
            c => out.push(c),
        }
    }
    out.push('"');
}
fn send(msg: &str) {
    let mut out = stdout().lock();
    out.write_all(msg.as_bytes()).unwrap();
    out.write_all(b"\n").unwrap();
    out.flush().unwrap();
}
fn describe(e: &Error, kind: &str) -> String {
    let mut out = format!(r#"{{"type":"{kind}","message":"#);
    quote(&e.to_string(), &mut out);
    out.push_str(&format!(r#","line":{}}}"#, e.line));
    out
}

fn main() {
    let mut templates: Vec<(Template, Partials)> = Vec::new();
    loop {
        let mut line = String::new();
        if stdin().read_line(&mut line).unwrap() == 0 {
            return;
        }
        let arena = Arena::new();
        let msg = arena.json(line.trim_end()).expect("invalid JSON");
        let (params, id) = (get(msg, "params"), get(msg, "id"));
        let result = match text(get(msg, "method")) {
            "initialize" => r#"{"version":"1.0","implementation":"blazing-liquid","features":["drops"]}"#.into(),
            "compile" => {
                let mut partials = Partials::new();
                if let Value::Object(files) = get(params, "filesystem") {
                    for [name, source] in files.get() {
                        let _ = partials.insert(text(*name), text(*source));
                    }
                }
                match Template::parse(text(get(params, "template"))) {
                    Ok(t) => {
                        templates.push((t, partials));
                        format!(r#"{{"template_id":"{}"}}"#, templates.len() - 1)
                    }
                    Err(e) => format!(r#"{{"template_id":null,"error":{}}}"#, describe(&e, "parse_error")),
                }
            }
            "render" => {
                let (template, partials) = &templates[text(get(params, "template_id")).parse::<usize>().unwrap()];
                let options = get(params, "options");
                let limit = |name| match get(get(options, "resource_limits"), name) {
                    Value::Int(n) => n as u64,
                    _ => u64::MAX,
                };
                let opts = Options {
                    partials: Some(partials),
                    strict_errors: !matches!(get(options, "strict_errors"), Value::Bool(false)),
                    now: seconds(text(get(get(options, "registers"), "current_time"))),
                    utc_offset: 0,
                    limits: Limits {
                        render_length: limit("render_length_limit"),
                        render_score: limit("render_score_limit"),
                        assign_score: limit("assign_score_limit"),
                        cumulative_render_score: limit("cumulative_render_score_limit"),
                        cumulative_assign_score: limit("cumulative_assign_score_limit"),
                        filter_score: u64::MAX,
                    },
                };
                let env = import(get(params, "environment"), &arena);
                let mut out = Vec::new();
                match template.render_into(&arena, env, &opts, &mut out) {
                    Ok(errors) => {
                        let errors: Vec<_> = errors.iter().map(|e| describe(e, "render_error")).collect();
                        let mut s = String::from(r#"{"output":"#);
                        quote(std::str::from_utf8(&out).unwrap(), &mut s);
                        s + &format!(r#","errors":[{}]}}"#, errors.join(","))
                    }
                    // liquid-spec ignores `result.error` here, whatever its docs say.
                    Err(e) => {
                        let e = describe(&e, "render_error").replacen("\"line\"", "\"code\":-32001,\"line\"", 1);
                        let Value::Int(id) = id else { return };
                        send(&format!(r#"{{"jsonrpc":"2.0","id":{id},"error":{e}}}"#));
                        continue;
                    }
                }
            }
            _ => return,
        };
        let Value::Int(id) = id else { return };
        send(&format!(r#"{{"jsonrpc":"2.0","id":{id},"result":{result}}}"#));
    }
}

/// `2024-01-01T00:01:58Z` or `...+09:00` to Unix time, using the engine's own date filter.
fn seconds(iso: &str) -> i64 {
    let arena = Arena::new();
    let t = Template::parse("{{ t | date: '%s' }}").unwrap();
    let data = arena.object(&[("t", Value::str(iso))]);
    t.render(&arena, data, &Options::default()).unwrap().parse().unwrap_or(0)
}
