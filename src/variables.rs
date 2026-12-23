//! Which variables a template takes from its data.
use crate::Template;
use crate::parse::{Body, Expr, Kind, Loop, Operand};
use crate::value::Value;
use alloc::collections::{BTreeMap, BTreeSet};
use alloc::vec::Vec;

impl Template {
    /// The variables that the template may read from its data, each once, in order of appearance.
    /// Those it always sets before it reads them are left out, and partials are not looked into.
    /// `self` stands for any variable, as in `{{ self[name] }}`.
    pub fn variables(&self) -> Vec<&str> {
        let mut w =
            Walk { names: self.names, set: BTreeMap::new(), undo: Vec::new(), seen: BTreeSet::new(), out: Vec::new() };
        w.body(self.root);
        w.out
    }
}

struct Walk<'a> {
    names: &'a [&'a str],
    /// How often each name is set at this point; what may be skipped does not count after it.
    set: BTreeMap<&'a str, u32>,
    undo: Vec<&'a str>,
    seen: BTreeSet<&'a str>,
    out: Vec<&'a str>,
}
impl<'a> Walk<'a> {
    fn read(&mut self, name: &'a str) {
        if self.set.get(name).is_none_or(|n| *n == 0) && self.seen.insert(name) {
            self.out.push(name);
        }
    }
    fn assign(&mut self, slot: u32) {
        let name = self.names[slot as usize];
        *self.set.entry(name).or_default() += 1;
        self.undo.push(name);
    }
    /// Walks what may not be rendered at all.
    fn maybe(&mut self, f: impl FnOnce(&mut Self)) {
        let n = self.undo.len();
        f(self);
        for name in self.undo.drain(n..) {
            *self.set.entry(name).or_default() -= 1;
        }
    }
    fn operand(&mut self, o: &'a Operand) {
        match o {
            Operand::Const(_) => {}
            Operand::Var(n) => self.read(self.names[*n as usize]),
            Operand::Range(ends) => ends.iter().for_each(|o| self.operand(o)),
            Operand::Path(p) => {
                let root = self.names[p.root as usize];
                let mut keys = p.keys.iter().map(|k| &k.op);
                if root != "self" || self.set.get(root).is_some_and(|n| *n > 0) {
                    self.read(root);
                } else {
                    // `self` is the scope, and also one of its own variables.
                    match keys.find(|k| !matches!(k, Operand::Const(Value::Str(s)) if s.get() == "self")) {
                        Some(Operand::Const(Value::Str(s))) => self.read(s.get()),
                        Some(Operand::Const(_)) => {}
                        _ => self.read(root),
                    }
                }
                p.keys.iter().for_each(|k| self.operand(&k.op));
            }
        }
    }
    fn expr(&mut self, e: &'a Expr) {
        self.operand(&e.base);
        for f in e.filters {
            f.args.iter().chain(f.named.iter().map(|n| &n.1)).for_each(|o| self.operand(o));
        }
    }
    fn body(&mut self, body: Body) {
        for n in body {
            match &n.kind {
                Kind::Text(_) | Kind::Raw(_) | Kind::Break | Kind::Continue | Kind::Nothing => {}
                Kind::Echo(e) => self.expr(e),
                Kind::Assign(slot, e) => {
                    self.expr(e);
                    self.assign(*slot);
                }
                Kind::Capture(slot, body) => {
                    self.body(body);
                    self.assign(*slot);
                }
                // Counters are kept apart from the data, but hide it.
                Kind::Count(slot, _) => self.assign(*slot),
                Kind::If(branches) | Kind::Unless(branches) => {
                    for b in *branches {
                        b.tests.iter().for_each(|t| [&t.left, &t.right].into_iter().for_each(|o| self.operand(o)));
                        self.maybe(|w| w.body(b.body));
                    }
                }
                Kind::Case(c) => {
                    self.operand(&c.left);
                    // All values of a `when` share its body, which is walked once.
                    let mut last: Option<Body> = None;
                    for (value, body) in c.arms {
                        value.iter().for_each(|o| self.operand(o));
                        if last.is_none_or(|l| !core::ptr::eq(l, *body)) {
                            self.maybe(|w| w.body(body));
                        }
                        last = Some(body);
                    }
                }
                Kind::For(l) | Kind::TableRow(l) => self.each(l),
                Kind::Cycle(c) => {
                    self.operand(&c.key);
                    c.values.iter().for_each(|o| self.operand(o));
                }
                Kind::IfChanged(body) => self.body(body),
                Kind::Partial(p) => {
                    self.operand(&p.name);
                    p.with.iter().chain(p.attrs.iter().map(|a| &a.1)).for_each(|o| self.operand(o));
                }
            }
        }
    }
    fn each(&mut self, l: &'a Loop) {
        self.operand(&l.over);
        // `offset: continue` is not a variable.
        let offset = l.offset.as_ref().filter(|_| !l.resume);
        offset.into_iter().chain(&l.limit).chain(&l.cols).for_each(|o| self.operand(o));
        self.maybe(|w| {
            w.assign(l.special);
            w.assign(l.var);
            w.body(l.body);
        });
        if let Some(body) = l.other {
            self.maybe(|w| w.body(body));
        }
    }
}
