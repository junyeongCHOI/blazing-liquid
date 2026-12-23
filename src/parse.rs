//! Template text -> node tree. Follows Shopify/liquid's `strict2` grammar, including its messages.
use crate::filters::Filter;
use crate::value::{Arena, Str, Value};
use crate::{Error, Res, cat, fail, is_space, is_strippable};
use alloc::boxed::Box;
use alloc::collections::BTreeMap;
use alloc::string::String;
use alloc::vec::Vec;
use core::sync::atomic::AtomicU32;

const MAX_DEPTH: u32 = 100;
/// Up to this many variables, scanning their names is fastest.
const FEW: usize = 64;

// Nodes live in the template's own arena, so `'static` below means "as long as the `Template`".
// `Template` never hands these references out with that lifetime.
pub(crate) type Body = &'static [Node];
pub(crate) type Text = &'static str;

#[derive(Clone, Copy)]
pub(crate) enum Operand {
    Const(Value<'static>),
    Var(u32),
    Path(&'static Path),
    Range(&'static [Operand; 2]),
}
pub(crate) struct Path {
    pub root: u32,
    pub keys: &'static [Key],
}
pub(crate) struct Key {
    pub op: Operand,
    /// Written as `.size`, `.first` or `.last`, which fall back to methods.
    pub command: bool,
    /// Where the key was found last time.
    pub hint: AtomicU32,
}
pub(crate) struct Expr {
    pub base: Operand,
    pub filters: &'static [Call],
}
pub(crate) struct Call {
    /// `None` for unknown filters, which return their input.
    pub filter: Option<&'static Filter>,
    pub args: &'static [Operand],
    /// For the property in the first argument, as in `Key`.
    pub hint: AtomicU32,
    pub named: &'static [(Text, Operand)],
}
#[derive(Clone, Copy, PartialEq)]
pub(crate) enum Cmp {
    None,
    Eq,
    Ne,
    Lt,
    Gt,
    Le,
    Ge,
    Contains,
}
#[derive(Clone, Copy, PartialEq)]
pub(crate) enum Join {
    End,
    And,
    Or,
}
#[derive(Clone, Copy)]
pub(crate) struct Test {
    pub left: Operand,
    pub cmp: Cmp,
    pub right: Operand,
    pub join: Join,
}
/// `if`/`elsif`/`else`; no tests means `else`.
#[derive(Clone, Copy)]
pub(crate) struct Branch {
    pub tests: &'static [Test],
    pub body: Body,
}
pub(crate) struct Case {
    pub left: Operand,
    /// One entry per `when` value; `None` is `else`.
    pub arms: &'static [(Option<Operand>, Body)],
}
pub(crate) struct Loop {
    pub var: u32,
    pub special: u32,
    pub name: Text,
    pub over: Operand,
    pub offset: Option<Operand>,
    pub limit: Option<Operand>,
    pub cols: Option<Operand>,
    pub resume: bool,
    pub reversed: bool,
    pub body: Body,
    pub other: Option<Body>,
}
pub(crate) struct Cycle {
    pub key: Operand,
    pub values: &'static [Operand],
}
pub(crate) struct Partial {
    pub isolated: bool,
    pub name: Operand,
    pub with: Option<Operand>,
    pub each: bool,
    pub alias: Option<Text>,
    pub attrs: &'static [(Text, Operand)],
    /// Position among the partials last time.
    pub hint: AtomicU32,
}
pub(crate) enum Kind {
    Text(Str<'static>),
    /// Like `Text`, but never trimmed.
    Raw(Str<'static>),
    Echo(&'static Expr),
    Assign(u32, &'static Expr),
    Capture(u32, Body),
    If(&'static [Branch]),
    Unless(&'static [Branch]),
    Case(&'static Case),
    For(&'static Loop),
    TableRow(&'static Loop),
    Cycle(&'static Cycle),
    Count(u32, bool),
    IfChanged(Body),
    Partial(&'static Partial),
    Break,
    Continue,
    Nothing,
}
pub(crate) struct Node {
    pub kind: Kind,
    pub line: u32,
    /// Errors in blank tags are recorded but not printed.
    pub blank: bool,
}

/// A compiled template. Immutable and shareable between threads.
pub struct Template {
    pub(crate) root: Body,
    /// Variable names; a slot number is an index into this list.
    pub(crate) names: &'static [Text],
    /// Where each of those was found in the data last time.
    pub(crate) hints: &'static [AtomicU32],
    pub(crate) size_hint: AtomicU32,
    _arena: Arena,
}
// SAFETY: after parsing, the arena is never touched and nodes are read-only apart from atomics.
unsafe impl Sync for Template {}
unsafe impl Send for Template {}

impl Template {
    pub fn parse(source: &str) -> Result<Template, Error> {
        let arena = Arena::new();
        // SAFETY: chunks never move and are only freed with the `Template` that owns the arena.
        let a: &'static Arena = unsafe { &*(&arena as *const Arena) };
        let mut p = Parser {
            a,
            names: Vec::new(),
            index: BTreeMap::new(),
            toks: Vec::new(),
            at: 0,
            line: 1,
            trim: false,
            depth: 0,
            liquids: 0,
            nest: 0,
        };
        // Most templates fit into the first chunk; whatever is left over does not need much more.
        arena.next.set(source.len() * 4 + 96);
        let src = a.str(source);
        arena.next.set(source.len() + 96);
        let mut lines = Lexer { src, pos: 0, line: 1, liquid: false, open: false };
        let root = p.document(&mut lines).map_err(|mut e| {
            if e.syntax && e.line == 0 {
                e.line = p.line;
            }
            *e
        })?;
        let names = a.take(p.names);
        let hints = a.take(names.iter().map(|_| AtomicU32::new(0)).collect());
        Ok(Template { root, names, hints, size_hint: AtomicU32::new(0), _arena: arena })
    }
}

#[derive(Clone, Copy, PartialEq)]
enum T {
    Id,
    Number,
    String,
    Comparison,
    Pipe,
    Dot,
    DotDot,
    Colon,
    Comma,
    OpenSquare,
    CloseSquare,
    OpenRound,
    CloseRound,
    Question,
    Dash,
    End,
}
impl T {
    fn name(self) -> &'static str {
        [
            "id",
            "number",
            "string",
            "comparison",
            "pipe",
            "dot",
            "dotdot",
            "colon",
            "comma",
            "open_square",
            "close_square",
            "open_round",
            "close_round",
            "question",
            "dash",
            "end_of_string",
        ][self as usize]
    }
}
#[derive(Clone, Copy)]
struct Tok(T, Text);

fn word_char(c: u8) -> bool {
    c.is_ascii_alphanumeric() || c == b'_'
}
/// Names of variables and properties, unlike those of tags, may use letters, marks and digits of any script.
fn name_char(c: char) -> bool {
    c.is_alphanumeric() || matches!(c, '_' | '-') || crate::marks::is_mark(c)
}
/// Length of the name that `s` starts with, including a `?` at its end.
fn name_len(s: &str) -> usize {
    let n = s.find(|c| !name_char(c)).unwrap_or(s.len());
    n + (n > 0 && s.as_bytes().get(n) == Some(&b'?')) as usize
}
fn trim(s: Text) -> Text {
    s.trim_matches(is_strippable)
}
fn is_blank(s: &str) -> bool {
    s.chars().all(is_space)
}
fn newlines(s: &str) -> u32 {
    s.bytes().filter(|c| *c == b'\n').count() as u32
}
/// Length of the leading run of `f` bytes.
fn run(s: &str, f: impl Fn(u8) -> bool) -> usize {
    s.bytes().take_while(|c| f(*c)).count()
}

/// Splits a template into text, `{{ }}` and `{% %}` tokens, or a `{% liquid %}` body into lines.
struct Lexer {
    src: Text,
    pos: usize,
    line: u32,
    liquid: bool,
    /// No `%}` is left, so there is no point in searching for it again.
    open: bool,
}
impl Lexer {
    /// Distance from `at` to the next `%}`.
    fn close(&mut self, at: usize) -> Option<usize> {
        let n = if self.open { None } else { self.src[at..].find("%}") };
        self.open = n.is_none();
        n
    }
    fn next(&mut self) -> Option<Text> {
        let rest = &self.src[self.pos..];
        if rest.is_empty() {
            return None;
        }
        if self.liquid {
            let n = rest.find('\n').unwrap_or(rest.len());
            self.pos = (self.pos + n + 1).min(self.src.len());
            self.line += 1;
            return Some(&rest[..n]);
        }
        let (token, used) = if rest.starts_with("{%") {
            match self.close(self.pos + 2) {
                Some(n) => (&rest[..n + 4], n + 4),
                None => ("{%", 2),
            }
        } else if rest.starts_with("{{") {
            self.variable()
        } else {
            let mut n = 1;
            let b = rest.as_bytes();
            while n < b.len() && !(b[n] == b'{' && matches!(b.get(n + 1), Some(b'{' | b'%'))) {
                n += 1;
            }
            (&rest[..n], n)
        };
        self.pos += used;
        self.line += newlines(token);
        Some(token)
    }
    /// `{{ ... }}`, with the reference's recovery for `}` and `{%` inside. Returns (token, consumed).
    fn variable(&mut self) -> (Text, usize) {
        let s = &self.src[self.pos..];
        let b = s.as_bytes();
        let mut i = 2;
        while i < b.len() {
            match (b[i], b.get(i + 1)) {
                (b'}', Some(b'}')) => return (&s[..i + 2], i + 2),
                (b'}', _) => return (&s[..i + 1], i + 1),
                (b'{', Some(b'%')) => {
                    let end = i + self.close(self.pos + i + 2).map_or(2, |n| n + 4);
                    return (&s[..end], end);
                }
                _ => i += 1,
            }
        }
        ("{{", s.len())
    }
}
/// `{%- name markup -%}` -> (name, markup, newlines before the markup).
fn tag_token(t: Text) -> Option<(Text, Text, u32)> {
    let s = t.strip_prefix("{%")?.strip_suffix("%}")?;
    let s = s.strip_prefix('-').unwrap_or(s);
    let (name, markup, lines) = split_tag(s)?;
    Some((name, markup.strip_suffix('-').unwrap_or(markup), lines))
}
fn split_tag(s: Text) -> Option<(Text, Text, u32)> {
    let body = s.trim_start_matches(is_space);
    let n = if body.starts_with('#') { 1 } else { run(body, word_char) };
    let markup = body[n..].trim_start_matches(is_space);
    (n > 0).then(|| {
        (&body[..n], markup, newlines(&s[..s.len() - body.len()]) + newlines(&body[n..body.len() - markup.len()]))
    })
}
/// A tag at the end of `t`, whatever comes before it: (length of the prefix, name).
fn trailing_tag(t: Text) -> Option<(usize, Text)> {
    let t = t.strip_suffix("%}")?;
    t.rmatch_indices("{%").find_map(|(i, _)| {
        let s = &t[i + 2..];
        let s = s.strip_prefix('-').unwrap_or(s).trim_start_matches(is_space);
        let n = run(s, word_char);
        (n > 0).then(|| (i, &s[..n]))
    })
}
fn trims_right(t: Text) -> bool {
    t.len() > 4 && t.as_bytes()[t.len() - 3] == b'-'
}

fn syntax<X>(message: &str) -> Res<X> {
    Err(Box::new(Error { syntax: true, ..Error::new(message) }))
}
fn unknown_tag(tag: &str, block: &str, end: &str) -> Box<Error> {
    let m = if tag == "else" {
        cat(&[block, " tag does not expect 'else' tag"])
    } else if tag.starts_with("end") {
        cat(&["'", tag, "' is not a valid delimiter for ", block, " tags. use ", end])
    } else {
        cat(&["Unknown tag '", tag, "'"])
    };
    Box::new(Error { syntax: true, ..Error::new(&m) })
}
fn never_closed<X>(block: &str) -> Res<X> {
    syntax(&cat(&["'", block, "' tag was never closed"]))
}

/// Of several arguments with the same name, the last one counts.
fn latest(mut args: Vec<(Text, Operand)>) -> Vec<(Text, Operand)> {
    if args.len() > 1 {
        let last: BTreeMap<Text, u32> = args.iter().map(|a| a.0).zip(0..).collect();
        let mut i = 0..;
        args.retain(|a| i.next() == last.get(a.0).copied());
    }
    args
}

struct Parser {
    a: &'static Arena,
    names: Vec<Text>,
    /// Slots by name, once there are more than a `FEW`.
    index: BTreeMap<Text, u32>,
    /// Tokens of the markup being parsed, and the cursor into them.
    toks: Vec<Tok>,
    at: usize,
    line: u32,
    /// The last tag ended in `-%}`: strip the next text.
    trim: bool,
    depth: u32,
    /// `{% liquid %}` tags around the current one. They do not count as blocks.
    liquids: u32,
    nest: u32,
}

impl Parser {
    fn slot(&mut self, name: Text) -> u32 {
        let n = self.names.len();
        let known = if n <= FEW {
            self.names.iter().position(|n| *n == name).map(|i| i as u32)
        } else {
            self.index.get(name).copied()
        };
        known.unwrap_or_else(|| {
            self.names.push(name);
            if n == FEW {
                self.index.extend(self.names.iter().copied().zip(0..));
            } else if n > FEW {
                self.index.insert(name, n as u32);
            }
            n as u32
        })
    }

    // ---- expressions ----

    /// Starts parsing `s`; all of it is tokenised first, so bad characters win over bad grammar.
    fn start(&mut self, s: Text) -> Res<()> {
        self.toks.clear();
        self.at = 0;
        let (b, mut i) = (s.as_bytes(), 0);
        while i < b.len() {
            let (c, next) = (b[i], b.get(i + 1).copied().unwrap_or(0));
            let letter = || s[i..].starts_with(char::is_alphabetic);
            let digits = |i: usize| run(&s[i..], |c| c.is_ascii_digit());
            let (kind, n) = match c {
                b' ' | b'\t'..=b'\r' => {
                    i += 1;
                    continue;
                }
                b'a'..=b'z' | b'A'..=b'Z' | b'_' | 0x80.. if c < 0x80 || letter() => {
                    let n = name_len(&s[i..]);
                    let op = &s[i..i + n] == "contains" && self.toks.last().is_none_or(|t| t.0 != T::Dot);
                    (if op { T::Comparison } else { T::Id }, n)
                }
                b'0'..=b'9' | b'-' if c != b'-' || next.is_ascii_digit() => {
                    let mut n = 1 + digits(i + 1);
                    if b.get(i + n) == Some(&b'.') && digits(i + n + 1) > 0 {
                        n += 1 + digits(i + n + 1);
                    }
                    (T::Number, n)
                }
                b'"' | b'\'' => match s[i + 1..].find(c as char) {
                    Some(n) => (T::String, n + 2),
                    None => (T::End, 0),
                },
                b'=' | b'!' => (T::Comparison, if next == b'=' { 2 } else { 0 }),
                b'<' if next == b'>' => (T::Comparison, 2),
                b'<' | b'>' => (T::Comparison, 1 + (next == b'=') as usize),
                b'.' if next == b'.' => (T::DotDot, 2),
                b'.' => (T::Dot, 1),
                b'|' => (T::Pipe, 1),
                b':' => (T::Colon, 1),
                b',' => (T::Comma, 1),
                b'[' => (T::OpenSquare, 1),
                b']' => (T::CloseSquare, 1),
                b'(' => (T::OpenRound, 1),
                b')' => (T::CloseRound, 1),
                b'?' => (T::Question, 1),
                b'-' => (T::Dash, 1),
                _ => (T::End, 0),
            };
            if n == 0 {
                let c = s[i..].chars().next().unwrap_or(' ');
                return syntax(&cat(&["Unexpected character ", c.encode_utf8(&mut [0; 4])]));
            }
            self.toks.push(Tok(kind, &s[i..i + n]));
            i += n;
        }
        self.toks.push(Tok(T::End, ""));
        Ok(())
    }
    fn look(&self, t: T) -> bool {
        self.toks[self.at].0 == t
    }
    fn eat(&mut self, t: T) -> Res<Text> {
        let Tok(kind, text) = self.toks[self.at];
        if kind != t {
            return syntax(&cat(&["Expected ", t.name(), " but found ", kind.name()]));
        }
        self.at += (t != T::End) as usize;
        Ok(text)
    }
    fn try_eat(&mut self, t: T) -> bool {
        let hit = self.look(t);
        self.at += (hit && t != T::End) as usize;
        hit
    }
    fn word(&mut self, w: &str) -> bool {
        let hit = self.look(T::Id) && self.toks[self.at].1 == w;
        self.at += hit as usize;
        hit
    }
    /// Checks the grammar of one expression and moves past it.
    fn skip_expr(&mut self) -> Res<()> {
        self.nest += 1;
        if self.nest > MAX_DEPTH {
            return fail("Nesting too deep");
        }
        let Tok(kind, text) = self.toks[self.at];
        match kind {
            T::Id => {
                self.at += 1;
                loop {
                    if self.try_eat(T::OpenSquare) {
                        self.skip_expr()?;
                        self.eat(T::CloseSquare)?;
                    } else if self.try_eat(T::Dot) {
                        self.eat(T::Id)?;
                    } else {
                        break;
                    }
                }
            }
            T::String | T::Number => self.at += 1,
            T::OpenRound => {
                self.at += 1;
                self.skip_expr()?;
                self.eat(T::DotDot)?;
                self.skip_expr()?;
                self.eat(T::CloseRound)?;
            }
            T::OpenSquare => {
                return syntax("Bare bracket access is not allowed. Use self['...'] instead");
            }
            _ => {
                let shown = if kind == T::End { String::new() } else { cat(&[", \"", text, "\""]) };
                return syntax(&cat(&["[:", kind.name(), &shown, "] is not a valid expression"]));
            }
        }
        self.nest -= 1;
        Ok(())
    }
    /// The next expression as text without blanks. The reference re-parses exactly this string,
    /// so quirks with brackets or dots inside string literals come out the same.
    fn expr_text(&mut self) -> Res<Text> {
        let from = self.at;
        self.nest = 0;
        self.skip_expr()?;
        let toks = &self.toks[from..self.at];
        Ok(if let [t] = toks { t.1 } else { self.a.str(&toks.iter().map(|t| t.1).collect::<String>()) })
    }
    fn expr(&mut self) -> Res<Operand> {
        let s = self.expr_text()?;
        self.operand(s)
    }
    /// Like `expr`, but `blank` and `empty` stay special.
    fn condition_operand(&mut self) -> Res<Operand> {
        Ok(match self.expr_text()? {
            "blank" => Operand::Const(Value::Blank),
            "empty" => Operand::Const(Value::Empty),
            s => self.operand(s)?,
        })
    }
    fn operand(&mut self, s: Text) -> Res<Operand> {
        // Brackets inside string literals were not counted by `skip_expr`.
        self.nest += 1;
        if self.nest > MAX_DEPTH {
            return fail("Nesting too deep");
        }
        let o = self.nested(s)?;
        self.nest -= 1;
        Ok(o)
    }
    fn nested(&mut self, s: Text) -> Res<Operand> {
        let s = trim(s);
        let b = s.as_bytes();
        let quoted = |q| s.len() > 1 && b[0] == q && b[s.len() - 1] == q;
        if quoted(b'"') || quoted(b'\'') {
            return Ok(Operand::Const(Value::str(&s[1..s.len() - 1])));
        }
        match s {
            "" | "nil" | "null" => return Ok(Operand::Const(Value::Nil)),
            "true" => return Ok(Operand::Const(Value::Bool(true))),
            "false" => return Ok(Operand::Const(Value::Bool(false))),
            "blank" | "empty" => return Ok(Operand::Const(Value::str(""))),
            _ => {}
        }
        if b[0] == b'(' && b[s.len() - 1] == b')' {
            let inner = trim(&s[1..s.len() - 1]);
            // Greedy `\S+..`: the last dots before any blank.
            let first = inner.find(is_space).unwrap_or(inner.len());
            if let Some(i) = inner[..first].rfind("..")
                && i > 0
                && i + 2 < inner.len()
                && !inner.contains(is_space)
            {
                return self.range(&inner[..i], &inner[i + 2..]);
            }
        }
        let digits = b.strip_prefix(b"-").unwrap_or(b);
        if digits.first().is_some_and(u8::is_ascii_digit) && digits.iter().all(|c| c.is_ascii_digit() || *c == b'.') {
            return Ok(Operand::Const(if digits.contains(&b'.') {
                Value::Float(crate::num::parse_float(s))
            } else {
                crate::num::int_literal(s, self.a)
            }));
        }
        self.lookup(s)
    }
    fn range(&mut self, from: Text, to: Text) -> Res<Operand> {
        let ends = [self.operand(from)?, self.operand(to)?];
        for (o, s) in ends.iter().zip([from, to]) {
            if let Operand::Const(Value::Bool(_) | Value::Range(_)) = o {
                return syntax(&cat(&["Invalid expression type '", s, "' in range expression"]));
            }
        }
        if let [Operand::Const(x), Operand::Const(y)] = ends {
            let r = [crate::render::to_i(x).unwrap_or(0), crate::render::to_i(y).unwrap_or(0)];
            return Ok(Operand::Const(Value::Range(self.a.one(r))));
        }
        Ok(Operand::Range(self.a.one(ends)))
    }
    /// `name.key[expr]`: scans for `[...]` and word segments, ignoring anything else.
    fn lookup(&mut self, s: Text) -> Res<Operand> {
        let (b, mut i) = (s.as_bytes(), 0);
        let (mut root, mut keys, mut unmatched) = (None, Vec::new(), 0);
        while i < b.len() {
            if b[i] == b'[' {
                let mut depth = 0;
                let end = b[i..].iter().position(|c| {
                    depth += (*c == b'[') as i32 - (*c == b']') as i32;
                    depth == 0
                });
                unmatched += end.is_none() as u32;
                if unmatched > MAX_DEPTH {
                    return fail("Nesting too deep");
                }
                if let Some(n) = end.filter(|n| *n > 1) {
                    let op = self.operand(&s[i + 1..i + n])?;
                    root = root.or(Some(None));
                    keys.push(Key { op, command: false, hint: AtomicU32::new(0) });
                    i += n + 1;
                    continue;
                }
            }
            let n = name_len(&s[i..]);
            if n == 0 {
                i += s[i..].chars().next().map_or(1, char::len_utf8);
                continue;
            }
            let w = &s[i..i + n];
            i += n;
            if root.is_none() {
                root = Some(Some(self.slot(w)));
            } else {
                let command = matches!(w, "size" | "first" | "last");
                keys.push(Key { op: Operand::Const(Value::str(w)), command, hint: AtomicU32::new(0) });
            }
        }
        Ok(match root {
            None => Operand::Const(Value::Nil),
            Some(Some(root)) if keys.is_empty() => Operand::Var(root),
            Some(root) => {
                let root = root.unwrap_or_else(|| self.slot("self"));
                Operand::Path(self.a.one(Path { root, keys: self.a.take(keys) }))
            }
        })
    }
    /// `expr | filter: arg, name: arg | ...`, for `{{ }}`, `echo` and `assign`.
    fn variable(&mut self, markup: Text) -> Res<&'static Expr> {
        let line = self.line;
        self.filtered(markup).map_err(|mut e| {
            if e.syntax {
                e.line = line;
                e.context = cat(&["in \"{{", markup, "}}\""]);
            }
            e
        })
    }
    fn filtered(&mut self, markup: Text) -> Res<&'static Expr> {
        self.start(markup)?;
        if self.look(T::End) {
            return Ok(self.a.one(Expr { base: Operand::Const(Value::Nil), filters: &[] }));
        }
        let base = self.expr()?;
        let mut filters = Vec::new();
        while self.try_eat(T::Pipe) {
            let filter = Filter::find(self.eat(T::Id)?);
            let (mut args, mut named): (Vec<Operand>, Vec<(Text, Operand)>) = (Vec::new(), Vec::new());
            if self.try_eat(T::Colon) {
                while !self.look(T::Pipe) && !self.look(T::End) {
                    if self.look(T::Id) && self.toks[self.at + 1].0 == T::Colon {
                        let name = self.toks[self.at].1;
                        self.at += 2;
                        let v = self.expr()?;
                        named.push((name, v));
                    } else {
                        args.push(self.expr()?);
                    }
                    if !self.try_eat(T::Comma) {
                        break;
                    }
                }
            }
            filters.push(Call {
                filter,
                args: self.a.take(args),
                hint: AtomicU32::new(0),
                named: self.a.take(latest(named)),
            });
        }
        self.eat(T::End)?;
        Ok(self.a.one(Expr { base, filters: self.a.take(filters) }))
    }

    // ---- blocks ----

    fn document(&mut self, lex: &mut Lexer) -> Res<Body> {
        let mut nodes = Vec::new();
        match self.body(lex, &mut nodes, &mut true)? {
            None => Ok(self.a.take(nodes)),
            Some((tag @ ("else" | "end"), _)) => syntax(&cat(&["Unexpected outer '", tag, "' tag"])),
            Some((tag, _)) => syntax(&cat(&["Unknown tag '", tag, "'"])),
        }
    }
    /// Parses nodes until the end (`None`) or a tag that only the enclosing block can know.
    fn body(&mut self, lex: &mut Lexer, nodes: &mut Vec<Node>, blank: &mut bool) -> Res<Option<(Text, Text)>> {
        self.line = lex.line;
        while let Some(t) = lex.next() {
            let mut tag = None;
            if lex.liquid {
                if !is_blank(t) {
                    let Some((name, markup, _)) = split_tag(t) else {
                        return Ok(Some((t, t)));
                    };
                    tag = Some((name, markup));
                }
            } else if t.starts_with("{%") || t.starts_with("{{") {
                if t.as_bytes().get(2) == Some(&b'-')
                    && let Some(Node { kind: Kind::Text(s), .. }) = nodes.last_mut()
                {
                    let Value::Str(cut) = Value::str(s.get().trim_end_matches(is_strippable)) else { continue };
                    *s = cut;
                }
                self.trim = t.len() > 2 && t.as_bytes()[t.len() - 3] == b'-';
                if t.starts_with("{{") {
                    if !t.ends_with("}}") {
                        return syntax(&cat(&["Variable '", t, "' was not properly terminated with regexp: /\\}\\}/"]));
                    }
                    let from = 2 + (t.as_bytes().get(2) == Some(&b'-')) as usize;
                    let to = t.len() - 2 - self.trim as usize;
                    let kind = Kind::Echo(self.variable(if from < to { &t[from..to] } else { "" })?);
                    nodes.push(Node { kind, line: self.line, blank: false });
                    *blank = false;
                } else if let Some((name, markup, lines)) = tag_token(t) {
                    self.line += lines;
                    tag = Some((name, markup));
                } else if t.ends_with("%}") {
                    return Ok(Some((t, t)));
                } else {
                    return syntax(&cat(&["Tag '", t, "' was not properly terminated with regexp: /\\%\\}/"]));
                }
            } else {
                let s = if self.trim { t.trim_start_matches(is_strippable) } else { t };
                self.trim = false;
                *blank &= is_blank(s);
                let Value::Str(text) = Value::str(s) else { continue };
                nodes.push(Node { kind: Kind::Text(text), line: self.line, blank: false });
            }
            if let Some((name, markup)) = tag {
                if name == "liquid" {
                    if self.liquids >= MAX_DEPTH {
                        return fail("Nesting too deep");
                    }
                    self.liquids += 1;
                    self.line = self.line.saturating_sub(lex.liquid as u32);
                    let src = markup.trim_end_matches('\n');
                    let mut inner = Lexer { src, pos: 0, line: self.line, liquid: true, open: false };
                    if let Some((tag, _)) = self.body(&mut inner, nodes, blank)? {
                        return Err(unknown_tag(tag, "liquid", "%}"));
                    }
                    self.liquids -= 1;
                    continue;
                }
                let line = self.line;
                let mut empty = false;
                let Some(kind) = self.tag(name, markup, lex, &mut empty)? else {
                    return Ok(Some((name, markup)));
                };
                *blank &= empty;
                nodes.push(Node { kind, line, blank: empty });
            }
            self.line = lex.line;
        }
        Ok(None)
    }
    /// One section of block `name`: `None` when closed, or the tag that interrupted it.
    fn section(
        &mut self,
        name: &str,
        lex: &mut Lexer,
        nodes: &mut Vec<Node>,
        blank: &mut bool,
    ) -> Res<Option<(Text, Text)>> {
        if self.depth >= MAX_DEPTH {
            return fail("Nesting too deep");
        }
        self.depth += 1;
        let mut empty = true;
        let stop = self.body(lex, nodes, &mut empty)?;
        self.depth -= 1;
        *blank &= empty;
        match stop {
            None => never_closed(name),
            Some((tag, _)) if tag.strip_prefix("end") == Some(name) => Ok(None),
            other => Ok(other),
        }
    }
    /// A block without inner sections.
    fn simple(&mut self, name: &str, lex: &mut Lexer, blank: &mut bool) -> Res<Body> {
        let mut nodes = Vec::new();
        match self.section(name, lex, &mut nodes, blank)? {
            None => Ok(self.a.take(nodes)),
            Some((tag, _)) => Err(unknown_tag(tag, name, &cat(&["end", name]))),
        }
    }
    /// Freezes a body, dropping its whitespace if the whole block prints nothing.
    fn close(&self, mut nodes: Vec<Node>, blank: bool) -> Body {
        if blank {
            nodes.retain(|n| !matches!(n.kind, Kind::Text(_)));
        }
        self.a.take(nodes)
    }
    /// Runs a markup parser, attaching position and markup to its syntax errors.
    fn markup<X>(&mut self, line: u32, s: Text, f: impl FnOnce(&mut Self) -> Res<X>) -> Res<X> {
        self.start(s).and_then(|_| f(self)).map_err(|mut e| {
            if e.syntax {
                e.line = line;
                e.context = cat(&["in \"", trim(s), "\""]);
            }
            e
        })
    }
    fn single_name(&mut self, line: u32, markup: Text) -> Res<u32> {
        self.markup(line, markup, |p| {
            let name = p.eat(T::Id)?;
            p.eat(T::End)?;
            Ok(p.slot(name))
        })
    }

    /// Parses a known tag, or returns `None`. `blank` reports whether it can print anything.
    fn tag(&mut self, name: Text, markup: Text, lex: &mut Lexer, blank: &mut bool) -> Res<Option<Kind>> {
        let line = self.line;
        Ok(Some(match name {
            "assign" => {
                *blank = true;
                // The name is whatever directly precedes the first usable `=`.
                let sig = |c| name_char(c) || matches!(c, '.' | '[' | ']' | '(' | ')');
                let split = markup.match_indices('=').find_map(|(i, _)| {
                    let head = markup[..i].trim_end_matches(is_space);
                    let from = head.trim_end_matches(sig).len();
                    let last = head.strip_suffix(')').unwrap_or(head).chars().next_back();
                    last.is_some_and(|c| sig(c) && c != '(' && c != ')').then(|| (&head[from..], &markup[i + 1..]))
                });
                let (slot, expr) = self.assign(split).map_err(|mut e| {
                    if e.syntax {
                        e.line = line;
                        e.context = cat(&["in \"", trim(markup), "\""]);
                    }
                    e
                })?;
                Kind::Assign(slot, expr)
            }
            "capture" => {
                let slot = self.single_name(line, markup)?;
                let body = self.simple(name, lex, &mut true)?;
                *blank = true;
                Kind::Capture(slot, body)
            }
            "echo" => Kind::Echo(self.variable(markup)?),
            "increment" | "decrement" => Kind::Count(self.single_name(line, markup)?, name == "increment"),
            "break" => Kind::Break,
            "continue" => Kind::Continue,
            "if" | "unless" => {
                let mut empty = true;
                let mut parts = alloc::vec![(self.tests(line, markup)?, Vec::new())];
                while let Some((tag, more)) = {
                    let nodes = &mut parts.last_mut().unwrap().1;
                    self.section(name, lex, nodes, &mut empty)?
                } {
                    let tests: &'static [Test] = match tag {
                        "elsif" => self.tests(line, more)?,
                        "else" => &[],
                        _ => return Err(unknown_tag(tag, name, &cat(&["end", name]))),
                    };
                    parts.push((tests, Vec::new()));
                }
                *blank = empty;
                let parts = parts.into_iter().map(|(tests, n)| Branch { tests, body: self.close(n, empty) });
                let parts = self.a.take(parts.collect());
                if name == "if" { Kind::If(parts) } else { Kind::Unless(parts) }
            }
            "case" => {
                let left = self.markup(line, markup, |p| {
                    let left = p.expr()?;
                    p.eat(T::End)?;
                    Ok(left)
                })?;
                let mut empty = true;
                // Values of each section; the first one, before any `when`, is discarded.
                let mut parts: Vec<(Vec<Option<Operand>>, Vec<Node>)> = alloc::vec![(Vec::new(), Vec::new())];
                while let Some((tag, more)) = {
                    let nodes = &mut parts.last_mut().unwrap().1;
                    self.section(name, lex, nodes, &mut empty)?
                } {
                    let mut values = Vec::new();
                    match tag {
                        "when" => {
                            self.start(more)?;
                            loop {
                                values.push(Some(self.condition_operand()?));
                                if !self.word("or") && !self.try_eat(T::Comma) {
                                    break;
                                }
                            }
                            self.eat(T::End)?;
                        }
                        "else" if trim(more).is_empty() => values.push(None),
                        "else" => {
                            return syntax(
                                "Syntax Error in tag 'case' - Valid else condition: {% else %} (no parameters) ",
                            );
                        }
                        _ => return Err(unknown_tag(tag, name, "endcase")),
                    }
                    parts.push((values, Vec::new()));
                }
                *blank = empty;
                let mut arms = Vec::new();
                for (values, nodes) in parts {
                    let body = self.close(nodes, empty);
                    arms.extend(values.into_iter().map(|v| (v, body)));
                }
                Kind::Case(self.a.one(Case { left, arms: self.a.take(arms) }))
            }
            "for" => {
                let mut l = self.markup(line, markup, |p| {
                    let mut l = p.loop_head("forloop")?;
                    l.reversed = p.word("reversed");
                    while p.look(T::Comma) || p.look(T::Id) {
                        p.try_eat(T::Comma);
                        let limit = p.word("limit");
                        if !limit && !p.word("offset") {
                            return syntax("Invalid attribute in for loop. Valid attributes are limit and offset");
                        }
                        p.eat(T::Colon)?;
                        let s = p.expr_text()?;
                        l.resume = if limit { l.resume } else { s == "continue" };
                        *(if limit { &mut l.limit } else { &mut l.offset }) = Some(p.operand(s)?);
                    }
                    p.eat(T::End)?;
                    Ok(l)
                })?;
                let (mut empty, mut body, mut other) = (true, Vec::new(), None);
                if let Some((tag, _)) = self.section(name, lex, &mut body, &mut empty)? {
                    let mut nodes = Vec::new();
                    let mut stop = Some((tag, ""));
                    if tag == "else" {
                        // A second `else` ends the loop early, as in the reference.
                        stop = self.section(name, lex, &mut nodes, &mut empty)?;
                        if stop.is_some_and(|s| s.0 == "else") {
                            (stop, nodes) = (None, Vec::new());
                        }
                    }
                    if let Some((tag, _)) = stop {
                        return Err(unknown_tag(tag, name, "endfor"));
                    }
                    other = Some(nodes);
                }
                *blank = empty;
                l.body = self.close(body, empty);
                l.other = other.map(|n| self.close(n, empty));
                Kind::For(self.a.one(l))
            }
            "tablerow" => {
                let mut l = self.markup(line, markup, |p| {
                    let mut l = p.loop_head("tablerowloop")?;
                    p.try_eat(T::Comma);
                    while p.look(T::Id) {
                        let key = p.eat(T::Id)?;
                        if !matches!(key, "cols" | "limit" | "offset" | "range") {
                            return syntax(&cat(&[
                                "Invalid attribute '",
                                key,
                                "' in tablerow loop. Valid attributes are cols, limit, offset, and range",
                            ]));
                        }
                        p.eat(T::Colon)?;
                        let v = Some(p.expr()?);
                        match key {
                            "cols" => l.cols = v,
                            "limit" => l.limit = v,
                            "offset" => l.offset = v,
                            _ => {}
                        }
                        p.try_eat(T::Comma);
                    }
                    p.eat(T::End)?;
                    Ok(l)
                })?;
                *blank = true;
                l.body = self.simple(name, lex, blank)?;
                Kind::TableRow(self.a.one(l))
            }
            "cycle" => {
                let c = self.markup(line, markup, |p| {
                    if p.look(T::End) {
                        return syntax("Syntax Error in 'cycle' - Valid syntax: cycle [name :] var [, var2, var3 ...]");
                    }
                    let (mut values, mut key) = (alloc::vec![p.expr()?], None);
                    if p.try_eat(T::Colon) {
                        key = values.pop();
                        values.push(p.expr()?);
                    }
                    while p.try_eat(T::Comma) && !p.look(T::End) {
                        values.push(p.expr()?);
                    }
                    p.eat(T::End)?;
                    // Unnamed cycles share state when they list the same literals.
                    let key = key.unwrap_or_else(|| {
                        let mut id = Vec::from(*b"\0");
                        for v in &values {
                            match v {
                                Operand::Const(v) => crate::render::inspect(*v, p.a, &mut id),
                                _ => crate::num::write_int(p.a.one(0u8) as *const u8 as i64, &mut id),
                            }
                            id.push(b',');
                        }
                        Operand::Const(Value::str(p.a.str(&String::from_utf8_lossy(&id))))
                    });
                    Ok(Cycle { key, values: p.a.take(values) })
                })?;
                Kind::Cycle(self.a.one(c))
            }
            "ifchanged" => {
                *blank = true;
                Kind::IfChanged(self.simple(name, lex, blank)?)
            }
            "render" | "include" => {
                let isolated = name == "render";
                let p = self.markup(line, markup, |p| {
                    let name = if isolated {
                        let s = p.eat(T::String)?;
                        p.operand(s)?
                    } else {
                        p.expr()?
                    };
                    let each = p.word("for");
                    let with = if each || p.word("with") { Some(p.expr()?) } else { None };
                    let alias = if p.word("as") { Some(p.eat(T::Id)?) } else { None };
                    p.try_eat(T::Comma);
                    let mut attrs: Vec<(Text, Operand)> = Vec::new();
                    while p.look(T::Id) {
                        let key = p.eat(T::Id)?;
                        p.eat(T::Colon)?;
                        let v = p.expr()?;
                        attrs.push((key, v));
                        p.try_eat(T::Comma);
                    }
                    p.eat(T::End)?;
                    Ok(Partial {
                        isolated,
                        name,
                        with,
                        each,
                        alias,
                        attrs: p.a.take(latest(attrs)),
                        hint: AtomicU32::new(0),
                    })
                })?;
                Kind::Partial(self.a.one(p))
            }
            "raw" => {
                if !is_blank(markup) {
                    return syntax("Syntax Error in 'raw' - Valid syntax: raw");
                }
                let from = lex.pos;
                loop {
                    let at = lex.pos;
                    let Some(t) = lex.next() else { return never_closed(name) };
                    if let Some((n, "endraw")) = trailing_tag(t) {
                        self.trim = trims_right(t);
                        let text = &lex.src[from..at + n];
                        *blank = text.is_empty();
                        let Value::Str(text) = Value::str(text) else { continue };
                        break Kind::Raw(text);
                    }
                }
            }
            "comment" => {
                *blank = true;
                if self.depth >= MAX_DEPTH {
                    return fail("Nesting too deep");
                }
                let mut depth = 1;
                while depth > 0 {
                    let Some(t) = lex.next() else { return never_closed(name) };
                    match (if lex.liquid { split_tag(t) } else { tag_token(t) }).map(|t| t.0) {
                        Some("raw") => loop {
                            let Some(t) = lex.next() else { return never_closed("raw") };
                            if let Some((_, "endraw")) = trailing_tag(t) {
                                break;
                            }
                        },
                        Some("comment") => depth += 1,
                        Some("endcomment") => depth -= 1,
                        _ => {}
                    }
                    if depth == 0 && !lex.liquid {
                        self.trim = trims_right(t);
                    }
                }
                Kind::Nothing
            }
            "doc" => {
                if !is_blank(markup) {
                    return syntax("Syntax Error in 'doc' - Valid syntax: {% doc %}{% enddoc %}");
                }
                *blank = true;
                loop {
                    let Some(t) = lex.next() else { return never_closed(name) };
                    match trailing_tag(t) {
                        Some((_, "doc")) => return syntax("Syntax Error in 'doc' - Nested doc tags are not allowed"),
                        Some((n, "enddoc")) => {
                            self.trim = trims_right(t);
                            *blank &= n == 0;
                            break;
                        }
                        _ => *blank = false,
                    }
                }
                Kind::Nothing
            }
            "#" => {
                *blank = true;
                if markup.split('\n').skip(1).any(|l| !is_blank(l) && !l.trim_start_matches(is_space).starts_with('#'))
                {
                    return syntax(
                        "Syntax error in tag '#' - Each line of comments must be prefixed by the '#' character",
                    );
                }
                Kind::Nothing
            }
            _ => return Ok(None),
        }))
    }
    fn assign(&mut self, split: Option<(Text, Text)>) -> Res<(u32, &'static Expr)> {
        let Some((name, value)) = split else {
            return syntax("Syntax Error in 'assign' - Valid syntax: assign [var] = [source]");
        };
        self.start(name)?;
        let name = self.eat(T::Id)?;
        self.eat(T::End)?;
        let slot = self.slot(name);
        Ok((slot, self.variable(value)?))
    }
    fn tests(&mut self, line: u32, markup: Text) -> Res<&'static [Test]> {
        self.markup(line, markup, |p| {
            let mut tests = Vec::new();
            loop {
                let left = p.condition_operand()?;
                let (mut cmp, mut right) = (Cmp::None, Operand::Const(Value::Nil));
                if p.look(T::Comparison) {
                    cmp = match p.eat(T::Comparison)? {
                        "==" => Cmp::Eq,
                        "!=" | "<>" => Cmp::Ne,
                        "<" => Cmp::Lt,
                        ">" => Cmp::Gt,
                        "<=" => Cmp::Le,
                        ">=" => Cmp::Ge,
                        _ => Cmp::Contains,
                    };
                    right = p.condition_operand()?;
                }
                let join = if p.word("and") {
                    Join::And
                } else if p.word("or") {
                    Join::Or
                } else {
                    Join::End
                };
                tests.push(Test { left, cmp, right, join });
                if join == Join::End {
                    p.eat(T::End)?;
                    return Ok(&*p.a.take(tests));
                }
            }
        })
    }
    /// `item in collection`
    fn loop_head(&mut self, special: Text) -> Res<Loop> {
        let var = self.eat(T::Id)?;
        if !self.word("in") {
            return syntax("For loops require an 'in' clause");
        }
        let over = self.expr_text()?;
        Ok(Loop {
            name: self.a.str(&cat(&[var, "-", over])),
            var: self.slot(var),
            special: self.slot(special),
            over: self.operand(over)?,
            offset: None,
            limit: None,
            cols: None,
            resume: false,
            reversed: false,
            body: &[],
            other: None,
        })
    }
}
