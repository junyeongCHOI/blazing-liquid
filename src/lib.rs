//! A Liquid template engine built around 16-byte `Copy` values, one bump arena per render and
//! variables resolved to slots at parse time.
//!
//! ```
//! use blazing_liquid::{Arena, Options, Template};
//! let t = Template::parse("Hello {{ name | upcase }}!").unwrap();
//! let arena = Arena::new();
//! let data = arena.json(r#"{"name": "world"}"#).unwrap();
//! assert_eq!(t.render(&arena, data, &Options::default()).unwrap(), "Hello WORLD!");
//! ```
#![cfg_attr(not(any(test, feature = "std")), no_std)]
extern crate alloc;

mod date;
#[cfg(feature = "ffi")]
pub mod ffi;
mod filters;
mod json;
mod marks;
#[cfg(any(all(feature = "ffi", target_arch = "wasm32"), feature = "node", feature = "python"))]
mod memo;
#[cfg(feature = "node")]
mod node;
mod num;
mod parse;
#[cfg(feature = "python")]
mod python;
mod render;
#[cfg(feature = "runtime")]
mod runtime;
mod value;
mod variables;

use alloc::boxed::Box;
use alloc::string::String;
use alloc::vec::Vec;
use core::sync::atomic::{AtomicU32, Ordering::Relaxed};
pub use parse::Template;
pub use value::{Arena, Host, Object, Slice, Str, Value};

/// A syntax or render error. `Display` gives Liquid's canonical message.
#[derive(Debug, Clone, Default)]
pub struct Error {
    pub syntax: bool,
    pub message: String,
    /// 1-based; 0 when unknown.
    pub line: u32,
    /// Partial the error came from; empty for the main template.
    pub template: String,
    /// Offending markup, ready to append to the message.
    pub(crate) context: String,
    /// Resource limit reached: aborts the template instead of the current tag.
    pub(crate) fatal: bool,
}
impl Error {
    pub fn new(message: &str) -> Self {
        Error { message: message.into(), ..Self::default() }
    }
    /// Message without the `Liquid error (line n):` prefix.
    pub fn detail(&self) -> String {
        cat(&[&self.message, if self.context.is_empty() { "" } else { " " }, &self.context])
    }
    pub fn full(&self) -> String {
        let mut line = Vec::new();
        num::write_int(self.line as i64, &mut line);
        let line = core::str::from_utf8(&line).unwrap_or("");
        let kind = if self.syntax { "Liquid syntax error" } else { "Liquid error" };
        let gap = if self.template.is_empty() { "" } else { " " };
        let at = cat(&[" (", &self.template, gap, "line ", line, ")"]);
        cat(&[kind, if self.line > 0 { &at } else { "" }, ": ", &self.detail()])
    }
}
impl core::fmt::Display for Error {
    fn fmt(&self, f: &mut core::fmt::Formatter<'_>) -> core::fmt::Result {
        f.write_str(&self.full())
    }
}
impl core::error::Error for Error {}
pub(crate) type Res<T> = Result<T, Box<Error>>;
pub(crate) fn fail<T>(message: &str) -> Res<T> {
    Err(Box::new(Error::new(message)))
}
pub(crate) fn cat(parts: &[&str]) -> String {
    parts.concat()
}

/// Compiled partials for `{% render %}` and `{% include %}`. Names ignore ASCII case and an
/// optional `.liquid` extension.
#[derive(Default)]
pub struct Partials(Vec<(Box<str>, Result<Template, Error>)>);
impl Partials {
    pub const fn new() -> Self {
        Partials(Vec::new())
    }
    /// Compiles `source` as `name`, replacing an earlier partial of that name. A syntax error is
    /// returned, and is also reported by templates that render the partial.
    pub fn insert(&mut self, name: &str, source: &str) -> Result<(), Error> {
        let t = Template::parse(source);
        let result = t.as_ref().map(|_| ()).map_err(|e| Error { template: name.into(), ..e.clone() });
        match self.find(name) {
            Ok(i) => self.0[i].1 = t,
            Err(i) => self.0.insert(i, (name.into(), t)),
        }
        result
    }
    fn find(&self, name: &str) -> Result<usize, usize> {
        fn key(s: &str) -> impl Iterator<Item = u8> {
            let n = s.len().saturating_sub(7);
            let ext = s.as_bytes()[n..].eq_ignore_ascii_case(b".liquid");
            s.as_bytes()[..if ext { n } else { s.len() }].iter().map(u8::to_ascii_lowercase)
        }
        self.0.binary_search_by(|p| key(&p.0).cmp(key(name)))
    }
    pub(crate) fn get(&self, name: &str, hint: &AtomicU32) -> Option<&Result<Template, Error>> {
        if let Some(p) = self.0.get(hint.load(Relaxed) as usize)
            && value::same(&p.0, name)
        {
            return Some(&p.1);
        }
        let i = self.find(name).ok()?;
        hint.store(i as u32, Relaxed);
        Some(&self.0[i].1)
    }
}

/// Render settings. All fields are optional; start from `Options::default()`.
#[derive(Clone, Copy)]
pub struct Options<'p> {
    pub partials: Option<&'p Partials>,
    /// Stop at the first error instead of writing it into the output.
    pub strict_errors: bool,
    /// Current time in Unix seconds, for `'now' | date`.
    pub now: i64,
    /// Local time zone as seconds east of UTC.
    pub utc_offset: i64,
    pub limits: Limits,
}
impl Default for Options<'_> {
    fn default() -> Self {
        Options { partials: None, strict_errors: false, now: 0, utc_offset: 0, limits: Limits::NONE }
    }
}

/// Resource limits. All but `filter_score` count like those of Shopify/liquid.
#[repr(C)]
#[derive(Clone, Copy, PartialEq)]
pub struct Limits {
    pub render_length: u64,
    pub render_score: u64,
    pub assign_score: u64,
    pub cumulative_render_score: u64,
    pub cumulative_assign_score: u64,
    /// What filters may read and return during the whole render: bytes of text and items of arrays.
    pub filter_score: u64,
}
impl Limits {
    pub const NONE: Limits = Limits {
        render_length: u64::MAX,
        render_score: u64::MAX,
        assign_score: u64::MAX,
        cumulative_render_score: u64::MAX,
        cumulative_assign_score: u64::MAX,
        filter_score: u64::MAX,
    };
}

/// Regex `\s`.
#[inline(always)]
pub(crate) fn is_space(c: char) -> bool {
    matches!(c, ' ' | '\t'..='\r')
}
/// What Ruby's `String#strip` removes.
#[inline(always)]
pub(crate) fn is_strippable(c: char) -> bool {
    is_space(c) || c == '\0'
}
