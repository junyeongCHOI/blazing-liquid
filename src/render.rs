//! Executes a node tree.
use crate::num;
use crate::parse::{Body, Branch, Cmp, Cycle, Expr, Join, Key, Kind, Loop, Node, Operand, Partial, Path, Template};
use crate::value::{Arena, List, Mark, Object, Value, put, same};
use crate::{Error, Options, Res, fail};
use alloc::boxed::Box;
use alloc::collections::BTreeMap;
use alloc::string::String;
use alloc::vec::Vec;
use core::cell::Cell;
use core::cmp::Ordering;
use core::sync::atomic::{AtomicU32, Ordering::Relaxed};

const MAX_SCOPES: u32 = 100;
/// Bounds native recursion when partials and blocks nest together.
const MAX_STACK: u32 = 400;

/// One variable: the innermost local value, and the (lazily resolved) global one.
#[derive(Clone, Copy)]
struct Slot<'a> {
    local: Value<'a>,
    global: Value<'a>,
}
const UNSET: Slot = Slot { local: Value::Undefined, global: Value::Undefined };

/// Everything `{% render %}` starts afresh.
struct Scope<'a> {
    names: &'a [&'a str],
    hints: &'a [AtomicU32],
    /// Names only used by included partials; their slots follow those of `names`.
    extra: List<'a, &'a str>,
    slots: &'a mut [Slot<'a>],
    /// Locals hidden by enclosing loops and includes, oldest first.
    saved: List<'a, (usize, Value<'a>)>,
    /// Slot numbers of an included partial -> slots of this scope.
    map: Option<&'a [u32]>,
    maps: List<'a, (*const Template, &'a [u32])>,
    depth: u32,
    counters: List<'a, (usize, i64)>,
    offsets: List<'a, (&'a str, i64)>,
    loops: List<'a, &'a LoopState<'a>>,
    cycles: List<'a, (Value<'a>, usize)>,
    changed: Option<Vec<u8>>,
    /// Pending `break` (true) and `continue` (false).
    interrupts: List<'a, bool>,
    template: &'a str,
    isolated: bool,
}

pub(crate) struct Render<'a> {
    pub arena: &'a Arena,
    pub opts: &'a Options<'a>,
    data: Value<'a>,
    scope: Scope<'a>,
    /// Scopes suspended by `{% render %}`.
    outer: Vec<Scope<'a>>,
    scratch: Vec<u8>,
    errors: Vec<Error>,
    stack: u32,
    /// Set when a cached variable may live in arena space that is about to be rewound.
    pinned: bool,
    pub limited: bool,
    /// How much larger than its input the result of a filter may be: bytes, or items of an array.
    pub room: usize,
    /// Render, assign, cumulative render, cumulative assign.
    scores: [u64; 4],
    /// What is left of `Limits::filter_score`.
    pub filter_score: u64,
    captured: Option<usize>,
    /// Where the text being rendered or captured starts in the output buffer.
    base: usize,
}

struct LoopState<'a> {
    index: Cell<i64>,
    len: i64,
    name: &'a str,
    parent: Option<&'a LoopState<'a>>,
    /// Zero for `for`.
    cols: Option<i64>,
}
impl Object for LoopState<'_> {
    fn get<'a>(&'a self, key: Value<'a>, arena: &'a Arena) -> Result<Value<'a>, Error> {
        let i = self.index.get();
        let Value::Str(key) = key else { return Ok(Value::Nil) };
        Ok(match (key.get(), self.cols) {
            ("index", _) => Value::Int(i + 1),
            ("index0", _) => Value::Int(i),
            ("first", _) => Value::Bool(i == 0),
            ("last", _) => Value::Bool(i == self.len - 1),
            ("length", _) => Value::Int(self.len),
            ("rindex", _) => Value::Int(self.len - i),
            ("rindex0", _) => Value::Int(self.len - i - 1),
            ("name", None) => Value::str(self.name),
            ("parentloop", None) => self.parent.map_or(Value::Nil, |p| arena.drop_ref(p)),
            ("col", Some(c)) => Value::Int(col(i, c) + 1),
            ("col0", Some(c)) => Value::Int(col(i, c)),
            ("row", Some(c)) => Value::Int(if c > 0 { i / c } else { 0 } + 1),
            ("col_first", Some(c)) => Value::Bool(col(i, c) == 0),
            ("col_last", Some(c)) => Value::Bool(col(i, c) == c - 1),
            _ => Value::Nil,
        })
    }
    fn text<'a>(&'a self, _: &'a Arena) -> &'a str {
        if self.cols.is_none() { "Liquid::ForloopDrop" } else { "Liquid::TablerowloopDrop" }
    }
}
/// Column of cell `i`; without a usable column count the row never ends.
fn col(i: i64, cols: i64) -> i64 {
    if cols > 0 { i % cols } else { i }
}

enum Items<'a> {
    List(&'a [Value<'a>]),
    Pairs(&'a [[Value<'a>; 2]]),
    Ints(i64),
}
impl<'a> Items<'a> {
    #[inline(always)]
    fn at(&self, i: usize) -> Value<'a> {
        match self {
            Items::List(s) => s[i],
            Items::Pairs(s) => Value::array(&s[i]),
            Items::Ints(first) => Value::Int(first + i as i64),
        }
    }
}

impl Template {
    /// Renders to a string. With `strict_errors`, the first error is returned instead.
    pub fn render<'a>(&'a self, arena: &'a Arena, data: Value<'a>, opts: &'a Options<'a>) -> Result<String, Error> {
        let mut out = Vec::new();
        self.render_into(arena, data, opts, &mut out)?;
        // SAFETY: only `&str` contents and ASCII are ever appended.
        Ok(unsafe { String::from_utf8_unchecked(out) })
    }
    /// Appends UTF-8 output to `out`; returns the errors that were written inline.
    pub fn render_into<'a>(
        &'a self,
        arena: &'a Arena,
        data: Value<'a>,
        opts: &'a Options<'a>,
        out: &mut Vec<u8>,
    ) -> Result<Vec<Error>, Error> {
        let start = out.len();
        let l = &opts.limits;
        // The largest text that the limits let pass, but enough for harmless intermediate results.
        let room = [l.render_length, l.assign_score, l.cumulative_assign_score];
        let room = room.into_iter().filter(|n| *n < u64::MAX).max().map_or(u64::MAX, |n| n.max(1 << 16));
        out.reserve(self.size_hint.load(Relaxed) as usize);
        let mut r = Render {
            arena,
            opts,
            data,
            scope: Scope::new(self, arena, "", 0, false),
            outer: Vec::new(),
            scratch: Vec::new(),
            errors: Vec::new(),
            stack: 0,
            pinned: false,
            limited: opts.limits != crate::Limits::NONE,
            room: usize::try_from(room).unwrap_or(usize::MAX),
            scores: [0; 4],
            filter_score: l.filter_score,
            captured: None,
            base: start,
        };
        if let Err(e) = r.block(self.root, out) {
            let e = if e.fatal { r.report(e, 0) } else { Err(e) };
            let text = e.map_err(|e| *e)?;
            out.truncate(start);
            put(out, text.as_bytes());
        }
        let n = (out.len() - start) as u32;
        if n > self.size_hint.load(Relaxed) {
            self.size_hint.store(n, Relaxed);
        }
        Ok(r.errors)
    }
}

impl<'a> Scope<'a> {
    fn new(t: &'a Template, arena: &'a Arena, template: &'a str, depth: u32, isolated: bool) -> Self {
        Scope {
            names: t.names,
            hints: t.hints,
            extra: List::new(arena, 0),
            slots: arena.fill(t.names.len(), UNSET),
            saved: List::new(arena, 0),
            map: None,
            maps: List::new(arena, 0),
            depth,
            counters: List::new(arena, 0),
            offsets: List::new(arena, 0),
            loops: List::new(arena, 0),
            cycles: List::new(arena, 0),
            changed: None,
            interrupts: List::new(arena, 0),
            template,
            isolated,
        }
    }
    #[inline(always)]
    fn slot(&self, n: u32) -> usize {
        match self.map {
            None => n as usize,
            Some(m) => m[n as usize] as usize,
        }
    }
    fn slot_named(&mut self, name: &'a str, arena: &'a Arena) -> usize {
        if let Some(i) = self.names.iter().chain(&*self.extra).position(|n| same(n, name)) {
            return i;
        }
        self.extra.push(name);
        let i = self.names.len() + self.extra.len() - 1;
        if i >= self.slots.len() {
            let more = arena.fill(i * 2 + 2, UNSET);
            more[..self.slots.len()].copy_from_slice(self.slots);
            self.slots = more;
        }
        i
    }
    fn set(&mut self, name: &'a str, v: Value<'a>, arena: &'a Arena) {
        let slot = self.slot_named(name, arena);
        self.slots[slot].local = v;
    }
    /// Binds a loop or include local, remembering what it hides.
    fn push(&mut self, slot: usize, v: Value<'a>) {
        self.saved.push((slot, self.slots[slot].local));
        self.slots[slot].local = v;
    }
    fn pop_to(&mut self, len: usize) {
        while self.saved.len() > len {
            let (slot, v) = self.saved.pop().unwrap();
            self.slots[slot].local = v;
        }
    }
    /// `assign` and `capture` write to the outermost scope, below any loop variable.
    #[inline(always)]
    fn assign(&mut self, slot: usize, v: Value<'a>) {
        match self.saved.iter_mut().find(|s| s.0 == slot) {
            Some(s) => s.1 = v,
            None => self.slots[slot].local = v,
        }
    }
    fn deeper(&mut self) -> Res<()> {
        self.depth += 1;
        if self.depth >= MAX_SCOPES {
            self.depth -= 1;
            return fail("Nesting too deep");
        }
        Ok(())
    }
}

/// Finds `key`, trying the position where it was last seen first.
#[inline(always)]
pub(crate) fn find<'a>(pairs: &[[Value<'a>; 2]], key: &str, hint: &AtomicU32) -> Option<Value<'a>> {
    let is = |p: &[Value<'a>; 2]| matches!(&p[0], Value::Str(k) if same(k, key));
    if let Some(p) = pairs.get(hint.load(Relaxed) as usize)
        && is(p)
    {
        return Some(p[1]);
    }
    let i = pairs.iter().position(is)?;
    hint.store(i as u32, Relaxed);
    Some(pairs[i][1])
}
pub(crate) fn find_any<'a>(pairs: &[[Value<'a>; 2]], key: Value) -> Option<Value<'a>> {
    pairs.iter().find(|p| identical(p[0], key)).map(|p| p[1])
}
/// Ruby's `array[i]`.
pub(crate) fn at<'a>(items: &[Value<'a>], i: i64) -> Value<'a> {
    let i = if i < 0 { i + items.len() as i64 } else { i };
    usize::try_from(i).ok().and_then(|i| items.get(i)).copied().unwrap_or(Value::Nil)
}

impl<'a> Render<'a> {
    // ---- variables ----

    #[inline(always)]
    fn var(&mut self, n: u32) -> Value<'a> {
        let i = self.scope.slot(n);
        self.read(i)
    }
    #[inline(always)]
    fn read(&mut self, i: usize) -> Value<'a> {
        let s = &self.scope.slots[i];
        match (s.local, s.global) {
            (Value::Undefined, Value::Undefined) => self.global(i),
            (Value::Undefined, v) | (v, _) => v,
        }
    }
    #[inline(never)]
    fn global(&mut self, i: usize) -> Value<'a> {
        let names = self.scope.names;
        let name = names.get(i).copied().unwrap_or_else(|| self.scope.extra[i - names.len()]);
        let v = self.data_value(name, self.scope.hints.get(i), self.outer.len());
        self.pinned |= matches!(self.data, Value::Drop(_));
        self.scope.slots[i].global = v;
        v
    }
    fn data_value(&self, name: &'a str, hint: Option<&AtomicU32>, level: usize) -> Value<'a> {
        let v = match self.data {
            Value::Object(o) => find(o.get(), name, hint.unwrap_or(&AtomicU32::new(0))).unwrap_or(Value::Nil),
            Value::Host(_, id, host) => host.get(id, Value::str(name), hint),
            Value::Drop(d) => d.get(Value::str(name), self.arena).unwrap_or(Value::Nil),
            _ => Value::Nil,
        };
        match v {
            Value::Nil | Value::Undefined if name == "self" => Value::Scope(level as u32),
            Value::Undefined => Value::Nil,
            v => v,
        }
    }
    /// Finds a variable by name at the given level of nested renders.
    pub fn named(&self, level: usize, name: Value<'a>) -> Value<'a> {
        let Value::Str(name) = name else { return Value::Nil };
        let scope = self.outer.get(level).unwrap_or(&self.scope);
        let slot =
            scope.names.iter().chain(&*scope.extra).position(|n| same(n, &name)).map_or(UNSET, |i| scope.slots[i]);
        match (slot.local, slot.global) {
            (Value::Undefined, Value::Undefined) => self.data_value(name.get(), None, level),
            (Value::Undefined, v) | (v, _) => v,
        }
    }

    #[inline(always)]
    pub fn eval(&mut self, o: &'a Operand) -> Res<Value<'a>> {
        match o {
            Operand::Const(v) => Ok(*v),
            Operand::Var(n) => Ok(self.var(*n)),
            Operand::Path(p) => self.path(p),
            Operand::Range(ends) => {
                let mut r = [0; 2];
                for (r, o) in r.iter_mut().zip(ends.iter()) {
                    *r = match self.eval(o)? {
                        v @ (Value::Nil | Value::Str(_)) => to_i(v).unwrap_or(0),
                        v => to_integer(v)?,
                    };
                }
                Ok(Value::Range(self.arena.one(r)))
            }
        }
    }
    fn eval_opt(&mut self, o: &'a Option<Operand>) -> Res<Option<Value<'a>>> {
        o.as_ref().map(|o| self.eval(o)).transpose()
    }
    fn path(&mut self, p: &'a Path) -> Res<Value<'a>> {
        let mut v = self.var(p.root);
        for k in p.keys {
            let key = match &k.op {
                Operand::Const(c) => *c,
                o => self.eval(o)?.prim(self.arena),
            };
            // Most common case first: a named property of an object.
            if let (Value::Object(o), Value::Str(s)) = (v, key)
                && let Some(x) = find(o.get(), s.get(), &k.hint)
            {
                v = x;
                continue;
            }
            v = self.member(v, key, k)?;
            if v.is_nil() {
                return Ok(Value::Nil);
            }
        }
        Ok(v)
    }
    fn member(&mut self, v: Value<'a>, key: Value<'a>, k: &Key) -> Res<Value<'a>> {
        if let Value::Host(_, id, host) = v {
            let x = host.get(id, key, matches!(k.op, Operand::Const(_)).then_some(&k.hint));
            if !matches!(x, Value::Undefined) {
                return Ok(x);
            }
        }
        match (v, key) {
            (Value::Array(s), Value::Int(i)) => return Ok(at(s.get(), i)),
            (Value::Object(o), key) if !matches!(key, Value::Str(_)) => {
                return Ok(find_any(o.get(), key).unwrap_or(Value::Nil));
            }
            (Value::Scope(level), key) => return Ok(self.named(level as usize, key)),
            (Value::Drop(d), key) => return Ok(d.get(key, self.arena)?),
            _ => {}
        }
        let Value::Str(name) = key else { return Ok(Value::Nil) };
        if !k.command {
            return Ok(Value::Nil);
        }
        Ok(match (name.get(), v) {
            ("size", v) => size(v).map_or(Value::Nil, Value::Int),
            ("first", v) => crate::filters::first(v),
            ("last", v) => crate::filters::last(v),
            _ => Value::Nil,
        })
    }

    /// Evaluates a filter chain. With `out`, a final text filter writes straight into it and the
    /// result is `Undefined`.
    fn expr(&mut self, e: &'a Expr, mut out: Option<&mut Vec<u8>>) -> Res<Value<'a>> {
        let mut v = self.eval(&e.base)?;
        for (i, c) in e.filters.iter().enumerate() {
            let (mut args, mut n) = ([Value::Nil; 4], 0);
            for a in c.args.iter().take(args.len()) {
                args[n] = self.eval(a)?;
                n += 1;
            }
            let mut given = c.args.len();
            if !c.named.is_empty() {
                let o = self.arena.fill(c.named.len(), [Value::Nil; 2]);
                for (o, (k, a)) in o.iter_mut().zip(c.named) {
                    *o = [Value::str(k), self.eval(a)?];
                }
                if n < args.len() {
                    args[n] = Value::object(o);
                    n += 1;
                }
                given += 1;
            }
            let Some(f) = c.filter else { continue };
            f.check(given)?;
            // Hosts keep the names they get a hint for, so only those written in the template have one.
            let hint = matches!(c.args.first(), Some(Operand::Const(_))).then_some(&c.hint);
            if i + 1 == e.filters.len()
                && let Some(out) = out.take()
            {
                return self.filter(f.id, v, &args[..n], hint, true, out);
            }
            let mut buf = core::mem::take(&mut self.scratch);
            buf.clear();
            let r = self.filter(f.id, v, &args[..n], hint, false, &mut buf);
            v = match r? {
                // SAFETY: filters only append valid UTF-8.
                Value::Undefined => Value::str(self.arena.str(unsafe { core::str::from_utf8_unchecked(&buf) })),
                v => v,
            };
            self.scratch = buf;
        }
        Ok(v)
    }

    /// Between `mark` and `release` only temporaries may be allocated, apart from globals.
    #[inline(always)]
    fn mark(&mut self) -> Mark {
        self.pinned = false;
        self.arena.mark()
    }
    #[inline(always)]
    fn release(&mut self, m: Mark) {
        if !self.pinned {
            // SAFETY: by the contract above, nobody holds on to what was allocated since.
            unsafe { self.arena.rewind(m) };
        }
    }

    // ---- errors and limits ----

    /// Records an error; the text to print, or the error itself in strict mode.
    #[cold]
    fn report(&mut self, mut e: Box<Error>, line: u32) -> Res<String> {
        if e.template.is_empty() {
            e.template = self.scope.template.into();
        }
        if e.line == 0 {
            e.line = line;
        }
        if self.opts.strict_errors {
            return Err(e);
        }
        let text = e.full();
        self.errors.push(*e);
        Ok(text)
    }
    pub fn score(&mut self, kind: usize, n: u64) -> Res<()> {
        let l = &self.opts.limits;
        let max = [l.render_score, l.assign_score, l.cumulative_render_score, l.cumulative_assign_score];
        for k in [kind, kind + 2] {
            self.scores[k] = self.scores[k].saturating_add(n);
        }
        if self.scores[kind] > max[kind] || self.scores[kind + 2] > max[kind + 2] { exhausted() } else { Ok(()) }
    }
    fn write_score(&mut self, len: usize) -> Res<()> {
        if let Some(last) = self.captured {
            self.captured = Some(len);
            return self.score(1, len.saturating_sub(last) as u64);
        }
        if (len - self.base) as u64 > self.opts.limits.render_length { exhausted() } else { Ok(()) }
    }

    // ---- nodes ----

    fn block(&mut self, body: Body, out: &mut Vec<u8>) -> Res<()> {
        if self.limited {
            self.score(0, body.len() as u64)?;
        }
        if self.stack >= MAX_STACK {
            return fail("Nesting too deep");
        }
        self.stack += 1;
        for n in body {
            if let Kind::Text(s) = &n.kind {
                put(out, s.as_bytes());
            } else {
                if let Err(e) = self.node(n, out) {
                    if e.fatal {
                        return Err(e);
                    }
                    let text = self.report(e, n.line)?;
                    if !n.blank {
                        put(out, text.as_bytes());
                    }
                }
                if !self.scope.interrupts.is_empty() {
                    break;
                }
            }
            if self.limited {
                self.write_score(out.len())?;
            }
        }
        self.stack -= 1;
        Ok(())
    }

    #[inline(always)]
    fn node(&mut self, n: &'a Node, out: &mut Vec<u8>) -> Res<()> {
        match &n.kind {
            Kind::Text(s) | Kind::Raw(s) => put(out, s.as_bytes()),
            Kind::Echo(e) => {
                let (mark, len) = (self.mark(), out.len());
                let v = if e.filters.is_empty() { self.eval(&e.base) } else { self.expr(e, Some(out)) };
                match v {
                    Ok(Value::Undefined) => {}
                    Ok(v) => write(v, self.arena, out),
                    Err(e) => {
                        out.truncate(len);
                        return Err(e);
                    }
                }
                self.release(mark);
            }
            Kind::Assign(slot, e) => {
                let v = self.expr(e, None)?;
                let slot = self.scope.slot(*slot);
                self.scope.assign(slot, v);
                if self.limited {
                    self.score(1, assign_score(v))?;
                }
            }
            Kind::Capture(slot, body) => {
                let start = out.len();
                let old = (self.captured.replace(start), core::mem::replace(&mut self.base, start));
                let r = self.block(body, out);
                (self.captured, self.base) = old;
                // SAFETY: rendering only appends valid UTF-8.
                let s = r.map(|_| self.arena.str(unsafe { core::str::from_utf8_unchecked(&out[start..]) }));
                out.truncate(start);
                let s = s?;
                let slot = self.scope.slot(*slot);
                self.scope.assign(slot, Value::str(s));
            }
            Kind::If(branches) => {
                if let Some(body) = self.branch(branches, false)? {
                    return self.block(body, out);
                }
            }
            Kind::Unless(branches) => {
                if let Some(body) = self.branch(branches, true)? {
                    return self.block(body, out);
                }
            }
            Kind::Case(c) => {
                let mut other = true;
                for (value, body) in c.arms {
                    if self.arm(&c.left, value, &mut other)? {
                        self.block(body, out)?;
                    }
                }
            }
            Kind::For(l) => return self.for_loop(l, out),
            Kind::TableRow(l) => return self.table_row(l, out),
            Kind::Cycle(c) => return self.cycle(c, out),
            Kind::Count(slot, up) => self.count(*slot, *up, out),
            Kind::IfChanged(body) => {
                let start = out.len();
                self.block(body, out)?;
                if self.scope.changed.as_deref() == Some(&out[start..]) {
                    out.truncate(start);
                } else {
                    let last = self.scope.changed.get_or_insert_default();
                    last.clear();
                    last.extend_from_slice(&out[start..]);
                }
            }
            Kind::Partial(p) => return self.partial(p, out),
            Kind::Break => self.scope.interrupts.push(true),
            Kind::Continue => self.scope.interrupts.push(false),
            Kind::Nothing => {}
        }
        Ok(())
    }

    // Kept out of `node`, whose stack frame every level of nesting repeats.

    #[inline(never)]
    fn arm(&mut self, left: &'a Operand, value: &'a Option<Operand>, other: &mut bool) -> Res<bool> {
        let Some(v) = value else { return Ok(*other) };
        let left = self.eval(left)?.prim(self.arena);
        let hit = equal(left, self.eval(v)?.prim(self.arena));
        *other &= !hit;
        Ok(hit)
    }
    /// The body to render, if any condition holds.
    #[inline(never)]
    fn branch(&mut self, branches: &'a [Branch], unless: bool) -> Res<Option<Body>> {
        for (i, b) in branches.iter().enumerate() {
            let mark = self.mark();
            let hit = self.test(b)?;
            self.release(mark);
            if hit != (unless && i == 0) {
                return Ok(Some(b.body));
            }
        }
        Ok(None)
    }
    #[inline(always)]
    fn test(&mut self, b: &'a Branch) -> Res<bool> {
        let mut hit = true;
        for t in b.tests {
            let left = self.eval(&t.left)?.prim(self.arena);
            hit = if t.cmp == Cmp::None {
                left.truthy()
            } else {
                let right = self.eval(&t.right)?.prim(self.arena);
                match t.cmp {
                    Cmp::Eq => equal(left, right),
                    Cmp::Ne => !equal(left, right),
                    Cmp::Contains => contains(left, right, self.arena),
                    op => {
                        let o = match (left, right) {
                            (Value::Int(a), Value::Int(b)) => Some(a.cmp(&b)),
                            _ => relate(left, right)?,
                        };
                        match op {
                            Cmp::Lt => o == Some(Ordering::Less),
                            Cmp::Gt => o == Some(Ordering::Greater),
                            Cmp::Le => o.is_some_and(Ordering::is_le),
                            _ => o.is_some_and(Ordering::is_ge),
                        }
                    }
                }
            };
            match t.join {
                Join::Or if hit => break,
                Join::And if !hit => break,
                _ => {}
            }
        }
        Ok(hit)
    }

    #[inline(never)]
    fn cycle(&mut self, c: &'a Cycle, out: &mut Vec<u8>) -> Res<()> {
        let key = self.eval(&c.key)?;
        let i = self.scope.cycles.iter().position(|x| identical(x.0, key)).unwrap_or_else(|| {
            self.scope.cycles.push((key, 0));
            self.scope.cycles.len() - 1
        });
        let at = self.scope.cycles[i].1;
        if let Some(o) = c.values.get(at) {
            let v = self.eval(o)?;
            write(v, self.arena, out);
        }
        self.scope.cycles[i].1 = if at + 1 >= c.values.len() { 0 } else { at + 1 };
        Ok(())
    }
    #[inline(never)]
    fn count(&mut self, slot: u32, up: bool, out: &mut Vec<u8>) {
        let slot = self.scope.slot(slot);
        let i = self.scope.counters.iter().position(|c| c.0 == slot).unwrap_or_else(|| {
            self.scope.counters.push((slot, 0));
            self.scope.counters.len() - 1
        });
        let c = &mut self.scope.counters[i].1;
        let before = *c;
        *c += if up { 1 } else { -1 };
        num::write_int(if up { before } else { *c }, out);
        self.scope.slots[slot].global = Value::Int(*c);
    }

    /// The part of a collection selected by `offset` and `limit`: (items, first index, length).
    fn segment(&mut self, v: Value<'a>, from: i64, to: Option<i64>) -> (Items<'a>, i64, i64) {
        let (items, len) = match v.plain() {
            // Strings are a single item, whatever the offset.
            Value::Str(s) => return (Items::List(self.arena.slice(&[v])), 0, !s.is_empty() as i64),
            Value::Array(s) => (Items::List(s.get()), s.len() as i64),
            Value::Object(s) => (Items::Pairs(s.get()), s.len() as i64),
            Value::Range(r) => (Items::Ints(r[0]), range_len(r)),
            Value::Drop(d) => {
                let s = d.items(self.arena).unwrap_or(&[]);
                (Items::List(s), s.len() as i64)
            }
            _ => (Items::List(&[]), 0),
        };
        let from = from.max(0);
        (items, from, (to.unwrap_or(len).min(len) - from).max(0))
    }

    fn for_loop(&mut self, l: &'a Loop, out: &mut Vec<u8>) -> Res<()> {
        let from = if l.resume {
            self.scope.offsets.iter().find(|o| same(o.0, l.name)).map_or(0, |o| o.1)
        } else {
            match self.eval_opt(&l.offset)? {
                None | Some(Value::Nil) => 0,
                Some(v) => to_integer(v)?,
            }
        };
        let over = self.eval(&l.over)?;
        let to = match self.eval_opt(&l.limit)? {
            None | Some(Value::Nil) => None,
            Some(v) => Some(to_integer(v)?.saturating_add(from)),
        };
        let (items, first, len) = self.segment(over, from, to);
        let next = from.saturating_add(len);
        match self.scope.offsets.iter_mut().find(|o| same(o.0, l.name)) {
            Some(o) => o.1 = next,
            None => self.scope.offsets.push((l.name, next)),
        }
        if len == 0 {
            return l.other.map_or(Ok(()), |b| self.block(b, out));
        }
        self.scope.deeper()?;
        let state =
            LoopState { index: Cell::new(0), len, name: l.name, parent: self.scope.loops.last().copied(), cols: None };
        let state: &'a LoopState = self.arena.one(state);
        let saved = self.scope.saved.len();
        self.scope.loops.push(state);
        let (special, var) = (self.scope.slot(l.special), self.scope.slot(l.var));
        self.scope.push(special, self.arena.drop_ref(state));
        self.scope.push(var, Value::Nil);
        // A body scores by its nodes, so an empty one would run for free.
        let counted = self.limited && (matches!(items, Items::Ints(_)) || l.body.is_empty());
        let mut result = Ok(());
        for i in 0..len {
            let at = first + if l.reversed { len - 1 - i } else { i };
            self.scope.slots[var].local = items.at(at as usize);
            result = if counted { self.score(0, 1) } else { Ok(()) }.and_then(|_| self.block(l.body, out));
            state.index.set(i + 1);
            if result.is_err() || self.scope.interrupts.pop() == Some(true) {
                break;
            }
        }
        self.scope.pop_to(saved);
        self.scope.loops.pop();
        self.scope.depth -= 1;
        result
    }

    fn table_row(&mut self, l: &'a Loop, out: &mut Vec<u8>) -> Res<()> {
        let over = self.eval(&l.over)?;
        if !over.truthy() {
            return Ok(());
        }
        let int = |v: Option<Value<'a>>| {
            v.map(|v| to_i(v).ok_or_else(|| Box::new(Error::new("invalid integer")))).transpose()
        };
        let from = int(self.eval_opt(&l.offset)?)?.unwrap_or(0);
        let to = int(self.eval_opt(&l.limit)?)?.map(|n| n.saturating_add(from));
        let (items, first, len) = self.segment(over, from, to);
        let cols = int(self.eval_opt(&l.cols)?)?.unwrap_or(len);
        put(out, b"<tr class=\"row1\">\n");
        self.scope.deeper()?;
        let state: &'a LoopState =
            self.arena.one(LoopState { index: Cell::new(0), len, name: "", parent: None, cols: Some(cols) });
        let saved = self.scope.saved.len();
        let (special, var) = (self.scope.slot(l.special), self.scope.slot(l.var));
        self.scope.push(special, self.arena.drop_ref(state));
        self.scope.push(var, Value::Nil);
        // A body scores by its nodes, so an empty one would run for free.
        let counted = self.limited && (matches!(items, Items::Ints(_)) || l.body.is_empty());
        let mut result = Ok(());
        for i in 0..len {
            self.scope.slots[var].local = items.at((first + i) as usize);
            let c = col(i, cols);
            put(out, b"<td class=\"col");
            num::write_int(c + 1, out);
            put(out, b"\">");
            result = if counted { self.score(0, 1) } else { Ok(()) }.and_then(|_| self.block(l.body, out));
            put(out, b"</td>");
            state.index.set(i + 1);
            if result.is_err() || self.scope.interrupts.pop() == Some(true) {
                break;
            }
            if c == cols - 1 && i != len - 1 {
                put(out, b"</tr>\n<tr class=\"row");
                num::write_int(i / cols + 2, out);
                put(out, b"\">");
            }
            if self.limited {
                result = self.write_score(out.len());
                if result.is_err() {
                    break;
                }
            }
        }
        self.scope.pop_to(saved);
        self.scope.depth -= 1;
        put(out, b"</tr>\n");
        result
    }

    // ---- partials ----

    fn partial(&mut self, p: &'a Partial, out: &mut Vec<u8>) -> Res<()> {
        if !p.isolated && self.scope.isolated {
            let e = Box::new(Error::new("include usage is not allowed in this context"));
            // Already handled here: the line comes from the enclosing `block`.
            return Err(e);
        }
        let Value::Str(name) = self.eval(&p.name)? else {
            return fail("Argument error in tag 'include' - Illegal template name");
        };
        let name = name.get();
        let t = match self.opts.partials {
            None => return fail("This liquid context does not allow includes."),
            Some(all) => match all.get(name, &p.hint) {
                None => return fail(&crate::cat(&["Could not find asset ", name])),
                Some(Ok(t)) => t,
                Some(Err(e)) => {
                    let template = if e.template.is_empty() { name.into() } else { e.template.clone() };
                    return Err(Box::new(Error { template, ..e.clone() }));
                }
            },
        };
        let local = p.alias.unwrap_or_else(|| name.rsplit('/').next().unwrap_or(name));
        let with = self.eval_opt(&p.with)?;
        if p.isolated {
            self.isolated(p, t, name, local, with, out)
        } else {
            self.include(p, t, name, local, with, out)
        }
    }

    #[inline(never)]
    fn suspend(&mut self, t: &'a Template, name: &'a str) {
        let inner = Scope::new(t, self.arena, name, self.scope.depth + 1, true);
        self.outer.push(core::mem::replace(&mut self.scope, inner));
    }
    #[inline(never)]
    fn resume(&mut self) {
        self.scope = self.outer.pop().unwrap();
    }
    fn isolated(
        &mut self,
        p: &'a Partial,
        t: &'a Template,
        name: &'a str,
        local: &'a str,
        with: Option<Value<'a>>,
        out: &mut Vec<u8>,
    ) -> Res<()> {
        let mut with = with.unwrap_or(Value::Nil);
        if p.each {
            with = with.plain();
        }
        let (items, len) = match (p.each, with) {
            (true, Value::Array(_) | Value::Object(_) | Value::Range(_)) => {
                let (items, _, len) = self.segment(with, 0, None);
                (Some(items), len)
            }
            (true, Value::Drop(d)) if d.items(self.arena).is_some() => {
                let (items, _, len) = self.segment(with, 0, None);
                (Some(items), len)
            }
            _ => (None, 1),
        };
        let state: &'a LoopState =
            self.arena.one(LoopState { index: Cell::new(0), len, name, parent: None, cols: None });
        if len == 0 {
            return Ok(());
        }
        if self.scope.depth + 1 > MAX_SCOPES {
            return fail("Nesting too deep");
        }
        // Evaluated in this scope, whose cached globals must survive the rewinding below.
        let attrs = self.arena.fill(p.attrs.len(), Value::Nil);
        for (o, (_, v)) in attrs.iter_mut().zip(p.attrs) {
            *o = self.eval(v)?;
        }
        let mark = self.arena.mark();
        for i in 0..len {
            self.suspend(t, name);
            if items.is_some() {
                state.index.set(i);
                self.scope.set("forloop", self.arena.drop_ref(state), self.arena);
            }
            for ((k, _), v) in p.attrs.iter().zip(&*attrs) {
                self.scope.set(k, *v, self.arena);
            }
            let v = items.as_ref().map_or(with, |s| s.at(i as usize));
            if !v.is_nil() {
                self.scope.set(local, v, self.arena);
            }
            let result = self.run(t, out);
            self.resume();
            result?;
            // SAFETY: the inner scope is gone and its output copied; errors own their data.
            unsafe { self.arena.rewind(mark) };
        }
        Ok(())
    }

    fn include(
        &mut self,
        p: &'a Partial,
        t: &'a Template,
        name: &'a str,
        local: &'a str,
        with: Option<Value<'a>>,
        out: &mut Vec<u8>,
    ) -> Res<()> {
        let with = with.unwrap_or_else(|| self.named(self.outer.len(), Value::str(name)));
        self.scope.deeper()?;
        let saved = self.scope.saved.len();
        let mut result = Ok(());
        for (k, v) in p.attrs {
            match self.eval(v) {
                Ok(v) => {
                    let slot = self.scope.slot_named(k, self.arena);
                    self.scope.push(slot, v);
                }
                Err(e) => {
                    result = Err(e);
                    break;
                }
            }
        }
        if result.is_ok() {
            let slot = self.scope.slot_named(local, self.arena);
            let map = match self.scope.maps.iter().find(|m| core::ptr::eq(m.0, t)) {
                Some(m) => m.1,
                None => {
                    let map = self.arena.fill(t.names.len(), 0);
                    for (m, n) in map.iter_mut().zip(t.names) {
                        *m = self.scope.slot_named(n, self.arena) as u32;
                    }
                    let map = &*map;
                    self.scope.maps.push((t, map));
                    map
                }
            };
            let outer = (self.scope.map.replace(map), core::mem::replace(&mut self.scope.template, name));
            self.scope.push(slot, with);
            if let Some(items) = with.elements() {
                for v in items {
                    self.scope.slots[slot].local = *v;
                    result = self.run(t, out);
                    if result.is_err() {
                        break;
                    }
                }
            } else {
                result = self.run(t, out);
            }
            (self.scope.map, self.scope.template) = outer;
        }
        self.scope.pop_to(saved);
        self.scope.depth -= 1;
        result
    }

    /// Renders a partial's body with the per-template accounting of the reference.
    fn run(&mut self, t: &'a Template, out: &mut Vec<u8>) -> Res<()> {
        (self.scores[0], self.scores[1], self.captured) = (0, 0, None);
        let stack = self.stack;
        match self.block(t.root, out) {
            Err(e) if e.fatal => {
                self.stack = stack;
                self.report(e, 0).map(|_| ())
            }
            r => r,
        }
    }
}

pub(crate) fn exhausted<T>() -> Res<T> {
    Err(Box::new(Error { fatal: true, ..Error::new("Memory limits exceeded") }))
}

// ---- value semantics ----

pub(crate) fn range_len(r: &[i64; 2]) -> i64 {
    r[1].saturating_sub(r[0]).saturating_add(1).max(0)
}
/// Ruby's `size`, for the types that have one.
pub(crate) fn size(v: Value) -> Option<i64> {
    Some(match v {
        Value::Str(s) => s.chars().count() as i64,
        Value::Array(s) => s.len() as i64,
        Value::Object(s) => s.len() as i64,
        Value::Int(_) => 8,
        Value::Big(s) => num::int_size(s),
        Value::Range(r) => range_len(r),
        Value::Host(..) => return size(v.plain()),
        _ => return None,
    })
}
fn clamp(b: num::Big) -> i64 {
    match b {
        num::Big::Small(v) => v.clamp(i64::MIN as i128, i64::MAX as i128) as i64,
        num::Big::Large(neg, _) => {
            if neg {
                i64::MIN
            } else {
                i64::MAX
            }
        }
    }
}
/// Ruby's `to_i`; `None` where the method does not exist.
pub(crate) fn to_i(v: Value) -> Option<i64> {
    match v {
        Value::Nil => Some(0),
        Value::Int(i) => Some(i),
        Value::Float(f) => Some(f as i64),
        Value::Str(s) | Value::Big(s) => Some(clamp(num::str_to_int(&s))),
        _ => None,
    }
}
/// Ruby's strict `Integer(value.to_s)`.
pub(crate) fn to_integer(v: Value) -> Res<i64> {
    let parsed = match v {
        Value::Int(i) => return Ok(i),
        Value::Big(_) => to_i(v),
        Value::Str(s) => {
            let s = s.trim_matches(crate::is_space);
            let (sign, mut digits) = match s.strip_prefix(['-', '+']) {
                Some(d) => (&s[..1], d),
                None => ("", s),
            };
            // Ruby's slow path, taken for separators and large numbers, stops at a NUL.
            if let Some((head, _)) = digits.split_once('\0')
                && head.trim_end_matches(crate::is_space).parse::<u64>().is_err()
            {
                digits = head.trim_end_matches(crate::is_space);
            }
            let lower = digits.to_ascii_lowercase();
            let (radix, digits) = match lower.as_bytes() {
                [b'0', b'x', ..] => (16, &lower[2..]),
                [b'0', b'b', ..] => (2, &lower[2..]),
                [b'0', b'o', ..] => (8, &lower[2..]),
                [b'0', _, ..] => (8, &lower[1..]),
                _ => (10, &lower[..]),
            };
            let ok = digits.starts_with(|c: char| c.is_ascii_alphanumeric())
                && !digits.ends_with('_')
                && !digits.contains("__");
            let all = radix == 10 && digits.bytes().all(|c| c.is_ascii_digit() || c == b'_');
            match i64::from_str_radix(&crate::cat(&[sign, &digits.replace('_', "")]), radix) {
                Ok(i) if ok => Some(i),
                Err(_) if ok && all => Some(if sign == "-" { i64::MIN } else { i64::MAX }),
                _ => None,
            }
        }
        _ => None,
    };
    parsed.map_or_else(|| fail("invalid integer"), Ok)
}

/// Liquid's `==`.
pub(crate) fn equal(a: Value, b: Value) -> bool {
    equal_in(a, b, &mut 0)
}
/// `equal` that adds to `work` how much it looked at.
fn equal_in(a: Value, b: Value, work: &mut u64) -> bool {
    *work += 1;
    match (a, b) {
        (Value::Str(a), Value::Str(b)) => {
            *work += (a.len().min(b.len()) >> 6) as u64;
            same(&a, &b)
        }
        (Value::Int(a), Value::Int(b)) => a == b,
        (Value::Blank | Value::Empty, Value::Blank | Value::Empty) => false,
        (Value::Blank, v) | (v, Value::Blank) => v.is_blank(),
        (Value::Empty, v) | (v, Value::Empty) => v.is_empty(),
        (Value::Bool(a), Value::Bool(b)) => a == b,
        (Value::Array(a), Value::Array(b)) => {
            a.len() == b.len() && a.iter().zip(b.iter()).all(|(a, b)| equal_in(*a, *b, work))
        }
        (Value::Object(a), Value::Object(b)) => a.len() == b.len() && equal_members(&a, &b, work),
        (Value::Range(a), Value::Range(b)) => a == b,
        (Value::Scope(a), Value::Scope(b)) => a == b,
        (Value::Host(..), _) | (_, Value::Host(..)) => equal_in(a.plain(), b.plain(), work),
        (Value::Drop(a), Value::Drop(b)) => core::ptr::addr_eq(*a as *const dyn Object, *b as *const dyn Object),
        (a, b) => a.is_nil() && b.is_nil() || num::compare(a, b) == Some(Ordering::Equal),
    }
}
/// Objects of the same size. Mostly their keys have the same order, too.
fn equal_members(a: &[[Value; 2]], b: &[[Value; 2]], work: &mut u64) -> bool {
    /// Tells keys apart like `identical`, for the types that most keys have.
    fn sortable<'a>(key: Value<'a>) -> Option<(i64, &'a str)> {
        match key {
            Value::Int(i) => Some((i, "")),
            // Without the empty text, no text is the same as an integer.
            Value::Str(s) if !s.is_empty() => Some((0, s.get())),
            _ => None,
        }
    }
    let mut index = BTreeMap::new();
    a.iter().zip(b).all(|(p, q)| {
        let found = match sortable(p[0]) {
            _ if identical(q[0], p[0]) => Some(q[1]),
            Some(key) if b.len() > 32 => {
                if index.is_empty() {
                    *work += b.len() as u64;
                    // Of equal keys, the first one counts.
                    index.extend(b.iter().rev().filter_map(|p| Some((sortable(p[0])?, p[1]))));
                }
                index.get(&key).copied()
            }
            _ => {
                *work += b.len() as u64;
                find_any(b, p[0])
            }
        };
        found.is_some_and(|v| equal_in(p[1], v, work))
    })
}
/// Ruby's `eql?`: like `equal`, but 1 and 1.0 differ. Used for hash keys and `uniq`.
pub(crate) fn identical(a: Value, b: Value) -> bool {
    identical_in(a, b, &mut 0)
}
pub(crate) fn identical_in(a: Value, b: Value, work: &mut u64) -> bool {
    match (a, b) {
        (Value::Int(_) | Value::Big(_), Value::Float(_)) | (Value::Float(_), Value::Int(_) | Value::Big(_)) => false,
        (Value::Host(..), _) | (_, Value::Host(..)) => identical_in(a.plain(), b.plain(), work),
        (Value::Array(a), Value::Array(b)) => {
            a.len() == b.len() && a.iter().zip(b.iter()).all(|(a, b)| identical_in(*a, *b, work))
        }
        (a, b) => equal_in(a, b, work),
    }
}
fn contains(a: Value, b: Value, arena: &Arena) -> bool {
    if !b.truthy() {
        return false;
    }
    match a.plain() {
        Value::Str(s) => s.contains(text(b, arena)),
        Value::Array(s) => !matches!(b, Value::Blank | Value::Empty) && s.iter().any(|v| equal(*v, b)),
        Value::Object(s) => find_any(&s, b).is_some(),
        Value::Range(r) => {
            let is = |i, f: fn(Ordering) -> bool| num::compare(b, Value::Int(i)).is_some_and(f);
            is(r[0], Ordering::is_ge) && is(r[1], Ordering::is_le)
        }
        Value::Drop(d) => d.items(arena).is_some_and(|s| s.iter().any(|v| equal(*v, b))),
        _ => false,
    }
}
/// `<`, `>` and friends. Only numbers and strings are ordered; mixing them is an error.
fn relate(a: Value, b: Value) -> Res<Option<Ordering>> {
    let class = |v| match v {
        Value::Int(_) | Value::Big(_) => Some("Integer"),
        Value::Float(_) => Some("Float"),
        Value::Str(_) => Some("String"),
        _ => None,
    };
    let (Some(x), Some(y)) = (class(a), class(b)) else { return Ok(None) };
    match (a, b) {
        (Value::Str(a), Value::Str(b)) => Ok(Some(a.get().cmp(b.get()))),
        (Value::Str(_), _) | (_, Value::Str(_)) => {
            let mut shown = Vec::new();
            if let Value::Int(_) | Value::Float(_) = b {
                inspect(b, &Arena::new(), &mut shown)
            } else {
                shown.extend(y.bytes())
            }
            fail(&crate::cat(&["comparison of ", x, " with ", &String::from_utf8_lossy(&shown), " failed"]))
        }
        _ => Ok(num::compare(a, b)),
    }
}

/// `{{ v }}`: arrays are concatenated, everything else is `to_s`.
#[inline(always)]
fn write(v: Value, a: &Arena, out: &mut Vec<u8>) {
    match v {
        Value::Str(s) => put(out, s.as_bytes()),
        Value::Int(i) => num::write_int(i, out),
        v => write_slow(v, a, out),
    }
}
fn write_slow(v: Value, a: &Arena, out: &mut Vec<u8>) {
    match v.plain() {
        Value::Array(s) => s.iter().for_each(|v| write(*v, a, out)),
        v => write_text(v, a, out),
    }
}
/// Ruby's `to_s`, with arrays and objects in `inspect` form.
pub(crate) fn write_text(v: Value, a: &Arena, out: &mut Vec<u8>) {
    match v {
        Value::Nil | Value::Undefined | Value::Blank | Value::Empty => {}
        Value::Str(s) => put(out, s.as_bytes()),
        v => inspect(v, a, out),
    }
}
pub(crate) fn text<'a>(v: Value<'a>, a: &'a Arena) -> &'a str {
    match v {
        Value::Str(s) => s.get(),
        Value::Nil => "",
        Value::Int(i) => a.str(num::int_text(i, &mut [0; 20])),
        v => {
            let mut buf = Vec::new();
            write_text(v, a, &mut buf);
            // SAFETY: `write_text` only appends valid UTF-8.
            a.str(unsafe { core::str::from_utf8_unchecked(&buf) })
        }
    }
}
/// Ruby's `inspect`.
pub(crate) fn inspect(v: Value, a: &Arena, out: &mut Vec<u8>) {
    let sep = |out: &mut Vec<u8>, i| {
        if i > 0 {
            put(out, b", ")
        }
    };
    match v {
        Value::Nil | Value::Undefined | Value::Blank | Value::Empty => put(out, b"nil"),
        Value::Bool(b) => out.extend_from_slice(if b { b"true" } else { b"false" }),
        Value::Int(i) => num::write_int(i, out),
        Value::Float(f) => num::write_float(f, out),
        Value::Big(s) => put(out, s.as_bytes()),
        Value::Range(r) => {
            num::write_int(r[0], out);
            put(out, b"..");
            num::write_int(r[1], out);
        }
        Value::Drop(d) => out.extend_from_slice(d.text(a).as_bytes()),
        Value::Host(..) => inspect(v.plain(), a, out),
        Value::Scope(_) => put(out, b"Liquid::SelfDrop"),
        Value::Array(s) => {
            out.push(b'[');
            for (i, v) in s.iter().enumerate() {
                sep(out, i);
                inspect(*v, a, out);
            }
            out.push(b']');
        }
        Value::Object(s) => {
            out.push(b'{');
            for (i, p) in s.iter().enumerate() {
                sep(out, i);
                inspect(p[0], a, out);
                put(out, b"=>");
                inspect(p[1], a, out);
            }
            out.push(b'}');
        }
        Value::Str(s) => {
            out.push(b'"');
            let b = s.as_bytes();
            for (i, &c) in b.iter().enumerate() {
                let short = match c {
                    b'"' | b'\\' => c,
                    b'\n' => b'n',
                    b'\t' => b't',
                    b'\r' => b'r',
                    0x0c => b'f',
                    0x0b => b'v',
                    0x08 => b'b',
                    0x07 => b'a',
                    0x1b => b'e',
                    b'#' if matches!(b.get(i + 1), Some(b'{' | b'$' | b'@')) => c,
                    0..0x20 | 0x7f => {
                        let hex = b"0123456789ABCDEF";
                        out.extend_from_slice(if c == 0x7f { b"\\x" } else { b"\\u00" });
                        out.extend([hex[c as usize >> 4], hex[c as usize & 15]]);
                        continue;
                    }
                    _ => {
                        out.push(c);
                        continue;
                    }
                };
                out.extend([b'\\', short]);
            }
            out.push(b'"');
        }
    }
}
/// Containers that are still with the host count once: assigning them copies nothing.
fn assign_score(v: Value) -> u64 {
    match v {
        Value::Str(s) => s.len() as u64,
        Value::Array(s) => s.iter().map(|v| assign_score(*v)).sum::<u64>() + 1,
        Value::Object(s) => s.iter().flatten().map(|v| assign_score(*v)).sum::<u64>() + 1,
        _ => 1,
    }
}
