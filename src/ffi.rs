//! C ABI, shared by the WebAssembly build and the Go binding (`go/liquid.h` declares it).
//!
//! Data stays with the host: `bl_render` starts from container 0 and asks for what the template
//! reads through the functions declared below. A `Ctx` owns the arena those answers are written to
//! and the buffer that holds the output or error message until its next use.
//!
//! SAFETY, for the whole module: callers pass pointers obtained from the matching constructor,
//! not yet dropped, use a `Ctx` for one render at a time, and only hand over valid UTF-8.
#![allow(clippy::missing_safety_doc)]
use crate::{Arena, Host, Limits, Options, Partials, Template, Value};
use alloc::boxed::Box;
use alloc::vec::Vec;
#[cfg(target_arch = "wasm32")]
use core::mem::MaybeUninit;
use core::slice::from_raw_parts;
use core::sync::atomic::AtomicU32;

/// Hosts read `ptr`, `len` and the arena's first two fields, and advance the arena's `cur`.
#[repr(C)]
pub struct Ctx {
    ptr: *const u8,
    len: usize,
    arena: Arena,
    out: Vec<u8>,
    /// For the renderer, which rewinds it. What the host writes to `arena` stays until the end.
    work: Arena,
    #[cfg(target_arch = "wasm32")]
    memo: crate::memo::Memo,
    #[cfg(not(target_arch = "wasm32"))]
    calls: native::Calls,
}
impl Ctx {
    fn show(&mut self) {
        (self.ptr, self.len) = (self.out.as_ptr(), self.out.len());
    }
    fn put(&mut self, s: &str) {
        self.out.clear();
        self.out.extend_from_slice(s.as_bytes());
        self.show();
    }
}

#[cfg(not(target_arch = "wasm32"))]
mod native {
    //! Calls into Go are expensive, so containers cross the border once, one level at a time.
    use super::*;
    use alloc::collections::BTreeMap;
    use core::{cell::RefCell, cmp::Ordering};

    /// Asks host `user` for the property `key[..len]` of container `id`, or with a null `key` for
    /// the whole container. The answer goes to `out`. Returns 0 if it is the property; 1 if it is
    /// the container as an `Array` or `Object`; 2 if that object still needs to be sorted by key.
    pub type Ask =
        unsafe extern "C" fn(user: usize, id: u32, key: *const u8, len: usize, out: *mut Value<'static>) -> i32;

    pub struct Calls {
        pub ask: Ask,
        pub user: usize,
        /// Containers seen so far, by number, and whether they are sorted.
        pub seen: RefCell<Vec<(Value<'static>, bool)>>,
        /// Single properties, by container. Asking again would make another copy.
        pub single: RefCell<BTreeMap<u32, BTreeMap<Box<str>, Value<'static>>>>,
    }
    /// An order for map keys of all types.
    fn order(a: Value, b: Value) -> Ordering {
        let kind = |v| match v {
            Value::Bool(_) => 0,
            Value::Int(_) => 1,
            Value::Big(_) => 2,
            Value::Float(_) => 3,
            Value::Str(_) => 4,
            _ => 5,
        };
        match (a, b) {
            (Value::Bool(a), Value::Bool(b)) => a.cmp(&b),
            (Value::Int(a), Value::Int(b)) => a.cmp(&b),
            (Value::Float(a), Value::Float(b)) => a.total_cmp(&b),
            (Value::Str(a), Value::Str(b)) | (Value::Big(a), Value::Big(b)) => a.get().cmp(b.get()),
            _ => kind(a).cmp(&kind(b)),
        }
    }
    impl Calls {
        fn ask(&self, id: u32, key: &str) -> (i32, Value<'static>) {
            let mut out = Value::Undefined;
            let kind = unsafe { (self.ask)(self.user, id, key.as_ptr(), key.len(), &mut out) };
            (kind, out)
        }
        fn whole(&self, id: u32) -> Option<(Value<'static>, bool)> {
            self.seen.borrow().get(id as usize).copied().filter(|c| !matches!(c.0, Value::Undefined))
        }
        fn keep(&self, id: u32, v: Value<'static>, sorted: bool) {
            let mut seen = self.seen.borrow_mut();
            if seen.len() <= id as usize {
                seen.resize(id as usize + 1, (Value::Undefined, false));
            }
            seen[id as usize] = (v, sorted);
        }
    }
    impl Host for Calls {
        fn get<'a>(&'a self, id: u32, key: Value<'a>, hint: Option<&AtomicU32>) -> Value<'a> {
            let whole = match (self.whole(id), key) {
                (Some(c), _) => c.0,
                (None, Value::Str(s)) => {
                    if let Some(v) = self.single.borrow().get(&id).and_then(|m| m.get(s.get())) {
                        return *v;
                    }
                    match self.ask(id, &s) {
                        (0, v) => {
                            if matches!(v, Value::Str(_) | Value::Big(_) | Value::Host(..)) {
                                self.single.borrow_mut().entry(id).or_default().insert(s.get().into(), v);
                            }
                            return v;
                        }
                        (kind, v) => {
                            self.keep(id, v, kind == 1);
                            v
                        }
                    }
                }
                (None, _) => self.load(id),
            };
            match (whole, key) {
                (Value::Object(o), Value::Str(s)) => {
                    crate::render::find(o.get(), &s, hint.unwrap_or(&AtomicU32::new(0))).unwrap_or(Value::Undefined)
                }
                (Value::Array(s), Value::Int(i)) => crate::render::at(s.get(), i),
                (Value::Object(o), key) => crate::render::find_any(o.get(), key).unwrap_or(Value::Undefined),
                _ => Value::Undefined,
            }
        }
        fn load<'a>(&'a self, id: u32) -> Value<'a> {
            let (v, sorted) = self.whole(id).unwrap_or_else(|| {
                let mut out = Value::Undefined;
                let kind = unsafe { (self.ask)(self.user, id, core::ptr::null(), 0, &mut out) };
                (out, kind == 1)
            });
            let v = match v {
                Value::Object(o) if !sorted => {
                    // SAFETY: `get` hands out members, never the list, so nobody else looks at it.
                    let o = unsafe { core::slice::from_raw_parts_mut(o.as_ptr() as *mut [Value<'static>; 2], o.len()) };
                    o.sort_unstable_by(|a, b| order(a[0], b[0]));
                    Value::object(o)
                }
                v => v,
            };
            self.keep(id, v, true);
            v
        }
    }
}

/// How a render reaches its data.
#[cfg(target_arch = "wasm32")]
struct Calls(*const Ctx);
#[cfg(target_arch = "wasm32")]
type Out = *mut Value<'static>;
#[cfg(target_arch = "wasm32")]
#[link(wasm_import_module = "env")]
#[allow(improper_ctypes)] // `Value`'s layout is fixed; hosts never look inside a `Drop`
unsafe extern "C" {
    /// Property `key[..len]` of object `id`; `hint` may be null.
    fn host_get(id: u32, key: *const u8, len: usize, hint: *const AtomicU32, out: Out);
    fn host_at(id: u32, index: i32, out: Out);
    fn host_load(id: u32, out: Out);
}
#[cfg(target_arch = "wasm32")]
impl Host for Calls {
    fn get<'a>(&'a self, id: u32, key: Value<'a>, hint: Option<&AtomicU32>) -> Value<'a> {
        let c = unsafe { &*self.0 };
        let fetch = || {
            let mut out = MaybeUninit::new(Value::Undefined);
            let to = out.as_mut_ptr().cast();
            match key {
                Value::Str(s) => {
                    let hint = hint.map_or(core::ptr::null(), |h| h as *const _);
                    unsafe { host_get(id, s.as_ptr(), s.len(), hint, to) }
                }
                Value::Int(i) => unsafe { host_at(id, i.clamp(i32::MIN as i64, i32::MAX as i64) as i32, to) },
                _ => {}
            }
            unsafe { out.assume_init() }
        };
        unsafe { c.memo.get(&c.arena, id, key, hint, fetch) }
    }
    fn load<'a>(&'a self, id: u32) -> Value<'a> {
        let fetch = || {
            let mut out = MaybeUninit::new(Value::Undefined);
            unsafe {
                host_load(id, out.as_mut_ptr().cast());
                out.assume_init()
            }
        };
        unsafe { (*self.0).memo.load(id, fetch) }
    }
}

unsafe fn text<'a>(ptr: *const u8, len: usize) -> &'a str {
    // SAFETY: hosts only hand over valid UTF-8 (see their encoders).
    unsafe { core::str::from_utf8_unchecked(if len == 0 { &[] } else { from_raw_parts(ptr, len) }) }
}

#[unsafe(no_mangle)]
pub extern "C" fn bl_new(
    #[cfg(not(target_arch = "wasm32"))] ask: native::Ask,
    #[cfg(not(target_arch = "wasm32"))] user: usize,
) -> *mut Ctx {
    Box::into_raw(Box::new(Ctx {
        ptr: core::ptr::null(),
        len: 0,
        arena: Arena::new(),
        out: Vec::new(),
        work: Arena::new(),
        #[cfg(target_arch = "wasm32")]
        memo: Default::default(),
        #[cfg(not(target_arch = "wasm32"))]
        calls: native::Calls { ask, user, seen: Default::default(), single: Default::default() },
    }))
}
#[unsafe(no_mangle)]
pub unsafe extern "C" fn bl_drop(c: *mut Ctx) {
    drop(unsafe { Box::from_raw(c) });
}
/// Makes room for `size` more bytes and returns their address, aligned to 8. The space counts as
/// free until the host moves the arena's `cur` past what it used.
#[unsafe(no_mangle)]
pub unsafe extern "C" fn bl_reserve(c: *mut Ctx, size: usize) -> *mut u8 {
    unsafe { &(*c).arena }.reserve(size)
}
/// Releases everything beyond what is worth keeping for the next use. The output is gone, too.
#[unsafe(no_mangle)]
pub unsafe extern "C" fn bl_reset(c: *mut Ctx) {
    let c = unsafe { &mut *c };
    c.arena.reset();
    if c.out.capacity() > 1 << 20 {
        c.out = Vec::new();
    }
    c.show();
}

#[unsafe(no_mangle)]
pub extern "C" fn bl_partials_new() -> *mut Partials {
    Box::into_raw(Box::new(Partials::new()))
}
#[unsafe(no_mangle)]
pub unsafe extern "C" fn bl_partials_drop(p: *mut Partials) {
    drop(unsafe { Box::from_raw(p) });
}
/// 0, or 1 with a syntax error in the buffer.
#[unsafe(no_mangle)]
pub unsafe extern "C" fn bl_partials_add(
    c: *mut Ctx,
    p: *mut Partials,
    name: *const u8,
    name_len: usize,
    src: *const u8,
    src_len: usize,
) -> i32 {
    let (c, p) = unsafe { (&mut *c, &mut *p) };
    let r = p.insert(unsafe { text(name, name_len) }, unsafe { text(src, src_len) });
    r.map_or_else(
        |e| {
            c.put(&e.full());
            1
        },
        |_| 0,
    )
}

/// Null with a syntax error in the buffer if the template is invalid.
#[unsafe(no_mangle)]
pub unsafe extern "C" fn bl_parse(c: *mut Ctx, src: *const u8, len: usize) -> *mut Template {
    match Template::parse(unsafe { text(src, len) }) {
        Ok(t) => Box::into_raw(Box::new(t)),
        Err(e) => {
            unsafe { &mut *c }.put(&e.full());
            core::ptr::null_mut()
        }
    }
}
/// Puts `Template::variables` into the buffer: for each its length, as 4 bytes in little-endian
/// order, and its name.
#[unsafe(no_mangle)]
pub unsafe extern "C" fn bl_variables(c: *mut Ctx, t: *const Template) {
    let c = unsafe { &mut *c };
    c.out.clear();
    for name in unsafe { &*t }.variables() {
        c.out.extend_from_slice(&(name.len() as u32).to_le_bytes());
        c.out.extend_from_slice(name.as_bytes());
    }
    c.show();
}
#[unsafe(no_mangle)]
pub unsafe extern "C" fn bl_template_drop(t: *mut Template) {
    drop(unsafe { Box::from_raw(t) });
}
/// Renders into the buffer. Returns 1 if that holds an error instead, which only happens with
/// `strict`. `limits` may be null.
#[unsafe(no_mangle)]
pub unsafe extern "C" fn bl_render(
    c: *mut Ctx,
    t: *const Template,
    partials: *const Partials,
    strict: i32,
    now: f64,
    utc_offset: i32,
    limits: *const Limits,
) -> i32 {
    let opts = Options {
        partials: unsafe { partials.as_ref() },
        strict_errors: strict != 0,
        now: now as i64,
        utc_offset: utc_offset as i64,
        limits: unsafe { limits.as_ref() }.map_or(Limits::NONE, |l| *l),
    };
    // The host writes to the arena during the render, so it must not be borrowed mutably.
    let mut out = core::mem::take(unsafe { &mut (*c).out });
    out.clear();
    #[cfg(target_arch = "wasm32")]
    let calls = &Calls(c);
    #[cfg(not(target_arch = "wasm32"))]
    let calls = unsafe { &(*c).calls };
    let host: &dyn Host = calls;
    // Hosts copy this pointer into the `Host` values they create.
    unsafe { (*c).ptr = (&raw const host).cast() };
    let r = unsafe { &*t }.render_into(unsafe { &(*c).work }, Value::Host(false, 0, &host), &opts, &mut out);
    let c = unsafe { &mut *c };
    c.out = out;
    let failed = r.map(|_| ()).map_err(|e| c.put(&e.full())).is_err();
    c.show();
    c.arena.reset();
    c.work.reset();
    #[cfg(target_arch = "wasm32")]
    c.memo.clear();
    #[cfg(not(target_arch = "wasm32"))]
    {
        c.calls.seen.get_mut().clear();
        c.calls.seen.get_mut().shrink_to(1 << 16);
        c.calls.single.get_mut().clear();
    }
    failed as i32
}
