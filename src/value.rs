//! 16-byte `Copy` values and the bump arena they live in.
use alloc::alloc::{Layout, alloc, dealloc, handle_alloc_error};
use alloc::vec::Vec;
use core::cell::{Cell, RefCell};
use core::marker::PhantomData;
use core::ops::{Deref, DerefMut};
use core::sync::atomic::AtomicU32;

/// `&'a [T]` squeezed into 12 bytes so that `Value` stays at 16.
#[repr(C, packed(4))]
pub struct Slice<'a, T> {
    len: u32,
    ptr: *const T,
    life: PhantomData<&'a [T]>,
}
impl<T> Clone for Slice<'_, T> {
    #[inline(always)]
    fn clone(&self) -> Self {
        *self
    }
}
impl<T> Copy for Slice<'_, T> {}
impl<'a, T> Slice<'a, T> {
    #[inline(always)]
    pub fn new(s: &'a [T]) -> Self {
        assert!(s.len() <= u32::MAX as usize);
        Slice { len: s.len() as u32, ptr: s.as_ptr(), life: PhantomData }
    }
    #[inline(always)]
    pub fn get(self) -> &'a [T] {
        // SAFETY: only built from a live `&'a [T]` (or by FFI writers that uphold the same).
        unsafe { core::slice::from_raw_parts(self.ptr, self.len as usize) }
    }
}
impl<'a, T> Deref for Slice<'a, T> {
    type Target = [T];
    #[inline(always)]
    fn deref(&self) -> &[T] {
        self.get()
    }
}

/// UTF-8 text borrowed from the input, the template or the arena.
#[repr(transparent)]
#[derive(Clone, Copy)]
pub struct Str<'a>(Slice<'a, u8>);
impl<'a> Str<'a> {
    #[inline(always)]
    pub fn get(self) -> &'a str {
        // SAFETY: only built from `&str`.
        unsafe { core::str::from_utf8_unchecked(self.0.get()) }
    }
}
impl Deref for Str<'_> {
    type Target = str;
    #[inline(always)]
    fn deref(&self) -> &str {
        self.get()
    }
}

/// A Liquid value. The layout is part of the C ABI: tag in byte 0, `u32` length at 4, payload at 8.
#[repr(u8)]
#[derive(Clone, Copy)]
pub enum Value<'a> {
    /// "No such variable"; never visible to templates.
    Undefined = 0,
    Nil = 1,
    Bool(bool) = 2,
    Int(i64) = 3,
    Float(f64) = 4,
    Str(Str<'a>) = 5,
    Array(Slice<'a, Value<'a>>) = 6,
    /// Key/value pairs in insertion order.
    Object(Slice<'a, [Value<'a>; 2]>) = 7,
    /// Decimal digits of an integer outside the `i64` range.
    Big(Str<'a>) = 8,
    /// Inclusive integer range.
    Range(&'a [i64; 2]) = 9,
    /// Host object with computed properties.
    Drop(&'a &'a dyn Object) = 10,
    Blank = 11,
    Empty = 12,
    /// The variable `self`: every variable visible at one level of nested renders.
    #[doc(hidden)]
    Scope(u32) = 13,
    /// Array (`true`) or object that stays with the host until it is needed: its number there, and
    /// who to ask.
    Host(bool, u32, &'a &'a dyn Host) = 14,
}
const _: () = assert!(size_of::<Value>() == 16 && align_of::<Value>() == 8);

/// Owner of containers that are converted on demand, so that templates only pay for what they read.
/// Unlike an [`Object`], such a container behaves exactly like a plain array or object.
pub trait Host {
    /// One property of container `id`, or `Undefined` if there is none. Keys are strings, or
    /// integers for arrays. `hint` starts at 0 and belongs to one key: use it to remember how to
    /// find that key quickly. Set its top bit, which marks it as yours.
    fn get<'a>(&'a self, id: u32, key: Value<'a>, hint: Option<&AtomicU32>) -> Value<'a>;
    /// The whole container as an `Array` or `Object`, whose elements may be `Host` values again.
    fn load<'a>(&'a self, id: u32) -> Value<'a>;
}

/// A host object whose properties are computed on access (a Liquid "drop").
pub trait Object {
    fn get<'a>(&'a self, key: Value<'a>, arena: &'a Arena) -> Result<Value<'a>, crate::Error>;
    /// Primitive used for truthiness, comparison and arithmetic.
    fn value<'a>(&'a self, _arena: &'a Arena) -> Option<Value<'a>> {
        None
    }
    fn items<'a>(&'a self, _arena: &'a Arena) -> Option<&'a [Value<'a>]> {
        None
    }
    fn text<'a>(&'a self, arena: &'a Arena) -> &'a str;
}

impl<'a> Value<'a> {
    #[inline(always)]
    pub fn str(s: &'a str) -> Self {
        Value::Str(Str(Slice::new(s.as_bytes())))
    }
    #[inline(always)]
    pub fn array(s: &'a [Value<'a>]) -> Self {
        Value::Array(Slice::new(s))
    }
    #[inline(always)]
    pub fn object(s: &'a [[Value<'a>; 2]]) -> Self {
        Value::Object(Slice::new(s))
    }
    pub(crate) fn big(s: &'a str) -> Self {
        Value::Big(Str(Slice::new(s.as_bytes())))
    }
    #[inline(always)]
    pub fn is_nil(self) -> bool {
        matches!(self, Value::Nil | Value::Undefined)
    }
    /// Fetches a container that is still with the host.
    #[inline(always)]
    pub(crate) fn plain(self) -> Self {
        if let Value::Host(_, id, host) = self { host.load(id) } else { self }
    }
    /// The elements, if this is an array.
    pub(crate) fn elements(self) -> Option<&'a [Value<'a>]> {
        match self {
            Value::Array(s) => Some(s.get()),
            Value::Host(true, ..) => self.plain().elements(),
            _ => None,
        }
    }
    /// Resolves a drop to the primitive it stands for.
    #[inline(always)]
    pub(crate) fn prim(self, a: &'a Arena) -> Self {
        match self {
            Value::Drop(d) => d.value(a).unwrap_or(self),
            v => v,
        }
    }
    #[inline(always)]
    pub(crate) fn truthy(self) -> bool {
        !matches!(self, Value::Nil | Value::Undefined | Value::Bool(false))
    }
    pub(crate) fn is_empty(self) -> bool {
        match self {
            Value::Str(s) => s.is_empty(),
            Value::Array(s) => s.is_empty(),
            Value::Object(s) => s.is_empty(),
            Value::Host(..) => self.plain().is_empty(),
            _ => false,
        }
    }
    pub(crate) fn is_blank(self) -> bool {
        match self {
            Value::Str(s) => s.chars().all(char::is_whitespace),
            v => !v.truthy() || v.is_empty(),
        }
    }
}
impl From<bool> for Value<'_> {
    fn from(v: bool) -> Self {
        Value::Bool(v)
    }
}
impl From<i64> for Value<'_> {
    fn from(v: i64) -> Self {
        Value::Int(v)
    }
}
impl From<f64> for Value<'_> {
    fn from(v: f64) -> Self {
        Value::Float(v)
    }
}
impl<'a> From<&'a str> for Value<'a> {
    fn from(v: &'a str) -> Self {
        Value::str(v)
    }
}

/// Short-string equality without a `memcmp` call; property names are almost always <= 16 bytes.
#[inline(always)]
pub(crate) fn same(a: &str, b: &str) -> bool {
    let (n, p, q) = (a.len(), a.as_ptr(), b.as_ptr());
    if n != b.len() {
        return false;
    }
    // SAFETY: every read stays inside the `n` bytes checked by the surrounding branch.
    unsafe {
        let r8 = |p: *const u8, i| (p.add(i) as *const u64).read_unaligned();
        let r4 = |p: *const u8, i| (p.add(i) as *const u32).read_unaligned();
        match n {
            0 => true,
            1..=3 => *p == *q && *p.add(n / 2) == *q.add(n / 2) && *p.add(n - 1) == *q.add(n - 1),
            4..=8 => r4(p, 0) == r4(q, 0) && r4(p, n - 4) == r4(q, n - 4),
            9..=16 => r8(p, 0) == r8(q, 0) && r8(p, n - 8) == r8(q, n - 8),
            _ => a.as_bytes() == b.as_bytes(),
        }
    }
}

/// `out.extend_from_slice(s)` that copies short strings, the bulk of all output, without a call.
#[inline(always)]
pub(crate) fn put(out: &mut Vec<u8>, s: &[u8]) {
    let n = s.len();
    out.reserve(n);
    // SAFETY: `n` bytes of spare capacity were just reserved, and every access stays inside them:
    // for each size class, the two (possibly overlapping) copies cover exactly `n` bytes.
    unsafe {
        let (from, to) = (s.as_ptr(), out.as_mut_ptr().add(out.len()));
        macro_rules! ends {
            ($t:ty) => {{
                let k = n - size_of::<$t>();
                let (a, b) = ((from as *const $t).read_unaligned(), (from.add(k) as *const $t).read_unaligned());
                (to as *mut $t).write_unaligned(a);
                (to.add(k) as *mut $t).write_unaligned(b);
            }};
        }
        match n {
            0 => {}
            1 => *to = *from,
            2..=3 => ends!(u16),
            4..=7 => ends!(u32),
            8..=16 => ends!(u64),
            17..=32 => ends!([u64; 2]),
            _ => core::ptr::copy_nonoverlapping(from, to, n),
        }
        out.set_len(out.len() + n);
    }
}

/// Bump allocator. Everything a render creates lives here and is released at once.
#[repr(C)] // `cur` and `end` come first: the JavaScript binding allocates by itself
pub struct Arena {
    cur: Cell<usize>,
    end: Cell<usize>,
    chunks: RefCell<Vec<(*mut u8, usize)>>,
    active: Cell<usize>,
    /// Size of the next chunk.
    pub(crate) next: Cell<usize>,
    /// Growable tails: (end of data, end of capacity). Lets `x = x | append: y` extend in place.
    tails: [Cell<(usize, usize)>; 4],
    next_tail: Cell<usize>,
}
// SAFETY: a plain owner of heap memory; it is not `Sync`.
unsafe impl Send for Arena {}

#[derive(Clone, Copy)]
pub(crate) struct Mark(usize, usize, usize, usize);

const FIRST: usize = 4096;
const KEEP: usize = 1 << 20;

impl Default for Arena {
    fn default() -> Self {
        Self::new()
    }
}
#[allow(clippy::mut_from_ref)] // every call returns memory of its own
impl Arena {
    pub const fn new() -> Self {
        Arena {
            cur: Cell::new(0),
            end: Cell::new(0),
            chunks: RefCell::new(Vec::new()),
            active: Cell::new(0),
            next: Cell::new(FIRST),
            tails: [const { Cell::new((0, 0)) }; 4],
            next_tail: Cell::new(0),
        }
    }
    #[inline(always)]
    fn raw(&self, size: usize, align: usize) -> *mut u8 {
        let p = (self.cur.get() + align - 1) & !(align - 1);
        // `end - p` cannot wrap because `p <= end` is checked first.
        if p <= self.end.get() && size <= self.end.get() - p && p != 0 {
            self.cur.set(p + size);
            return p as *mut u8;
        }
        self.grow(size, align)
    }
    #[cold]
    #[inline(never)]
    fn grow(&self, size: usize, align: usize) -> *mut u8 {
        let mut chunks = self.chunks.borrow_mut();
        let mut i = if self.end.get() == 0 { 0 } else { self.active.get() + 1 };
        // Drop retained chunks that are too small rather than leaving holes.
        while i < chunks.len() && chunks[i].1 < size + 8 {
            let (p, n) = chunks.remove(i);
            // SAFETY: allocated below with this exact layout.
            unsafe { dealloc(p, Layout::from_size_align_unchecked(n, 8)) };
        }
        if i >= chunks.len() {
            i = chunks.len();
            let n = size.checked_add(8).and_then(|s| s.max(self.next.get()).checked_next_multiple_of(8));
            let layout = Layout::from_size_align(n.expect("allocation too large"), 8).expect("allocation too large");
            // SAFETY: the size is never zero.
            let p = unsafe { alloc(layout) };
            if p.is_null() {
                handle_alloc_error(layout);
            }
            chunks.push((p, layout.size()));
            self.next.set((layout.size() * 2).min(KEEP));
        }
        let (p, n) = chunks[i];
        self.active.set(i);
        self.cur.set(p as usize);
        self.end.set(p as usize + n);
        drop(chunks);
        self.raw(size, align)
    }
    /// Uninitialised room for `n` values.
    #[inline(always)]
    fn room<T>(&self, n: usize) -> *mut T {
        const { assert!(align_of::<T>() <= 8) };
        self.raw(n.checked_mul(size_of::<T>()).expect("allocation too large"), align_of::<T>()) as *mut T
    }
    /// Uninitialised, 8-byte aligned bytes that still count as free.
    #[cfg(feature = "ffi")]
    pub(crate) fn reserve(&self, size: usize) -> *mut u8 {
        let p = self.raw(size, 8);
        self.cur.set(p as usize);
        p
    }
    /// Free memory, at least `size` bytes, that `used` can claim afterwards.
    #[cfg(feature = "node")]
    pub(crate) fn spare(&self, size: usize) -> (*mut u8, usize) {
        if self.end.get() - self.cur.get() < size {
            self.raw(size, 1);
            self.cur.set(self.cur.get() - size);
        }
        (self.cur.get() as *mut u8, self.end.get() - self.cur.get())
    }
    #[cfg(feature = "node")]
    pub(crate) fn used(&self, size: usize) {
        self.cur.set(self.cur.get() + size);
    }
    #[inline(always)]
    pub fn one<T>(&self, v: T) -> &mut T {
        const { assert!(!core::mem::needs_drop::<T>()) };
        let p = self.room::<T>(1);
        // SAFETY: fresh, aligned, exclusive memory.
        unsafe {
            p.write(v);
            &mut *p
        }
    }
    #[inline(always)]
    pub fn slice<T: Copy>(&self, s: &[T]) -> &mut [T] {
        let p = self.room::<T>(s.len());
        // SAFETY: fresh, aligned, exclusive memory of the right length.
        unsafe {
            core::ptr::copy_nonoverlapping(s.as_ptr(), p, s.len());
            core::slice::from_raw_parts_mut(p, s.len())
        }
    }
    /// Moves a `Vec` in, trading its spare capacity and heap block for arena space.
    pub(crate) fn take<T>(&self, v: Vec<T>) -> &mut [T] {
        const { assert!(!core::mem::needs_drop::<T>()) };
        let p = self.room::<T>(v.len());
        // SAFETY: a move; the `Vec` drops its buffer but `T` has no destructor.
        unsafe {
            core::ptr::copy_nonoverlapping(v.as_ptr(), p, v.len());
            core::slice::from_raw_parts_mut(p, v.len())
        }
    }
    pub fn fill<T: Copy>(&self, n: usize, v: T) -> &mut [T] {
        let p = self.room::<T>(n);
        // SAFETY: as above; every element is initialised before the slice is formed.
        unsafe {
            for i in 0..n {
                p.add(i).write(v);
            }
            core::slice::from_raw_parts_mut(p, n)
        }
    }
    #[inline(always)]
    pub fn str(&self, s: &str) -> &str {
        // SAFETY: a byte copy of valid UTF-8.
        unsafe { core::str::from_utf8_unchecked(self.slice(s.as_bytes())) }
    }
    /// Builds an object from borrowed keys and values.
    pub fn object<'a>(&'a self, pairs: &[(&'a str, Value<'a>)]) -> Value<'a> {
        let out = self.fill(pairs.len(), [Value::Nil; 2]);
        for (o, p) in out.iter_mut().zip(pairs) {
            *o = [Value::str(p.0), p.1];
        }
        Value::object(out)
    }
    pub fn array<'a>(&'a self, items: &[Value<'a>]) -> Value<'a> {
        Value::array(self.slice(items))
    }
    /// Wraps a host object.
    pub fn drop_ref<'a>(&'a self, d: &'a dyn Object) -> Value<'a> {
        let slot: &'a &'a dyn Object = self.one(d);
        Value::Drop(slot)
    }
    /// `a + b`, amortised O(len b) when `a` is itself the result of an earlier `concat`.
    pub(crate) fn concat<'a, T: Copy>(&'a self, a: &'a [T], b: &[T]) -> &'a [T] {
        let bytes = size_of_val(b);
        let (start, end) = (a.as_ptr() as usize, a.as_ptr() as usize + size_of_val(a));
        for t in &self.tails {
            let (at, limit) = t.get();
            if at == end && !a.is_empty() && limit - end >= bytes {
                t.set((end + bytes, limit));
                // SAFETY: `end..end + bytes` is spare capacity owned by this arena, and no live
                // slice covers it: a tail only ever hands out each byte once.
                unsafe {
                    core::ptr::copy(b.as_ptr(), end as *mut T, b.len());
                    return core::slice::from_raw_parts(start as *const T, a.len() + b.len());
                }
            }
        }
        let len = a.len() + b.len();
        let p = self.room::<T>(len.checked_mul(2).expect("allocation too large"));
        // SAFETY: fresh memory with room for both halves.
        let out = unsafe {
            core::ptr::copy_nonoverlapping(a.as_ptr(), p, a.len());
            core::ptr::copy_nonoverlapping(b.as_ptr(), p.add(a.len()), b.len());
            core::slice::from_raw_parts(p, len)
        };
        let data_end = p as usize + size_of_val(out);
        self.tails[self.next_tail.get() % 4].set((data_end, data_end + size_of_val(out)));
        self.next_tail.set(self.next_tail.get() + 1);
        out
    }
    #[inline(always)]
    pub(crate) fn mark(&self) -> Mark {
        Mark(self.active.get(), self.cur.get(), self.end.get(), self.next_tail.get())
    }
    /// # Safety
    /// Nothing allocated since `m` may be used again.
    #[inline(always)]
    pub(crate) unsafe fn rewind(&self, m: Mark) {
        if self.cur.get() != m.1 {
            self.active.set(m.0);
            self.cur.set(m.1);
            self.end.set(m.2);
            for i in m.3..self.next_tail.get().min(m.3 + 4) {
                self.tails[i % 4].set((0, 0));
            }
        }
    }
    /// Frees all values, keeping at most `KEEP` bytes for reuse.
    pub fn reset(&mut self) {
        let mut total = 0;
        self.chunks.get_mut().retain(|&(p, n)| {
            total += n;
            if total > KEEP {
                // SAFETY: allocated in `grow` with this exact layout; `&mut self` proves no borrows.
                unsafe { dealloc(p, Layout::from_size_align_unchecked(n, 8)) };
            }
            total <= KEEP
        });
        self.tails = [const { Cell::new((0, 0)) }; 4];
        self.active.set(0);
        let (p, n) = self.chunks.get_mut().first().copied().unwrap_or((core::ptr::null_mut(), 0));
        self.cur.set(p as usize);
        self.end.set(p as usize + n);
    }
}
/// A growing list in an arena. It extends in place while nothing else is allocated.
pub(crate) struct List<'a, T: Copy> {
    arena: &'a Arena,
    ptr: *mut T,
    len: usize,
    cap: usize,
}
impl<'a, T: Copy> List<'a, T> {
    #[inline(always)]
    pub fn new(arena: &'a Arena, cap: usize) -> Self {
        let ptr = if cap == 0 { core::ptr::dangling_mut() } else { arena.room(cap) };
        List { arena, ptr, len: 0, cap }
    }
    #[inline(always)]
    pub fn push(&mut self, v: T) {
        if self.len == self.cap {
            self.grow();
        }
        // SAFETY: `len < cap`, and the first `cap` elements belong to this list alone.
        unsafe { self.ptr.add(self.len).write(v) };
        self.len += 1;
    }
    #[inline(never)]
    fn grow(&mut self) {
        let (a, more) = (self.arena, self.cap.max(4));
        let end = self.ptr as usize + self.cap * size_of::<T>();
        if self.cap > 0 && end == a.cur.get() && more * size_of::<T>() <= a.end.get() - end {
            a.cur.set(end + more * size_of::<T>());
        } else {
            let p = a.room::<T>(self.cap + more);
            // SAFETY: fresh memory, larger than the initialised part that moves there.
            unsafe { core::ptr::copy_nonoverlapping(self.ptr, p, self.len) };
            self.ptr = p;
        }
        self.cap += more;
    }
    #[inline(always)]
    pub fn pop(&mut self) -> Option<T> {
        let v = self.last().copied()?;
        self.len -= 1;
        Some(v)
    }
    /// The finished list. Gives unused room back if possible.
    pub fn done(self) -> &'a [T] {
        let end = self.ptr as usize + self.cap * size_of::<T>();
        if self.cap > 0 && end == self.arena.cur.get() {
            self.arena.cur.set(self.ptr as usize + self.len * size_of::<T>());
        }
        // SAFETY: initialised by `push`, and nobody can write to it any more.
        unsafe { core::slice::from_raw_parts(self.ptr, self.len) }
    }
}
impl<T: Copy> Deref for List<'_, T> {
    type Target = [T];
    #[inline(always)]
    fn deref(&self) -> &[T] {
        // SAFETY: the first `len` elements are initialised.
        unsafe { core::slice::from_raw_parts(self.ptr, self.len) }
    }
}
impl<T: Copy> DerefMut for List<'_, T> {
    #[inline(always)]
    fn deref_mut(&mut self) -> &mut [T] {
        // SAFETY: as above, and borrowed exclusively.
        unsafe { core::slice::from_raw_parts_mut(self.ptr, self.len) }
    }
}
impl<T: Copy> Extend<T> for List<'_, T> {
    #[inline(always)]
    fn extend<I: IntoIterator<Item = T>>(&mut self, items: I) {
        items.into_iter().for_each(|v| self.push(v));
    }
}
impl Drop for Arena {
    fn drop(&mut self) {
        for &(p, n) in self.chunks.get_mut().iter() {
            // SAFETY: allocated in `grow` with this exact layout.
            unsafe { dealloc(p, Layout::from_size_align_unchecked(n, 8)) };
        }
    }
}
