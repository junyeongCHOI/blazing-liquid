//! Node-API addon for Node.js and Bun, without any dependency.
//!
//! Objects are read where they are, one property at a time. Handles stay valid until `render`
//! returns, which keeps everything alive that a render may still point to. Getters, proxies and
//! `toJSON` may run any code meanwhile, including another render.
//!
//! SAFETY, for the whole module: functions run on the thread of their `Env`, which has a `State` of
//! its own, and get their arguments from `js/node.js`.
use crate::memo::Memo;
use crate::value::List;
use crate::{Arena, Host, Limits, Options, Partials, Template, Value};
use alloc::boxed::Box;
use alloc::collections::BTreeMap;
use alloc::vec::Vec;
use core::cell::{Cell, RefCell};
use core::ffi::{c_char, c_int, c_void};
use core::ptr::{null, null_mut};
use core::sync::atomic::{AtomicU32, Ordering::Relaxed};

type Env = *mut c_void;
type Js = *mut c_void;
type Ref = *mut c_void;
type Info = *mut c_void;
type Status = c_int;
type Function = unsafe extern "C" fn(Env, Info) -> Js;
type Finalize = unsafe extern "C" fn(Env, *mut c_void, *mut c_void);
unsafe extern "C" {
    fn napi_get_cb_info(e: Env, i: Info, n: *mut usize, args: *mut Js, this: *mut Js, data: *mut *mut c_void)
    -> Status;
    fn napi_create_function(
        e: Env,
        name: *const c_char,
        n: usize,
        f: Function,
        data: *mut c_void,
        out: *mut Js,
    ) -> Status;
    fn napi_set_named_property(e: Env, o: Js, name: *const c_char, v: Js) -> Status;
    fn napi_get_property(e: Env, o: Js, key: Js, out: *mut Js) -> Status;
    fn napi_get_all_property_names(
        e: Env,
        o: Js,
        mode: c_int,
        filter: c_int,
        conversion: c_int,
        out: *mut Js,
    ) -> Status;
    fn napi_get_element(e: Env, o: Js, i: u32, out: *mut Js) -> Status;
    fn napi_create_object(e: Env, out: *mut Js) -> Status;
    fn napi_set_property(e: Env, o: Js, key: Js, v: Js) -> Status;
    fn napi_set_element(e: Env, o: Js, i: u32, v: Js) -> Status;
    fn napi_create_array(e: Env, out: *mut Js) -> Status;
    fn napi_get_array_length(e: Env, o: Js, out: *mut u32) -> Status;
    fn napi_is_array(e: Env, o: Js, out: *mut bool) -> Status;
    fn napi_typeof(e: Env, v: Js, out: *mut c_int) -> Status;
    fn napi_get_value_bool(e: Env, v: Js, out: *mut bool) -> Status;
    fn napi_get_value_double(e: Env, v: Js, out: *mut f64) -> Status;
    fn napi_get_value_bigint_int64(e: Env, v: Js, out: *mut i64, lossless: *mut bool) -> Status;
    fn napi_get_value_string_utf8(e: Env, v: Js, buf: *mut u8, size: usize, n: *mut usize) -> Status;
    fn napi_get_value_external(e: Env, v: Js, out: *mut *mut c_void) -> Status;
    fn napi_create_external(e: Env, p: *mut c_void, f: Finalize, hint: *mut c_void, out: *mut Js) -> Status;
    fn napi_create_string_utf8(e: Env, s: *const u8, n: usize, out: *mut Js) -> Status;
    fn napi_get_value_string_utf16(e: Env, v: Js, buf: *mut u16, size: usize, n: *mut usize) -> Status;
    fn napi_create_string_utf16(e: Env, s: *const u16, n: usize, out: *mut Js) -> Status;
    fn napi_create_string_latin1(e: Env, s: *const u8, n: usize, out: *mut Js) -> Status;
    fn napi_coerce_to_string(e: Env, v: Js, out: *mut Js) -> Status;
    fn napi_call_function(e: Env, this: Js, f: Js, n: usize, args: *const Js, out: *mut Js) -> Status;
    fn napi_new_instance(e: Env, class: Js, n: usize, args: *const Js, out: *mut Js) -> Status;
    fn napi_create_reference(e: Env, v: Js, count: u32, out: *mut Ref) -> Status;
    fn napi_get_reference_value(e: Env, r: Ref, out: *mut Js) -> Status;
    fn napi_throw(e: Env, v: Js) -> Status;
    fn napi_throw_type_error(e: Env, code: *const c_char, message: *const c_char) -> Status;
    fn napi_set_instance_data(e: Env, p: *mut c_void, f: Finalize, hint: *mut c_void) -> Status;
}
// Results of `napi_typeof`.
const NULL: c_int = 1;
const BOOLEAN: c_int = 2;
const NUMBER: c_int = 3;
const STRING: c_int = 4;
const OBJECT: c_int = 6;
const FUNCTION: c_int = 7;
const BIGINT: c_int = 9;

/// Containers that may be converted within each other, as `{{ object }}` does.
const MAX_DEPTH: u32 = 100;

/// Everything that belongs to one JavaScript environment, such as a worker.
struct State {
    /// The `LiquidError` class.
    error: Ref,
    /// Array of the property names in templates, after `"toJSON"`. A site remembers the position.
    keys: Ref,
    index: BTreeMap<Box<str>, u32>,
    /// Contexts not in use. A getter called by a render may start another one.
    idle: Vec<Data>,
}

/// Everything one render needs.
struct Data {
    env: Env,
    state: *mut State,
    /// What the host found; stays until the end. `work` is for the renderer, which rewinds it.
    arena: Arena,
    work: Arena,
    memo: Memo,
    out: Vec<u8>,
    /// The output as UTF-16, if that is needed.
    wide: Vec<u16>,
    held: RefCell<Vec<Held>>,
    /// Handles of `State::keys` that this render has used, or null.
    keys: RefCell<Vec<Js>>,
    /// A JavaScript exception is pending: only unwinding is left to do.
    failed: Cell<bool>,
    me: Cell<Option<&'static &'static dyn Host>>,
}
/// A container. `depth` counts the containers it was converted together with.
#[derive(Clone, Copy)]
struct Held {
    js: Js,
    depth: u32,
    array: bool,
}

/// Calls `f` with room for one result.
#[inline(always)]
unsafe fn get<T>(init: T, f: impl FnOnce(*mut T) -> Status) -> Option<T> {
    let mut out = init;
    (f(&mut out) == 0).then_some(out)
}
/// Copies a string into the arena. UTF-16 costs engines least, and ASCII is easy to narrow.
unsafe fn text(e: Env, v: Js, a: &Arena) -> Option<&str> {
    unsafe {
        let (mut p, room) = a.spare(256);
        let wide = p.add(p as usize & 1) as *mut u16;
        let mut n = get(0, |n| napi_get_value_string_utf16(e, v, wide, room / 2 - 1, n))?;
        let mut all = 0;
        for i in 0..n {
            let c = *wide.add(i);
            all |= c;
            // Never overtakes the reads.
            *p.add(i) = c as u8;
        }
        // A full buffer may mean that there is more.
        let more = n + 2 >= room / 2;
        if more || all > 127 {
            if more {
                n = get(0, |n| napi_get_value_string_utf16(e, v, null_mut(), 0, n))?;
            }
            let room = n * 3 + 1;
            p = a.spare(room).0;
            n = get(0, |n| napi_get_value_string_utf8(e, v, p, room, n))?;
        }
        a.used(n);
        Some(core::str::from_utf8_unchecked(core::slice::from_raw_parts(p, n)))
    }
}
/// Decodes `s` unless Latin-1 can hold it, which takes engines half the memory.
fn widen(s: &str, out: &mut Vec<u16>) -> bool {
    out.clear();
    out.reserve(s.len());
    let (mut rest, mut all) = (s, 0);
    while !rest.is_empty() {
        let b = rest.as_bytes();
        let mut n = 0;
        while let Some(c) = b.get(n..n + 16)
            && c.is_ascii()
        {
            out.extend(c.iter().map(|c| *c as u16));
            n += 16;
        }
        // Up to the next chance for a run of ASCII.
        let mut chars = rest[n..].chars();
        for c in chars.by_ref().take(16) {
            all |= c as u32;
            out.extend_from_slice(c.encode_utf16(&mut [0; 2]));
        }
        rest = chars.as_str();
    }
    all > 255
}
unsafe fn string(e: Env, s: &[u8]) -> Js {
    let create = if s.is_ascii() { napi_create_string_latin1 } else { napi_create_string_utf8 };
    unsafe { get(null_mut(), |v| create(e, s.as_ptr(), s.len(), v)).unwrap_or(null_mut()) }
}
/// Turns a new string into the unique copy that engines use for property names. Any other string
/// would be looked up in their string table for every access.
unsafe fn unique(e: Env, s: &str) -> Option<Js> {
    unsafe {
        let o = get(null_mut(), |o| napi_create_object(e, o))?;
        (napi_set_property(e, o, string(e, s.as_bytes()), o) == 0).then_some(())?;
        let names = get(null_mut(), |k| napi_get_all_property_names(e, o, 1, 0, 1, k))?;
        get(null_mut(), |k| napi_get_element(e, names, 0, k))
    }
}
/// Throws a `LiquidError`.
unsafe fn raise(e: Env, s: *mut State, message: &str) {
    unsafe {
        let message = string(e, message.as_bytes());
        let class = get(null_mut(), |v| napi_get_reference_value(e, (*s).error, v)).unwrap_or(null_mut());
        if let Some(error) = get(null_mut(), |v| napi_new_instance(e, class, 1, &message, v)) {
            napi_throw(e, error);
        }
    }
}

impl Data {
    fn fail(&self) -> Option<Value<'static>> {
        self.failed.set(true);
        None
    }
    /// Converts a value the way `JSON.stringify` does. `None` for what that leaves out, and if an
    /// exception is pending.
    unsafe fn value<'a>(&'a self, v: Js, depth: u32) -> Option<Value<'a>> {
        unsafe {
            let e = self.env;
            Some(match get(0, |t| napi_typeof(e, v, t))? {
                STRING => match text(e, v, &self.arena) {
                    Some(s) => Value::str(s),
                    None => return self.fail(),
                },
                NUMBER => {
                    let f = get(0.0, |f| napi_get_value_double(e, v, f))?;
                    // Exact for all integers in range; anything else does not survive the round trip.
                    let i = f as i64;
                    if i as f64 == f && i != i64::MAX {
                        Value::Int(i)
                    } else if f.is_finite() {
                        Value::Float(f)
                    } else {
                        Value::Nil
                    }
                }
                BOOLEAN => Value::Bool(get(false, |b| napi_get_value_bool(e, v, b))?),
                OBJECT => return self.object(v, depth),
                BIGINT => {
                    let mut exact = false;
                    let i = get(0, |i| napi_get_value_bigint_int64(e, v, i, &mut exact))?;
                    if exact {
                        Value::Int(i)
                    } else {
                        let s = get(null_mut(), |s| napi_coerce_to_string(e, v, s))?;
                        match Value::str(text(e, s, &self.arena)?) {
                            Value::Str(s) => Value::Big(s),
                            v => v,
                        }
                    }
                }
                NULL => Value::Nil,
                _ => return None,
            })
        }
    }
    unsafe fn object<'a>(&'a self, v: Js, depth: u32) -> Option<Value<'a>> {
        unsafe {
            let e = self.env;
            if depth > MAX_DEPTH {
                raise(e, self.state, "Liquid error: data is nested too deeply or contains a cycle");
                return self.fail();
            }
            let array = get(false, |b| napi_is_array(e, v, b))?;
            if !array {
                let key = self.key_at(0)?;
                let Some(f) = get(null_mut(), |f| napi_get_property(e, v, key, f)) else { return self.fail() };
                if get(0, |t| napi_typeof(e, f, t))? == FUNCTION {
                    let Some(new) = get(null_mut(), |r| napi_call_function(e, v, f, 0, null(), r)) else {
                        return self.fail();
                    };
                    return self.value(new, depth + 1);
                }
            }
            let mut held = self.held.borrow_mut();
            held.push(Held { js: v, depth, array });
            Some(Value::Host(array, held.len() as u32 - 1, self.me.get()?))
        }
    }
    /// The JavaScript string for a property name.
    unsafe fn key(&self, name: &str, hint: &AtomicU32) -> Option<Js> {
        let (e, s) = (self.env, unsafe { &mut *self.state });
        let h = hint.load(Relaxed);
        if h >> 31 != 0 {
            return unsafe { self.key_at(h & !(1 << 31)) };
        }
        let new = s.index.len() as u32;
        let i = s.index.get(name).copied().unwrap_or(new);
        if i == new {
            if i as usize >= crate::memo::NAMES.0 || name.len() > crate::memo::NAMES.1 {
                return Some(unsafe { string(e, name.as_bytes()) }).filter(|k| !k.is_null());
            }
            let keys = unsafe { get(null_mut(), |k| napi_get_reference_value(e, s.keys, k)) }?;
            if unsafe { napi_set_element(e, keys, i, unique(e, name)?) } != 0 {
                return None;
            }
            s.index.insert(name.into(), i);
        }
        hint.store(i | 1 << 31, Relaxed);
        unsafe { self.key_at(i) }
    }
    #[inline(always)]
    unsafe fn key_at(&self, i: u32) -> Option<Js> {
        let k = self.keys.borrow().get(i as usize).copied();
        match k {
            Some(k) if !k.is_null() => Some(k),
            _ => unsafe { self.fetch_key(i) },
        }
    }
    #[inline(never)]
    unsafe fn fetch_key(&self, i: u32) -> Option<Js> {
        let e = self.env;
        let keys = unsafe { get(null_mut(), |k| napi_get_reference_value(e, (*self.state).keys, k)) }?;
        let k = unsafe { get(null_mut(), |k| napi_get_element(e, keys, i, k)) }?;
        let mut cache = self.keys.borrow_mut();
        if cache.len() <= i as usize {
            cache.resize(i as usize + 1, null_mut());
        }
        cache[i as usize] = k;
        Some(k)
    }
    unsafe fn elements<'a>(&'a self, o: Held) -> Option<Value<'a>> {
        unsafe {
            let e = self.env;
            let n = get(0, |n| napi_get_array_length(e, o.js, n))?;
            let mut out = List::new(&self.arena, n as usize);
            for i in 0..n {
                let Some(v) = get(null_mut(), |v| napi_get_element(e, o.js, i, v)) else { return self.fail() };
                out.push(self.value(v, o.depth + 1).unwrap_or(Value::Nil));
                if self.failed.get() {
                    return None;
                }
            }
            Some(Value::array(out.done()))
        }
    }
    unsafe fn members<'a>(&'a self, o: Held) -> Option<Value<'a>> {
        unsafe {
            let e = self.env;
            // Like `Object.keys`: own, enumerable (2), no symbols (16), numbers as strings.
            let names = get(null_mut(), |k| napi_get_all_property_names(e, o.js, 1, 2 | 16, 1, k));
            let Some(names) = names else { return self.fail() };
            let n = get(0, |n| napi_get_array_length(e, names, n))?;
            let mut out = List::new(&self.arena, n as usize);
            for i in 0..n {
                let k = get(null_mut(), |k| napi_get_element(e, names, i, k))?;
                let Some(v) = get(null_mut(), |v| napi_get_property(e, o.js, k, v)) else { return self.fail() };
                if let Some(v) = self.value(v, o.depth + 1) {
                    out.push([Value::str(text(e, k, &self.arena)?), v]);
                }
                if self.failed.get() {
                    return None;
                }
            }
            Some(Value::object(out.done()))
        }
    }
    unsafe fn member<'a>(&'a self, o: Held, k: Value, hint: Option<&AtomicU32>) -> Option<Value<'a>> {
        unsafe {
            let e = self.env;
            let v = match k {
                Value::Str(s) if !o.array && s.get() != "__proto__" => {
                    let k = match hint {
                        Some(h) => self.key(&s, h)?,
                        None => string(e, s.as_bytes()),
                    };
                    get(null_mut(), |v| napi_get_property(e, o.js, k, v))
                }
                Value::Int(i) if o.array => {
                    let n = get(0, |n| napi_get_array_length(e, o.js, n))? as i64;
                    let i = u32::try_from(if i < 0 { i + n } else { i }).ok()?;
                    get(null_mut(), |v| napi_get_element(e, o.js, i, v))
                }
                _ => return None,
            };
            match v {
                Some(v) => self.value(v, 0),
                None => self.fail(),
            }
        }
    }
}
impl Host for Data {
    fn get<'a>(&'a self, id: u32, k: Value<'a>, hint: Option<&AtomicU32>) -> Value<'a> {
        if self.failed.get() {
            return Value::Nil;
        }
        let fetch = || {
            let o = self.held.borrow()[id as usize];
            unsafe { self.member(o, k, hint) }.unwrap_or(Value::Undefined)
        };
        unsafe { self.memo.get(&self.arena, id, k, hint, fetch) }
    }
    fn load<'a>(&'a self, id: u32) -> Value<'a> {
        if self.failed.get() {
            return Value::Nil;
        }
        let fetch = || {
            let o = self.held.borrow()[id as usize];
            unsafe { if o.array { self.elements(o) } else { self.members(o) } }.unwrap_or(Value::Nil)
        };
        unsafe { self.memo.load(id, fetch) }
    }
}

/// The state and the first `N` arguments; `undefined` for missing ones.
unsafe fn arguments<const N: usize>(e: Env, i: Info) -> (*mut State, [Js; N]) {
    let (mut n, mut args, mut state) = (N, [null_mut(); N], null_mut());
    unsafe { napi_get_cb_info(e, i, &mut n, args.as_mut_ptr(), null_mut(), &mut state) };
    (state.cast(), args)
}
unsafe fn source(e: Env, v: Js, a: &Arena) -> Option<&str> {
    unsafe {
        let s = text(e, v, a);
        if s.is_none() {
            napi_throw_type_error(e, null(), c"expected a string".as_ptr());
        }
        s
    }
}
/// Moves a value to JavaScript, which frees it when the handle is garbage.
unsafe fn external<T>(e: Env, v: T) -> Js {
    unsafe extern "C" fn free<T>(_: Env, p: *mut c_void, _: *mut c_void) {
        drop(unsafe { Box::from_raw(p as *mut T) });
    }
    let p = Box::into_raw(Box::new(v)).cast();
    unsafe { get(null_mut(), |o| napi_create_external(e, p, free::<T>, null_mut(), o)).unwrap_or(null_mut()) }
}

/// `parse(source)`
unsafe extern "C" fn parse(e: Env, i: Info) -> Js {
    unsafe {
        let (s, [code]) = arguments(e, i);
        let a = Arena::new();
        let Some(code) = source(e, code, &a) else { return null_mut() };
        match Template::parse(code) {
            Ok(t) => external(e, t),
            Err(error) => {
                raise(e, s, &error.full());
                null_mut()
            }
        }
    }
}
/// `partials([name, source, name, source, ...])`
unsafe extern "C" fn partials(e: Env, i: Info) -> Js {
    unsafe {
        let (s, [list]) = arguments(e, i);
        let (a, mut all) = (Arena::new(), Partials::new());
        let n = get(0, |n| napi_get_array_length(e, list, n)).unwrap_or(0);
        for i in (0..n).step_by(2) {
            let item = |i| get(null_mut(), |v| napi_get_element(e, list, i, v)).and_then(|v| source(e, v, &a));
            let (Some(name), Some(code)) = (item(i), item(i + 1)) else { return null_mut() };
            if let Err(error) = all.insert(name, code) {
                raise(e, s, &error.full());
                return null_mut();
            }
        }
        external(e, all)
    }
}
/// `variables(template)`
unsafe extern "C" fn variables(e: Env, i: Info) -> Js {
    unsafe {
        let (_, [template]) = arguments(e, i);
        let Some(template) = get(null_mut(), |p| napi_get_value_external(e, template, p)) else { return null_mut() };
        let list = get(null_mut(), |v| napi_create_array(e, v)).unwrap_or(null_mut());
        for (i, name) in (*(template as *const Template)).variables().into_iter().enumerate() {
            napi_set_element(e, list, i as u32, string(e, name.as_bytes()));
        }
        list
    }
}
/// `render(template, partials, data, strict, now, utcOffset, limits)`, with the limits as an array.
unsafe extern "C" fn render(e: Env, i: Info) -> Js {
    unsafe {
        let (s, [template, partials, data, strict, now, offset, limits]) = arguments(e, i);
        let number = |v| get(0.0, |f| napi_get_value_double(e, v, f));
        let mut bounds = Limits::NONE;
        if get(0, |t| napi_typeof(e, limits, t)) == Some(OBJECT) {
            let l = &mut bounds;
            let all = [
                &mut l.render_length,
                &mut l.render_score,
                &mut l.assign_score,
                &mut l.cumulative_render_score,
                &mut l.cumulative_assign_score,
                &mut l.filter_score,
            ];
            for (i, l) in all.into_iter().enumerate() {
                if let Some(v) = get(null_mut(), |v| napi_get_element(e, limits, i as u32, v)).and_then(number) {
                    *l = v as u64;
                }
            }
        }
        let Some(template) = get(null_mut(), |p| napi_get_value_external(e, template, p)) else { return null_mut() };
        let opts = Options {
            partials: get(null_mut(), |p| napi_get_value_external(e, partials, p)).map(|p| &*(p as *const Partials)),
            strict_errors: get(false, |b| napi_get_value_bool(e, strict, b)).unwrap_or(false),
            now: number(now).unwrap_or(0.0) as i64,
            utc_offset: number(offset).unwrap_or(0.0) as i64,
            limits: bounds,
        };
        let mut d = (*s).idle.pop().unwrap_or_else(|| Data {
            env: e,
            state: s,
            arena: Arena::new(),
            work: Arena::new(),
            memo: Memo::default(),
            out: Vec::new(),
            wide: Vec::new(),
            held: RefCell::new(Vec::new()),
            keys: RefCell::new(Vec::new()),
            failed: Cell::new(false),
            me: Cell::new(None),
        });
        let mut out = core::mem::take(&mut d.out);
        out.clear();
        let r = {
            // SAFETY: `d` and `host` outlive the render, and no value survives it.
            let this: *const Data = &d;
            let host: &'static dyn Host = &*this;
            d.me.set((&raw const host).as_ref());
            d.held.borrow_mut().push(Held { js: data, depth: 0, array: false });
            let data = Value::Host(false, 0, (&raw const host).as_ref().unwrap());
            (*(template as *const Template)).render_into(&d.work, data, &opts, &mut out)
        };
        let result = if d.failed.get() {
            null_mut()
        } else {
            let v = match r {
                Ok(_) if !out.is_ascii() && widen(core::str::from_utf8_unchecked(&out), &mut d.wide) => {
                    get(null_mut(), |v| napi_create_string_utf16(e, d.wide.as_ptr(), d.wide.len(), v))
                        .unwrap_or(null_mut())
                }
                Ok(_) => string(e, &out),
                Err(_) => null_mut(),
            };
            if v.is_null() {
                raise(
                    e,
                    s,
                    &r.map_or_else(|e| e.full(), |_| "Liquid error: the output is too long for a string".into()),
                );
            }
            v
        };
        if out.capacity() <= 1 << 20 {
            d.out = out;
        } else {
            d.wide = Vec::new();
        }
        d.arena.reset();
        d.work.reset();
        d.memo.clear();
        d.failed.set(false);
        d.keys.get_mut().clear();
        d.held.get_mut().clear();
        d.held.get_mut().shrink_to(1 << 16);
        (*s).idle.push(d);
        result
    }
}

/// `init(LiquidError)` prepares the functions above, which are set on the module.
unsafe extern "C" fn init(e: Env, i: Info) -> Js {
    unsafe {
        let (_, [exports, class]) = arguments(e, i);
        let keep = |v| get(null_mut(), |r| napi_create_reference(e, v, 1, r)).unwrap_or(null_mut());
        let keys = get(null_mut(), |v| napi_create_array(e, v)).unwrap_or(null_mut());
        napi_set_element(e, keys, 0, unique(e, "toJSON").unwrap_or(null_mut()));
        let state = Box::into_raw(Box::new(State {
            error: keep(class),
            keys: keep(keys),
            index: BTreeMap::from([("toJSON".into(), 0)]),
            idle: Vec::new(),
        }));
        unsafe extern "C" fn free(_: Env, p: *mut c_void, _: *mut c_void) {
            drop(unsafe { Box::from_raw(p as *mut State) });
        }
        napi_set_instance_data(e, state.cast(), free, null_mut());
        let all =
            [(c"parse", parse as Function), (c"partials", partials), (c"variables", variables), (c"render", render)];
        for (name, f) in all {
            let f = get(null_mut(), |v| napi_create_function(e, null(), 0, f, state.cast(), v));
            napi_set_named_property(e, exports, name.as_ptr(), f.unwrap_or(null_mut()));
        }
        exports
    }
}
#[unsafe(no_mangle)]
unsafe extern "C" fn napi_register_module_v1(e: Env, exports: Js) -> Js {
    unsafe {
        let f = get(null_mut(), |v| napi_create_function(e, null(), 0, init, null_mut(), v));
        napi_set_named_property(e, exports, c"init".as_ptr(), f.unwrap_or(null_mut()));
        exports
    }
}
#[unsafe(no_mangle)]
extern "C" fn node_api_module_get_api_version_v1() -> i32 {
    8
}
