//! CPython extension module, written against the stable ABI (3.10+) without any dependency.
//!
//! Dicts, lists and tuples are read where they are, one lookup at a time; `str` data is borrowed.
//! Whatever a render may still point to is kept alive in `Py::held`, because converting an unknown
//! object runs Python code, which may drop anything.
//!
//! SAFETY, for the whole module: every function runs with the GIL held.
#![allow(non_snake_case, non_camel_case_types)]
use crate::memo::Memo;
use crate::value::List;
use crate::{Arena, Host, Limits, Options, Partials, Template, Value};
use alloc::boxed::Box;
use alloc::vec::Vec;
use core::cell::{Cell, RefCell, UnsafeCell};
use core::ffi::{CStr, c_char, c_int, c_long, c_ulong, c_void};
use core::ptr::{null, null_mut};
use core::sync::atomic::{AtomicU32, Ordering::Relaxed};

/// Start of every object; the stable ABI fixes these two fields.
#[repr(C)]
struct PyObject {
    refs: isize,
    class: *mut PyObject,
}
type Obj = *mut PyObject;
type Method = unsafe extern "C" fn(Obj, Obj, Obj) -> Obj;
#[repr(C)]
struct MethodDef {
    name: *const c_char,
    call: Option<Method>,
    flags: c_int,
    doc: *const c_char,
}
#[repr(C)]
struct ModuleDef {
    base: [usize; 5],
    name: *const c_char,
    doc: *const c_char,
    size: isize,
    methods: *mut MethodDef,
    rest: [usize; 4],
}
#[repr(C)]
struct Slot {
    slot: c_int,
    value: *const c_void,
}
#[repr(C)]
struct Spec {
    name: *const c_char,
    size: c_int,
    item_size: c_int,
    flags: u32,
    slots: *const Slot,
}
unsafe extern "C" {
    fn Py_IncRef(o: Obj);
    fn Py_DecRef(o: Obj);
    fn Py_BuildValue(format: *const c_char, ...) -> Obj;
    fn PyArg_ParseTupleAndKeywords(
        args: Obj,
        kwargs: Obj,
        format: *const c_char,
        names: *const *const c_char,
        ...
    ) -> c_int;
    fn PyBool_FromLong(v: c_long) -> Obj;
    fn PyFloat_FromDouble(v: f64) -> Obj;
    fn PyFloat_AsDouble(o: Obj) -> f64;
    fn PyType_IsSubtype(a: Obj, b: Obj) -> c_int;
    fn PyLong_FromLongLong(v: i64) -> Obj;
    fn PyLong_AsLongLongAndOverflow(o: Obj, overflow: *mut c_int) -> i64;
    fn PyUnicode_FromStringAndSize(s: *const u8, n: isize) -> Obj;
    fn PyUnicode_AsUTF8AndSize(o: Obj, n: *mut isize) -> *const u8;
    fn PyUnicode_AsEncodedString(o: Obj, encoding: *const c_char, errors: *const c_char) -> Obj;
    fn PyUnicode_InternInPlace(o: *mut Obj);
    fn PyBytes_AsStringAndSize(o: Obj, s: *mut *const u8, n: *mut isize) -> c_int;
    fn PyList_New(n: isize) -> Obj;
    /// Takes over the reference to `v`.
    fn PyList_SetItem(o: Obj, i: isize, v: Obj) -> c_int;
    fn PyList_Size(o: Obj) -> isize;
    fn PyList_GetItem(o: Obj, i: isize) -> Obj;
    fn PyTuple_Size(o: Obj) -> isize;
    fn PyTuple_GetItem(o: Obj, i: isize) -> Obj;
    fn PyDict_New() -> Obj;
    fn PyDict_Size(o: Obj) -> isize;
    fn PyDict_GetItemWithError(o: Obj, key: Obj) -> Obj;
    fn PyDict_SetItem(o: Obj, key: Obj, v: Obj) -> c_int;
    fn PyDict_Next(o: Obj, at: *mut isize, key: *mut Obj, v: *mut Obj) -> c_int;
    fn PyObject_Str(o: Obj) -> Obj;
    fn PyObject_GetAttrString(o: Obj, name: *const c_char) -> Obj;
    fn PyObject_CallObject(f: Obj, args: Obj) -> Obj;
    fn PyErr_Occurred() -> Obj;
    fn PyErr_Clear();
    fn PyErr_BadArgument() -> c_int;
    fn PyErr_SetObject(class: Obj, v: Obj);
    fn PyErr_NewException(name: *const c_char, base: Obj, dict: Obj) -> Obj;
    fn PyErr_Fetch(class: *mut Obj, v: *mut Obj, trace: *mut Obj);
    fn PyErr_Restore(class: Obj, v: Obj, trace: Obj);
    fn PyModule_Create2(def: *mut ModuleDef, version: c_int) -> Obj;
    fn PyModule_AddObjectRef(m: Obj, name: *const c_char, v: Obj) -> c_int;
    fn PyType_FromSpec(spec: *const Spec) -> Obj;
    fn PyType_GetFlags(class: Obj) -> c_ulong;
    fn PyType_GenericAlloc(class: Obj, n: isize) -> Obj;
    fn PyObject_Free(o: Obj);
    fn time(out: *mut i64) -> i64;
}
// Type flags that mark subclasses of the basic types.
const LONG: c_ulong = 1 << 24;
const LIST: c_ulong = 1 << 25;
const TUPLE: c_ulong = 1 << 26;
const STR: c_ulong = 1 << 28;
const DICT: c_ulong = 1 << 29;

/// Containers that may be converted within each other, as `{{ object }}` does.
const MAX_DEPTH: u32 = 100;
/// Up to this length, copying a string is cheaper than keeping it alive.
const SHORT: usize = 64;

struct Global<T>(UnsafeCell<T>);
// SAFETY: guarded by the GIL.
unsafe impl<T> Sync for Global<T> {}
struct State {
    none: Obj,
    truth: Obj,
    falsity: Obj,
    float: Obj,
    error: Obj,
    partials: Obj,
    /// Property names in templates, and their positions in `keys`. A site remembers its position.
    index: Obj,
    keys: Vec<Obj>,
    /// Contexts not in use. Python code called by a render may start another one.
    #[allow(clippy::vec_box)] // references into a `Py` must survive its move in here
    idle: Vec<Box<Py>>,
}
static STATE: Global<State> = Global(UnsafeCell::new(State {
    none: null_mut(),
    truth: null_mut(),
    falsity: null_mut(),
    float: null_mut(),
    error: null_mut(),
    partials: null_mut(),
    index: null_mut(),
    keys: Vec::new(),
    idle: Vec::new(),
}));
fn state() -> *mut State {
    STATE.0.get()
}

/// Everything one render needs.
struct Py {
    /// What the host found; stays until the end. `work` is for the renderer, which rewinds it.
    arena: Arena,
    work: Arena,
    memo: Memo,
    out: Vec<u8>,
    /// Containers by number with the depth they were found at, and strings; all owned references.
    held: RefCell<Vec<(Obj, u32)>>,
    /// A Python exception is pending: only unwinding is left to do.
    failed: Cell<bool>,
    me: Cell<Option<&'static &'static dyn Host>>,
}
impl Py {
    fn hold(&self, o: Obj, depth: u32) -> u32 {
        let mut held = self.held.borrow_mut();
        held.push((o, depth));
        held.len() as u32 - 1
    }
    fn fail(&self) -> Value<'static> {
        self.failed.set(true);
        Value::Nil
    }
    /// Converts an object, borrowed or not; `depth` counts the containers around it.
    unsafe fn value<'a>(&'a self, o: Obj, depth: u32) -> Value<'a> {
        unsafe {
            let s = &*state();
            let flags = PyType_GetFlags((*o).class);
            if flags & STR != 0 {
                let mut n = 0;
                let p = PyUnicode_AsUTF8AndSize(o, &mut n);
                if p.is_null() {
                    // Lone surrogates.
                    PyErr_Clear();
                    let bytes = PyUnicode_AsEncodedString(o, c"utf-8".as_ptr(), c"replace".as_ptr());
                    let mut p = null();
                    if bytes.is_null() || PyBytes_AsStringAndSize(bytes, &mut p, &mut n) < 0 {
                        return self.fail();
                    }
                    self.hold(bytes, 0);
                    return Value::str(text(p, n));
                }
                if n as usize <= SHORT {
                    return Value::str(self.arena.str(text(p, n)));
                }
                Py_IncRef(o);
                self.hold(o, 0);
                return Value::str(text(p, n));
            }
            if flags & (DICT | LIST | TUPLE) != 0 {
                if depth > MAX_DEPTH {
                    raise("Liquid error: data is nested too deeply or contains a cycle");
                    return self.fail();
                }
                Py_IncRef(o);
                return Value::Host(flags & DICT == 0, self.hold(o, depth), self.me.get().unwrap_unchecked());
            }
            if o == s.none {
                return Value::Nil;
            }
            if o == s.truth || o == s.falsity {
                return Value::Bool(o == s.truth);
            }
            if flags & LONG != 0 {
                let mut overflow = 0;
                let v = PyLong_AsLongLongAndOverflow(o, &mut overflow);
                if overflow == 0 {
                    return Value::Int(v);
                }
            } else if (*o).class == s.float || PyType_IsSubtype((*o).class, s.float) != 0 {
                return Value::Float(PyFloat_AsDouble(o));
            }
            // Anything else decides itself what it looks like: `__liquid__()` or `str()`.
            let f = if flags & LONG == 0 { PyObject_GetAttrString(o, c"__liquid__".as_ptr()) } else { null_mut() };
            let new = if f.is_null() {
                PyErr_Clear();
                PyObject_Str(o)
            } else {
                let v = PyObject_CallObject(f, null_mut());
                Py_DecRef(f);
                v
            };
            if new.is_null() {
                return self.fail();
            }
            if depth > MAX_DEPTH {
                raise("Liquid error: __liquid__() does not end");
                return self.fail();
            }
            let v = self.value(new, depth + 1);
            Py_DecRef(new);
            // Integers beyond 64 bits stay numbers.
            match v {
                Value::Str(s) if flags & LONG != 0 => Value::Big(s),
                v => v,
            }
        }
    }
    fn release(&mut self) {
        self.arena.reset();
        self.work.reset();
        self.memo.clear();
        self.failed.set(false);
        let mut held = core::mem::take(self.held.get_mut());
        // Destructors run Python code, so nothing of ours may be borrowed meanwhile.
        held.drain(..).for_each(|(o, _)| unsafe { Py_DecRef(o) });
        if held.capacity() <= 1 << 16 {
            *self.held.get_mut() = held;
        }
    }
}
unsafe fn text<'a>(p: *const u8, n: isize) -> &'a str {
    unsafe { core::str::from_utf8_unchecked(core::slice::from_raw_parts(p, n as usize)) }
}
unsafe fn string(s: &str) -> Obj {
    unsafe { PyUnicode_FromStringAndSize(s.as_ptr(), s.len() as isize) }
}
unsafe fn raise(message: &str) {
    unsafe {
        let s = string(message);
        PyErr_SetObject((*state()).error, s);
        Py_DecRef(s);
    }
}
/// The interned `str` for a property name, as a borrowed reference. `None` if there are too many.
unsafe fn key(name: &str, hint: &AtomicU32) -> Option<Obj> {
    unsafe {
        let s = state();
        let h = hint.load(Relaxed);
        if h >> 31 != 0 {
            return Some((&(*s).keys)[(h & !(1 << 31)) as usize]);
        }
        let mut k = string(name);
        let found = PyDict_GetItemWithError((*s).index, k);
        let i = if found.is_null() {
            if (*s).keys.len() >= crate::memo::NAMES.0 || name.len() > crate::memo::NAMES.1 {
                Py_DecRef(k);
                return None;
            }
            PyUnicode_InternInPlace(&mut k);
            let n = PyLong_FromLongLong((*s).keys.len() as i64);
            PyDict_SetItem((*s).index, k, n);
            Py_DecRef(n);
            (*s).keys.push(k);
            (*s).keys.len() - 1
        } else {
            Py_DecRef(k);
            PyLong_AsLongLongAndOverflow(found, &mut 0) as usize
        };
        hint.store(i as u32 | 1 << 31, Relaxed);
        Some((&(*s).keys)[i])
    }
}
impl Py {
    fn member<'a>(&'a self, id: u32, k: Value<'a>, hint: Option<&AtomicU32>) -> Value<'a> {
        let o = self.held.borrow()[id as usize].0;
        unsafe {
            let flags = PyType_GetFlags((*o).class);
            if flags & DICT != 0 {
                let (k, owned) = match (k, hint) {
                    (Value::Str(s), h) => match h.and_then(|h| key(&s, h)) {
                        Some(k) => (k, false),
                        None => (string(&s), true),
                    },
                    (Value::Int(i), _) => (PyLong_FromLongLong(i), true),
                    _ => return Value::Undefined,
                };
                let v = PyDict_GetItemWithError(o, k);
                if owned {
                    Py_DecRef(k);
                }
                return match v.is_null() {
                    false => self.value(v, 0),
                    true if PyErr_Occurred().is_null() => Value::Undefined,
                    true => self.fail(),
                };
            }
            let Value::Int(i) = k else { return Value::Undefined };
            let n = if flags & LIST != 0 { PyList_Size(o) } else { PyTuple_Size(o) } as i64;
            let i = if i < 0 { i + n } else { i };
            if i < 0 || i >= n {
                return Value::Nil;
            }
            self.value(
                if flags & LIST != 0 { PyList_GetItem(o, i as isize) } else { PyTuple_GetItem(o, i as isize) },
                0,
            )
        }
    }
    fn whole<'a>(&'a self, id: u32) -> Value<'a> {
        let (o, depth) = self.held.borrow()[id as usize];
        unsafe {
            let flags = PyType_GetFlags((*o).class);
            // The container may change under our feet, so sizes are only a first guess.
            if flags & DICT != 0 {
                let mut out = List::new(&self.arena, PyDict_Size(o) as usize);
                let (mut at, mut k, mut v) = (0, null_mut(), null_mut());
                while !self.failed.get() && PyDict_Next(o, &mut at, &mut k, &mut v) != 0 {
                    Py_IncRef(k);
                    Py_IncRef(v);
                    out.push([self.value(k, depth + 1), self.value(v, depth + 1)]);
                    Py_DecRef(k);
                    Py_DecRef(v);
                }
                return Value::object(out.done());
            }
            let list = flags & LIST != 0;
            let size = || if list { PyList_Size(o) } else { PyTuple_Size(o) };
            let mut out = List::new(&self.arena, size() as usize);
            let mut i = 0;
            while !self.failed.get() && i < size() {
                out.push(self.value(if list { PyList_GetItem(o, i) } else { PyTuple_GetItem(o, i) }, depth + 1));
                i += 1;
            }
            Value::array(out.done())
        }
    }
}
impl Host for Py {
    fn get<'a>(&'a self, id: u32, k: Value<'a>, hint: Option<&AtomicU32>) -> Value<'a> {
        if self.failed.get() {
            return Value::Nil;
        }
        unsafe { self.memo.get(&self.arena, id, k, hint, || self.member(id, k, hint)) }
    }
    fn load<'a>(&'a self, id: u32) -> Value<'a> {
        if self.failed.get() {
            return Value::Nil;
        }
        unsafe { self.memo.load(id, || self.whole(id)) }
    }
}

/// Instances of `Template` and `Partials`: the Rust value and, for templates, its partials.
#[repr(C)]
struct Instance {
    head: PyObject,
    inner: *mut c_void,
    partials: Obj,
}
unsafe fn instance(class: Obj, inner: *mut c_void, partials: Obj) -> Obj {
    unsafe {
        let o = PyType_GenericAlloc(class, 0) as *mut Instance;
        if !o.is_null() {
            ((*o).inner, (*o).partials) = (inner, partials);
        }
        o as Obj
    }
}
/// Frees the object itself; heap types are referenced by their instances.
unsafe fn free(o: Obj) {
    unsafe {
        let class = (*o).class;
        PyObject_Free(o);
        Py_DecRef(class);
    }
}
macro_rules! arguments {
    ($args:ident, $kwargs:ident, $format:literal, [$($name:literal),*], $($out:expr),*) => {{
        let names = [$($name.as_ptr()),*, null()];
        if PyArg_ParseTupleAndKeywords($args, $kwargs, $format.as_ptr(), names.as_ptr(), $($out),*) == 0 {
            return null_mut();
        }
    }};
}

unsafe extern "C" fn template_new(class: Obj, args: Obj, kwargs: Obj) -> Obj {
    unsafe {
        let (mut source, mut n, mut partials) = (null_mut::<PyObject>(), 0, null_mut::<PyObject>());
        arguments!(args, kwargs, c"U|O:Template", [c"source", c"partials"], &mut source, &mut partials);
        let source = PyUnicode_AsUTF8AndSize(source, &mut n);
        if source.is_null() {
            return null_mut();
        }
        if partials == (*state()).none {
            partials = null_mut();
        }
        if !partials.is_null() && (*partials).class != (*state()).partials {
            PyErr_BadArgument();
            return null_mut();
        }
        match Template::parse(text(source, n)) {
            Ok(t) => {
                if !partials.is_null() {
                    Py_IncRef(partials);
                }
                instance(class, Box::into_raw(Box::new(t)).cast(), partials)
            }
            Err(e) => {
                raise(&e.full());
                null_mut()
            }
        }
    }
}
unsafe extern "C" fn template_free(o: Obj) {
    unsafe {
        let i = o as *mut Instance;
        drop(Box::from_raw((*i).inner as *mut Template));
        if !(*i).partials.is_null() {
            Py_DecRef((*i).partials);
        }
        free(o);
    }
}
unsafe extern "C" fn partials_new(class: Obj, args: Obj, kwargs: Obj) -> Obj {
    unsafe {
        let mut sources = null_mut::<PyObject>();
        arguments!(args, kwargs, c"O:Partials", [c"sources"], &mut sources);
        if PyType_GetFlags((*sources).class) & DICT == 0 {
            PyErr_BadArgument();
            return null_mut();
        }
        let mut all = Partials::new();
        let (mut at, mut k, mut v) = (0, null_mut(), null_mut());
        while PyDict_Next(sources, &mut at, &mut k, &mut v) != 0 {
            let (mut n, mut m) = (0, 0);
            let name = PyUnicode_AsUTF8AndSize(k, &mut n);
            let source = if name.is_null() { null() } else { PyUnicode_AsUTF8AndSize(v, &mut m) };
            if source.is_null() {
                return null_mut();
            }
            if let Err(e) = all.insert(text(name, n), text(source, m)) {
                raise(&e.full());
                return null_mut();
            }
        }
        instance(class, Box::into_raw(Box::new(all)).cast(), null_mut())
    }
}
unsafe extern "C" fn partials_free(o: Obj) {
    unsafe {
        drop(Box::from_raw((*(o as *mut Instance)).inner as *mut Partials));
        free(o);
    }
}

unsafe extern "C" fn variables(this: Obj, _: Obj) -> Obj {
    unsafe {
        let names = (*((*(this as *mut Instance)).inner as *const Template)).variables();
        let list = PyList_New(names.len() as isize);
        if list.is_null() {
            return list;
        }
        for (i, name) in names.into_iter().enumerate() {
            let name = PyUnicode_FromStringAndSize(name.as_ptr(), name.len() as isize);
            if name.is_null() {
                Py_DecRef(list);
                return null_mut();
            }
            PyList_SetItem(list, i as isize, name);
        }
        list
    }
}
unsafe extern "C" fn render(this: Obj, args: Obj, kwargs: Obj) -> Obj {
    unsafe {
        let s = state();
        let (mut data, mut strict, mut now, mut offset, mut limits) =
            ((*s).none, 0 as c_int, (*s).none, 0 as c_int, null_mut::<PyObject>());
        arguments!(
            args,
            kwargs,
            c"|O$pOiO:render",
            [c"data", c"strict", c"now", c"utc_offset", c"limits"],
            &mut data,
            &mut strict,
            &mut now,
            &mut offset,
            &mut limits
        );
        let now = if now == (*s).none { time(null_mut()) } else { PyFloat_AsDouble(now) as i64 };
        if !PyErr_Occurred().is_null() {
            return null_mut();
        }
        let mut bounds = Limits::NONE;
        if !limits.is_null() && limits != (*s).none {
            let l = &mut bounds;
            for (name, l) in [
                ("render_length", &mut l.render_length),
                ("render_score", &mut l.render_score),
                ("assign_score", &mut l.assign_score),
                ("cumulative_render_score", &mut l.cumulative_render_score),
                ("cumulative_assign_score", &mut l.cumulative_assign_score),
                ("filter_score", &mut l.filter_score),
            ] {
                let k = string(name);
                let v = PyDict_GetItemWithError(limits, k);
                Py_DecRef(k);
                if !v.is_null() {
                    *l = PyLong_AsLongLongAndOverflow(v, &mut 0) as u64;
                }
                if !PyErr_Occurred().is_null() {
                    return null_mut();
                }
            }
        }
        if data != (*s).none && PyType_GetFlags((*data).class) & DICT == 0 {
            PyErr_BadArgument();
            return null_mut();
        }
        let this = this as *mut Instance;
        let opts = Options {
            partials: (*this)
                .partials
                .as_ref()
                .map(|p| &*((*(p as *const _ as *const Instance)).inner as *const Partials)),
            strict_errors: strict != 0,
            now,
            utc_offset: offset as i64,
            limits: bounds,
        };
        let mut py = (*s).idle.pop().unwrap_or_else(|| {
            Box::new(Py {
                arena: Arena::new(),
                work: Arena::new(),
                memo: Memo::default(),
                out: Vec::new(),
                held: RefCell::new(Vec::new()),
                failed: Cell::new(false),
                me: Cell::new(None),
            })
        });
        let mut out = core::mem::take(&mut py.out);
        out.clear();
        let r = {
            // SAFETY: `py` and `host` outlive the render, and no value survives it.
            let host: &'static dyn Host = &*(&*py as *const Py);
            py.me.set((&raw const host).as_ref());
            let data = if data == (*s).none { Value::Nil } else { py.value(data, 0) };
            (*((*this).inner as *const Template)).render_into(&py.work, data, &opts, &mut out)
        };
        let result = if py.failed.get() {
            null_mut()
        } else {
            match r {
                Ok(_) => PyUnicode_FromStringAndSize(out.as_ptr(), out.len() as isize),
                Err(e) => {
                    raise(&e.full());
                    null_mut()
                }
            }
        };
        if out.capacity() <= 1 << 20 {
            py.out = out;
        }
        // Releasing may run destructors, which must not see or replace the pending exception.
        let mut pending = [null_mut(); 3];
        let [a, b, c] = &mut pending;
        PyErr_Fetch(a, b, c);
        py.release();
        PyErr_Restore(pending[0], pending[1], pending[2]);
        (*s).idle.push(py);
        result
    }
}
#[unsafe(no_mangle)]
unsafe extern "C" fn PyInit__native() -> Obj {
    struct Tables {
        def: ModuleDef,
        methods: [MethodDef; 3],
    }
    const END: MethodDef = MethodDef { name: null(), call: None, flags: 0, doc: null() };
    static TABLES: Global<Tables> = Global(UnsafeCell::new(Tables {
        def: ModuleDef {
            base: [1, 0, 0, 0, 0],
            name: c"_native".as_ptr(),
            doc: null(),
            size: -1,
            methods: null_mut(),
            rest: [0; 4],
        },
        methods: [
            MethodDef {
                name: c"render".as_ptr(),
                call: Some(render),
                flags: 3, // METH_VARARGS | METH_KEYWORDS
                doc: c"render($self, data=None, *, strict=False, now=None, utc_offset=0, limits=None)\n--\n\n".as_ptr(),
            },
            MethodDef {
                name: c"variables".as_ptr(),
                // SAFETY: Python passes two arguments to functions with these flags.
                call: Some(unsafe { core::mem::transmute::<unsafe extern "C" fn(Obj, Obj) -> Obj, Method>(variables) }),
                flags: 4, // METH_NOARGS
                doc: c"variables($self)\n--\n\n".as_ptr(),
            },
            END,
        ],
    }));
    unsafe fn class(name: &CStr, slots: &[Slot]) -> Obj {
        // Py_TPFLAGS_DEFAULT | Py_TPFLAGS_IMMUTABLETYPE
        let spec = Spec {
            name: name.as_ptr(),
            size: size_of::<Instance>() as c_int,
            item_size: 0,
            flags: 1 << 8,
            slots: slots.as_ptr(),
        };
        unsafe { PyType_FromSpec(&spec) }
    }
    unsafe {
        let (tables, s) = (TABLES.0.get(), state());
        let m = PyModule_Create2(&raw mut (*tables).def, 3); // PYTHON_ABI_VERSION
        if m.is_null() {
            return m;
        }
        (*s).none = Py_BuildValue(c"".as_ptr());
        (*s).truth = PyBool_FromLong(1);
        (*s).falsity = PyBool_FromLong(0);
        (*s).float = (*PyFloat_FromDouble(0.5)).class;
        (*s).index = PyDict_New();
        (*s).error = PyErr_NewException(c"blazing_liquid.LiquidError".as_ptr(), null_mut(), null_mut());
        // Py_tp_dealloc = 52, Py_tp_methods = 64, Py_tp_new = 65
        let template = class(
            c"blazing_liquid.Template",
            &[
                Slot { slot: 65, value: template_new as *const c_void },
                Slot { slot: 52, value: template_free as *const c_void },
                Slot { slot: 64, value: (&raw const (*tables).methods).cast() },
                Slot { slot: 0, value: null() },
            ],
        );
        (*s).partials = class(
            c"blazing_liquid.Partials",
            &[
                Slot { slot: 65, value: partials_new as *const c_void },
                Slot { slot: 52, value: partials_free as *const c_void },
                Slot { slot: 0, value: null() },
            ],
        );
        for (name, v) in [(c"Template", template), (c"Partials", (*s).partials), (c"LiquidError", (*s).error)] {
            if v.is_null() || PyModule_AddObjectRef(m, name.as_ptr(), v) < 0 {
                return null_mut();
            }
        }
        m
    }
}
