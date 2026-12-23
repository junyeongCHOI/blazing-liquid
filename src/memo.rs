//! Remembers what a host answered during a render: templates tend to read the same properties again
//! and again, and every question to the host is far more expensive than a look in here.
use crate::{Arena, Value};
use alloc::vec::Vec;
use core::cell::RefCell;
use core::ptr::null;
use core::sync::atomic::{AtomicU32, Ordering::Relaxed};

/// Hosts keep property names for as long as they live, so they stop at this many, and at this length.
#[cfg(any(feature = "node", feature = "python"))]
pub(crate) const NAMES: (usize, usize) = (1 << 16, 256);

#[derive(Default)]
pub(crate) struct Memo(RefCell<Vec<Seen>>);
/// A container: the properties read so far, and all of it once it was needed as a whole.
#[derive(Clone, Copy)]
struct Seen {
    first: *const Entry,
    whole: Value<'static>,
}
struct Entry {
    key: u32,
    value: Value<'static>,
    next: *const Entry,
}

impl Memo {
    fn seen(&self, id: u32) -> Seen {
        let mut all = self.0.borrow_mut();
        if all.len() <= id as usize {
            all.resize(id as usize + 1, Seen { first: null(), whole: Value::Undefined });
        }
        all[id as usize]
    }
    /// One property of container `id`. The host identifies property names by the hints it sets.
    ///
    /// # Safety
    /// `fetch` returns values that live as long as those in `arena`, which must not be released
    /// before the next `clear`.
    #[inline]
    pub unsafe fn get<'a>(
        &'a self,
        arena: &'a Arena,
        id: u32,
        key: Value<'a>,
        hint: Option<&AtomicU32>,
        fetch: impl FnOnce() -> Value<'a>,
    ) -> Value<'a> {
        let seen = self.seen(id);
        if let (Value::Array(s), Value::Int(i)) = (seen.whole, key) {
            return crate::render::at(s.get(), i);
        }
        let Some(hint) = hint else { return fetch() };
        let k = hint.load(Relaxed);
        if k >> 31 != 0 {
            let mut p = seen.first;
            // SAFETY: entries are part of the arena.
            while let Some(e) = unsafe { p.as_ref() } {
                if e.key == k {
                    return e.value;
                }
                p = e.next;
            }
        }
        let v = fetch();
        let key = hint.load(Relaxed);
        if key >> 31 != 0 {
            // Read again: the host may have rendered something else or found new containers.
            let next = self.0.borrow()[id as usize].first;
            // SAFETY: only the lifetime changes, see above.
            let value = unsafe { core::mem::transmute::<Value<'a>, Value<'static>>(v) };
            self.0.borrow_mut()[id as usize].first = arena.one(Entry { key, value, next });
        }
        v
    }
    /// All of container `id`.
    ///
    /// # Safety
    /// As for `get`.
    pub unsafe fn load<'a>(&'a self, id: u32, fetch: impl FnOnce() -> Value<'a>) -> Value<'a> {
        let whole = self.seen(id).whole;
        if !matches!(whole, Value::Undefined) {
            return whole;
        }
        let v = fetch();
        // SAFETY: as above.
        self.0.borrow_mut()[id as usize].whole = unsafe { core::mem::transmute::<Value<'a>, Value<'static>>(v) };
        v
    }
    pub fn clear(&mut self) {
        let all = self.0.get_mut();
        all.clear();
        all.shrink_to(1 << 14);
    }
}
