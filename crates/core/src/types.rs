//! WIT value types, their textual "type keys" and canonical ABI layout.
//!
//! A [`Ty`] is a self-contained tree: named types (records, variants, enums, flags)
//! carry their definition, so no `Resolve` is needed after the world has been
//! converted (see `component`). Equality of named types is by key.
//!
//! The canonical ABI facts (size/alignment, flattening, discriminant sizes) follow the
//! component model's `CanonicalABI.md`; `component` cross-checks the resulting
//! function signatures against `wit_parser::Resolve::wasm_signature` in its tests.

use std::collections::BTreeMap;
use std::fmt;
use std::rc::Rc;
use wasm_encoder::ValType;

/// Canonical ABI limit of flat parameters before they spill to memory.
pub const MAX_FLAT_PARAMS: usize = 16;
/// Canonical ABI limit of flat results before a return pointer is used.
pub const MAX_FLAT_RESULTS: usize = 1;
/// Flat parameter limit of an async-lowered import (more are passed in memory).
pub const MAX_FLAT_ASYNC_PARAMS: usize = 4;

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Ty {
    Bool,
    S8,
    U8,
    S16,
    U16,
    S32,
    U32,
    S64,
    U64,
    F32,
    F64,
    Char,
    String,
    List(Rc<Ty>),
    Option(Rc<Ty>),
    Result(Option<Rc<Ty>>, Option<Rc<Ty>>),
    Tuple(Vec<Ty>),
    /// `list<T, N>`: exactly `N` elements stored inline (like a tuple of `N` equal types).
    FixedList(Rc<Ty>, u32),
    Named(Rc<Named>),
    /// An `own<R>` handle to a resource (key `<iface>#<name>`). See `ir` for the handle
    /// model.
    Resource(Rc<Resource>),
    /// A `borrow<R>` handle (key `borrow<<iface>#<name>>`). Only allowed as the type of a
    /// function parameter.
    Borrow(Rc<Resource>),
    /// The readable end of a `stream<T>` (`None`: `stream` without payload). Key
    /// `stream<T>` / `stream`. A handle (one `i32`); passing it moves it.
    Stream(Option<Rc<Ty>>),
    /// The readable end of a `future<T>` / `future`.
    Future(Option<Rc<Ty>>),
    /// The writable end of a stream (internal: key `stream-writer<T>` / `stream-writer`,
    /// never part of a WIT signature).
    StreamWriter(Option<Rc<Ty>>),
    /// The writable end of a future (key `future-writer<T>` / `future-writer`).
    FutureWriter(Option<Rc<Ty>>),
}

/// A WIT resource type.
#[derive(Debug, Clone)]
pub struct Resource {
    /// `<iface>#<name>` (the interface that defines the resource).
    pub key: String,
    pub name: String,
    pub docs: String,
    /// Name of the defining interface as the core module names it (`ns:pkg/iface@ver`).
    pub iface: String,
}

impl PartialEq for Resource {
    fn eq(&self, other: &Self) -> bool {
        self.key == other.key
    }
}
impl Eq for Resource {}

/// A named WIT type (`record`, `variant`, `enum`, `flags`).
#[derive(Debug, Clone)]
pub struct Named {
    /// `<iface id>#<name>` or the bare name for world-level types.
    pub key: String,
    pub name: String,
    pub docs: String,
    pub def: TypeDef,
}

impl PartialEq for Named {
    fn eq(&self, other: &Self) -> bool {
        self.key == other.key
    }
}
impl Eq for Named {}

#[derive(Debug, Clone)]
pub enum TypeDef {
    Record(Vec<(String, Ty)>),
    Variant(Vec<(String, Option<Ty>)>),
    Enum(Vec<String>),
    /// At most 32 flags (more are rejected during conversion).
    Flags(Vec<String>),
}

/// Memory layout of a variant-like type.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct VariantLayout {
    pub disc_size: u32,
    pub payload_offset: u32,
    pub size: u32,
    pub align: u32,
}

/// Memory layout of a record-like type.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct RecordLayout {
    pub offsets: Vec<u32>,
    pub size: u32,
    pub align: u32,
}

pub fn align_to(x: u32, align: u32) -> u32 {
    x.div_ceil(align) * align
}

/// Layout of a sequence of fields (records, tuples, parameter lists).
pub fn record_layout<'a>(fields: impl IntoIterator<Item = &'a Ty>) -> RecordLayout {
    let (mut size, mut align) = (0, 1);
    let mut offsets = Vec::new();
    for f in fields {
        let (s, a) = f.size_align();
        size = align_to(size, a);
        offsets.push(size);
        size += s;
        align = align.max(a);
    }
    RecordLayout {
        offsets,
        size: align_to(size, align),
        align,
    }
}

fn disc_size(cases: usize) -> u32 {
    match cases {
        0..=0x100 => 1,
        0x101..=0x1_0000 => 2,
        _ => 4,
    }
}

/// `join` of two flat types in a variant's flattened payload.
fn join(a: ValType, b: ValType) -> ValType {
    if a == b {
        a
    } else if matches!(
        (a, b),
        (ValType::I32, ValType::F32) | (ValType::F32, ValType::I32)
    ) {
        ValType::I32
    } else {
        ValType::I64
    }
}

impl Ty {
    pub fn primitive(name: &str) -> Option<Ty> {
        Some(match name {
            "bool" => Ty::Bool,
            "s8" => Ty::S8,
            "u8" => Ty::U8,
            "s16" => Ty::S16,
            "u16" => Ty::U16,
            "s32" => Ty::S32,
            "u32" => Ty::U32,
            "s64" => Ty::S64,
            "u64" => Ty::U64,
            "f32" => Ty::F32,
            "f64" => Ty::F64,
            "char" => Ty::Char,
            "string" => Ty::String,
            _ => return None,
        })
    }

    /// The type key (WIT surface syntax, named types as `<iface>#<name>`).
    pub fn key(&self) -> String {
        self.to_string()
    }

    /// Integers and floats (not `bool`, `char`).
    pub fn is_numeric(&self) -> bool {
        self.is_integer() || self.is_float()
    }

    pub fn is_integer(&self) -> bool {
        matches!(
            self,
            Ty::S8 | Ty::U8 | Ty::S16 | Ty::U16 | Ty::S32 | Ty::U32 | Ty::S64 | Ty::U64
        )
    }

    pub fn is_float(&self) -> bool {
        matches!(self, Ty::F32 | Ty::F64)
    }

    pub fn is_signed(&self) -> bool {
        matches!(self, Ty::S8 | Ty::S16 | Ty::S32 | Ty::S64)
    }

    /// Bit width of an integer type.
    pub fn int_bits(&self) -> u32 {
        match self {
            Ty::S8 | Ty::U8 => 8,
            Ty::S16 | Ty::U16 => 16,
            Ty::S32 | Ty::U32 => 32,
            _ => 64,
        }
    }

    /// An `own` or `borrow` handle.
    pub fn is_handle(&self) -> bool {
        matches!(self, Ty::Resource(_) | Ty::Borrow(_))
    }

    /// A stream or future end (readable or writable).
    pub fn is_async_handle(&self) -> bool {
        matches!(
            self,
            Ty::Stream(_) | Ty::Future(_) | Ty::StreamWriter(_) | Ty::FutureWriter(_)
        )
    }

    /// The readable-end type of a stream/future end (itself for readers).
    pub fn reader(&self) -> Option<Ty> {
        match self {
            Ty::Stream(t) | Ty::StreamWriter(t) => Some(Ty::Stream(t.clone())),
            Ty::Future(t) | Ty::FutureWriter(t) => Some(Ty::Future(t.clone())),
            _ => None,
        }
    }

    /// The payload of a stream/future end (`None` for unit ones and other types).
    pub fn payload(&self) -> Option<&Ty> {
        match self {
            Ty::Stream(t) | Ty::StreamWriter(t) | Ty::Future(t) | Ty::FutureWriter(t) => {
                t.as_deref()
            }
            _ => None,
        }
    }

    /// Whether this is a stream/future type that can occur in WIT (a reader end).
    pub fn is_stream_or_future(&self) -> bool {
        matches!(self, Ty::Stream(_) | Ty::Future(_))
    }

    pub fn is_enum(&self) -> bool {
        matches!(self, Ty::Named(n) if matches!(n.def, TypeDef::Enum(_)))
    }

    pub fn is_flags(&self) -> bool {
        matches!(self, Ty::Named(n) if matches!(n.def, TypeDef::Flags(_)))
    }

    /// Values of this type are a single wasm value (numbers, `bool`, `char`, enums,
    /// flags). All other types are *memory values*: an `i32` address of the value laid
    /// out as the canonical ABI stores it (see `ir`).
    pub fn is_scalar(&self) -> bool {
        match self {
            Ty::String
            | Ty::List(_)
            | Ty::Option(_)
            | Ty::Result(..)
            | Ty::Tuple(_)
            | Ty::FixedList(..) => false,
            Ty::Named(n) => matches!(n.def, TypeDef::Enum(_) | TypeDef::Flags(_)),
            _ => true,
        }
    }

    /// Record fields / tuple elements.
    pub fn fields(&self) -> Option<Vec<Ty>> {
        match self {
            Ty::Tuple(ts) => Some(ts.clone()),
            Ty::FixedList(t, n) => Some(vec![(**t).clone(); *n as usize]),
            Ty::Named(n) => match &n.def {
                TypeDef::Record(fs) => Some(fs.iter().map(|(_, t)| t.clone()).collect()),
                _ => None,
            },
            _ => None,
        }
    }

    pub fn field_names(&self) -> Option<Vec<String>> {
        match self {
            Ty::Named(n) => match &n.def {
                TypeDef::Record(fs) => Some(fs.iter().map(|(n, _)| n.clone()).collect()),
                _ => None,
            },
            _ => None,
        }
    }

    /// Cases (payload types) of a `variant`, `option` or `result`, in discriminant order.
    /// Enums have no payloads and are scalars, so they are not reported here.
    pub fn cases(&self) -> Option<Vec<(String, Option<Ty>)>> {
        match self {
            Ty::Option(t) => Some(vec![
                ("none".into(), None),
                ("some".into(), Some((**t).clone())),
            ]),
            Ty::Result(ok, err) => Some(vec![
                ("ok".into(), ok.as_ref().map(|t| (**t).clone())),
                ("err".into(), err.as_ref().map(|t| (**t).clone())),
            ]),
            Ty::Named(n) => match &n.def {
                TypeDef::Variant(cs) => Some(cs.clone()),
                _ => None,
            },
            _ => None,
        }
    }

    /// Case names of an enum.
    pub fn enum_cases(&self) -> Option<&[String]> {
        match self {
            Ty::Named(n) => match &n.def {
                TypeDef::Enum(cs) => Some(cs),
                _ => None,
            },
            _ => None,
        }
    }

    pub fn flag_names(&self) -> Option<&[String]> {
        match self {
            Ty::Named(n) => match &n.def {
                TypeDef::Flags(fs) => Some(fs),
                _ => None,
            },
            _ => None,
        }
    }

    /// Size and alignment in linear memory.
    pub fn size_align(&self) -> (u32, u32) {
        match self {
            Ty::Bool | Ty::S8 | Ty::U8 => (1, 1),
            Ty::S16 | Ty::U16 => (2, 2),
            Ty::S32 | Ty::U32 | Ty::F32 | Ty::Char | Ty::Resource(_) | Ty::Borrow(_) => (4, 4),
            Ty::Stream(_) | Ty::Future(_) | Ty::StreamWriter(_) | Ty::FutureWriter(_) => (4, 4),
            Ty::S64 | Ty::U64 | Ty::F64 => (8, 8),
            Ty::String | Ty::List(_) => (8, 4),
            Ty::Tuple(_) | Ty::FixedList(..) => {
                let l = record_layout(&self.fields().unwrap());
                (l.size, l.align)
            }
            Ty::Option(_) | Ty::Result(..) => {
                let l = self.variant_layout().unwrap();
                (l.size, l.align)
            }
            Ty::Named(n) => match &n.def {
                TypeDef::Record(_) => {
                    let l = record_layout(&self.fields().unwrap());
                    (l.size, l.align)
                }
                TypeDef::Variant(_) => {
                    let l = self.variant_layout().unwrap();
                    (l.size, l.align)
                }
                TypeDef::Enum(cs) => {
                    let s = disc_size(cs.len());
                    (s, s)
                }
                TypeDef::Flags(fs) => {
                    let s = match fs.len() {
                        0..=8 => 1,
                        9..=16 => 2,
                        _ => 4,
                    };
                    (s, s)
                }
            },
        }
    }

    pub fn record_layout(&self) -> Option<RecordLayout> {
        self.fields().map(|f| record_layout(&f))
    }

    pub fn variant_layout(&self) -> Option<VariantLayout> {
        let cases = self.cases()?;
        let disc = disc_size(cases.len());
        let (mut max_size, mut max_align) = (0, 1);
        for (_, t) in &cases {
            if let Some(t) = t {
                let (s, a) = t.size_align();
                max_size = max_size.max(s);
                max_align = max_align.max(a);
            }
        }
        let payload_offset = align_to(disc, max_align);
        let align = max_align.max(disc);
        Some(VariantLayout {
            disc_size: disc,
            payload_offset,
            size: align_to(payload_offset + max_size, align),
            align,
        })
    }

    /// Discriminant size of an enum or variant-like type.
    pub fn disc_size(&self) -> Option<u32> {
        if let Some(cs) = self.enum_cases() {
            Some(disc_size(cs.len()))
        } else {
            self.variant_layout().map(|l| l.disc_size)
        }
    }

    /// Flattened core wasm types (canonical ABI `flatten_type`).
    pub fn flat(&self) -> Vec<ValType> {
        let mut out = Vec::new();
        self.push_flat(&mut out);
        out
    }

    pub fn push_flat(&self, out: &mut Vec<ValType>) {
        match self {
            Ty::Bool
            | Ty::S8
            | Ty::U8
            | Ty::S16
            | Ty::U16
            | Ty::S32
            | Ty::U32
            | Ty::Char
            | Ty::Resource(_)
            | Ty::Borrow(_)
            | Ty::Stream(_)
            | Ty::Future(_)
            | Ty::StreamWriter(_)
            | Ty::FutureWriter(_) => out.push(ValType::I32),
            Ty::S64 | Ty::U64 => out.push(ValType::I64),
            Ty::F32 => out.push(ValType::F32),
            Ty::F64 => out.push(ValType::F64),
            Ty::String | Ty::List(_) => out.extend([ValType::I32, ValType::I32]),
            Ty::Tuple(ts) => ts.iter().for_each(|t| t.push_flat(out)),
            Ty::FixedList(t, n) => (0..*n).for_each(|_| t.push_flat(out)),
            Ty::Option(_) | Ty::Result(..) => out.extend(self.variant_flat().unwrap()),
            Ty::Named(n) => match &n.def {
                TypeDef::Record(fs) => fs.iter().for_each(|(_, t)| t.push_flat(out)),
                TypeDef::Variant(_) => out.extend(self.variant_flat().unwrap()),
                TypeDef::Enum(_) | TypeDef::Flags(_) => out.push(ValType::I32),
            },
        }
    }

    /// Discriminant followed by the joined payload types of a variant-like type.
    pub fn variant_flat(&self) -> Option<Vec<ValType>> {
        let cases = self.cases()?;
        let mut joined: Vec<ValType> = Vec::new();
        for (_, t) in &cases {
            let Some(t) = t else { continue };
            for (i, v) in t.flat().into_iter().enumerate() {
                match joined.get_mut(i) {
                    Some(j) => *j = join(*j, v),
                    None => joined.push(v),
                }
            }
        }
        let mut out = vec![ValType::I32];
        out.extend(joined);
        Some(out)
    }

    /// Calls `f` on this type and on every type nested in it (not following the
    /// definitions of named types' members twice).
    pub fn walk(&self, f: &mut dyn FnMut(&Ty)) {
        f(self);
        match self {
            Ty::List(t) | Ty::Option(t) | Ty::FixedList(t, _) => t.walk(f),
            Ty::Stream(t) | Ty::Future(t) | Ty::StreamWriter(t) | Ty::FutureWriter(t) => {
                t.iter().for_each(|t| t.walk(f));
            }
            Ty::Result(a, b) => {
                a.iter().chain(b).for_each(|t| t.walk(f));
            }
            Ty::Tuple(ts) => ts.iter().for_each(|t| t.walk(f)),
            Ty::Named(n) => match &n.def {
                TypeDef::Record(fs) => fs.iter().for_each(|(_, t)| t.walk(f)),
                TypeDef::Variant(cs) => cs
                    .iter()
                    .filter_map(|(_, t)| t.as_ref())
                    .for_each(|t| t.walk(f)),
                _ => {}
            },
            _ => {}
        }
    }
}

impl fmt::Display for Ty {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Ty::Bool => f.write_str("bool"),
            Ty::S8 => f.write_str("s8"),
            Ty::U8 => f.write_str("u8"),
            Ty::S16 => f.write_str("s16"),
            Ty::U16 => f.write_str("u16"),
            Ty::S32 => f.write_str("s32"),
            Ty::U32 => f.write_str("u32"),
            Ty::S64 => f.write_str("s64"),
            Ty::U64 => f.write_str("u64"),
            Ty::F32 => f.write_str("f32"),
            Ty::F64 => f.write_str("f64"),
            Ty::Char => f.write_str("char"),
            Ty::String => f.write_str("string"),
            Ty::List(t) => write!(f, "list<{t}>"),
            Ty::FixedList(t, n) => write!(f, "list<{t}, {n}>"),
            Ty::Stream(None) => f.write_str("stream"),
            Ty::Stream(Some(t)) => write!(f, "stream<{t}>"),
            Ty::Future(None) => f.write_str("future"),
            Ty::Future(Some(t)) => write!(f, "future<{t}>"),
            Ty::StreamWriter(None) => f.write_str("stream-writer"),
            Ty::StreamWriter(Some(t)) => write!(f, "stream-writer<{t}>"),
            Ty::FutureWriter(None) => f.write_str("future-writer"),
            Ty::FutureWriter(Some(t)) => write!(f, "future-writer<{t}>"),
            Ty::Option(t) => write!(f, "option<{t}>"),
            Ty::Result(None, None) => f.write_str("result"),
            Ty::Result(Some(t), None) => write!(f, "result<{t}>"),
            Ty::Result(None, Some(e)) => write!(f, "result<_, {e}>"),
            Ty::Result(Some(t), Some(e)) => write!(f, "result<{t}, {e}>"),
            Ty::Tuple(ts) => {
                f.write_str("tuple<")?;
                for (i, t) in ts.iter().enumerate() {
                    if i > 0 {
                        f.write_str(", ")?;
                    }
                    write!(f, "{t}")?;
                }
                f.write_str(">")
            }
            Ty::Named(n) => f.write_str(&n.key),
            Ty::Resource(r) => f.write_str(&r.key),
            Ty::Borrow(r) => write!(f, "borrow<{}>", r.key),
        }
    }
}

/// The named types of a world, by key. Parses type keys.
#[derive(Debug, Clone, Default)]
pub struct TypeTable {
    pub named: BTreeMap<String, Rc<Named>>,
    pub resources: BTreeMap<String, Rc<Resource>>,
    /// Canonical built-ins of the stream and future types the world's functions mention,
    /// by reader type key (`stream<u32>`, `future`). Only these can be used in blocks.
    pub anchors: BTreeMap<String, Anchor>,
}

/// Core wasm import names of the canonical built-ins for one `stream<T>` / `future<T>`
/// type. `wit-component` ties them to a *function whose signature mentions the type*:
/// `[stream-new-<index>]<function>`, where `<index>` is the position of the type in the
/// function's depth-first list of stream and future types, imported from the function's
/// module (`$root` or the interface name, prefixed `[export]` for exported functions).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Anchor {
    pub module: String,
    pub exported: bool,
    pub new: String,
    /// Async-lowered (`[async-lower]...`): returns `BLOCKED` instead of blocking.
    pub read: String,
    pub write: String,
    pub drop_readable: String,
    pub drop_writable: String,
    /// Synchronous cancel (returns when the cancelled operation ended).
    pub cancel_read: String,
}

impl TypeTable {
    /// Parses a type key. Named types must be in the table.
    pub fn parse(&self, text: &str) -> Result<Ty, String> {
        let mut p = Parser {
            table: self,
            s: text,
            pos: 0,
        };
        let ty = p.ty()?;
        p.ws();
        if p.pos != text.len() {
            return Err(format!("unexpected '{}' in type '{text}'", &text[p.pos..]));
        }
        // `borrow<R>` is only allowed as a whole type (a parameter), not nested.
        let mut nested = false;
        if !matches!(ty, Ty::Borrow(_)) {
            ty.walk(&mut |t| nested |= matches!(t, Ty::Borrow(_)));
        }
        if nested {
            return Err(format!(
                "'{text}': borrow handles cannot be nested in other types"
            ));
        }
        Ok(ty)
    }
}

struct Parser<'a> {
    table: &'a TypeTable,
    s: &'a str,
    pos: usize,
}

impl Parser<'_> {
    fn ws(&mut self) {
        self.pos += self.s[self.pos..].len() - self.s[self.pos..].trim_start().len();
    }

    fn peek(&mut self) -> Option<char> {
        self.ws();
        self.s[self.pos..].chars().next()
    }

    fn eat(&mut self, c: char) -> Result<(), String> {
        if self.peek() == Some(c) {
            self.pos += c.len_utf8();
            Ok(())
        } else {
            Err(format!("expected '{c}' in type '{}'", self.s))
        }
    }

    fn word(&mut self) -> &str {
        self.ws();
        let rest = &self.s[self.pos..];
        let end = rest
            .find(|c: char| matches!(c, '<' | '>' | ',') || c.is_whitespace())
            .unwrap_or(rest.len());
        self.pos += end;
        &rest[..end]
    }

    /// `_` or a type (inside `result<..>`).
    fn opt_ty(&mut self) -> Result<Option<Rc<Ty>>, String> {
        if self.peek() == Some('_') {
            self.pos += 1;
            Ok(None)
        } else {
            Ok(Some(Rc::new(self.ty()?)))
        }
    }

    fn ty(&mut self) -> Result<Ty, String> {
        let w = self.word().to_owned();
        if let Some(p) = Ty::primitive(&w) {
            return Ok(p);
        }
        match w.as_str() {
            "list" | "option" => {
                self.eat('<')?;
                let t = Rc::new(self.ty()?);
                if w == "list" && self.peek() == Some(',') {
                    self.pos += 1;
                    let n = self.word().to_owned();
                    let n: u32 = n
                        .parse()
                        .ok()
                        .filter(|n| *n > 0)
                        .ok_or_else(|| format!("invalid length '{n}' in type '{}'", self.s))?;
                    self.eat('>')?;
                    return Ok(Ty::FixedList(t, n));
                }
                self.eat('>')?;
                Ok(if w == "list" {
                    Ty::List(t)
                } else {
                    Ty::Option(t)
                })
            }
            "stream" | "future" | "stream-writer" | "future-writer" => {
                let payload = if self.peek() == Some('<') {
                    self.eat('<')?;
                    let t = Rc::new(self.ty()?);
                    self.eat('>')?;
                    Some(t)
                } else {
                    None
                };
                Ok(match w.as_str() {
                    "stream" => Ty::Stream(payload),
                    "future" => Ty::Future(payload),
                    "stream-writer" => Ty::StreamWriter(payload),
                    _ => Ty::FutureWriter(payload),
                })
            }
            "borrow" => {
                self.eat('<')?;
                let key = self.word().to_owned();
                self.eat('>')?;
                self.table
                    .resources
                    .get(&key)
                    .map(|r| Ty::Borrow(r.clone()))
                    .ok_or_else(|| format!("unknown resource '{key}'"))
            }
            "tuple" => {
                self.eat('<')?;
                let mut ts = vec![self.ty()?];
                while self.peek() == Some(',') {
                    self.pos += 1;
                    ts.push(self.ty()?);
                }
                self.eat('>')?;
                Ok(Ty::Tuple(ts))
            }
            "result" => {
                if self.peek() != Some('<') {
                    return Ok(Ty::Result(None, None));
                }
                self.eat('<')?;
                let ok = self.opt_ty()?;
                let err = if self.peek() == Some(',') {
                    self.pos += 1;
                    self.opt_ty()?
                } else {
                    None
                };
                self.eat('>')?;
                Ok(Ty::Result(ok, err))
            }
            "" => Err(format!("expected a type in '{}'", self.s)),
            _ => self
                .table
                .named
                .get(&w)
                .map(|n| Ty::Named(n.clone()))
                .or_else(|| {
                    self.table
                        .resources
                        .get(&w)
                        .map(|r| Ty::Resource(r.clone()))
                })
                .ok_or_else(|| format!("unknown type '{w}'")),
        }
    }
}

/// The core wasm signature of a function under the canonical ABI.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct CoreSig {
    pub params: Vec<ValType>,
    pub results: Vec<ValType>,
    /// The parameters did not fit [`MAX_FLAT_PARAMS`]: a single pointer to them (laid out
    /// like a record) is passed instead.
    pub indirect_params: bool,
    /// The result does not fit [`MAX_FLAT_RESULTS`]: imports get a trailing return
    /// pointer parameter, exports return a pointer to the result.
    pub retptr: bool,
}

/// Computes the canonical ABI lowering of a function type for a guest *import* (`import`)
/// or *export`.
pub fn canon_sig(params: &[Ty], result: Option<&Ty>, import: bool) -> CoreSig {
    let mut flat: Vec<ValType> = Vec::new();
    params.iter().for_each(|t| t.push_flat(&mut flat));
    let indirect_params = flat.len() > MAX_FLAT_PARAMS;
    if indirect_params {
        flat = vec![ValType::I32];
    }
    let rflat = result.map(Ty::flat).unwrap_or_default();
    let retptr = rflat.len() > MAX_FLAT_RESULTS;
    let results = if !retptr {
        rflat
    } else if import {
        flat.push(ValType::I32);
        Vec::new()
    } else {
        vec![ValType::I32]
    };
    CoreSig {
        params: flat,
        results,
        indirect_params,
        retptr,
    }
}

/// The core signature of an *async-lowered* import (`[async-lower]<name>`): up to
/// [`MAX_FLAT_ASYNC_PARAMS`] flat parameters (else one pointer), a result pointer if the
/// function has a result, and a status `i32` as the only result.
pub fn async_lower_sig(params: &[Ty], result: Option<&Ty>) -> CoreSig {
    let mut flat: Vec<ValType> = Vec::new();
    params.iter().for_each(|t| t.push_flat(&mut flat));
    let indirect_params = flat.len() > MAX_FLAT_ASYNC_PARAMS;
    if indirect_params {
        flat = vec![ValType::I32];
    }
    let retptr = result.is_some();
    if retptr {
        flat.push(ValType::I32);
    }
    CoreSig {
        params: flat,
        results: vec![ValType::I32],
        indirect_params,
        retptr,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn table() -> TypeTable {
        let point = Rc::new(Named {
            key: "dep:m/o@1.0.0#point".into(),
            name: "point".into(),
            docs: String::new(),
            def: TypeDef::Record(vec![("x".into(), Ty::S32), ("y".into(), Ty::S8)]),
        });
        TypeTable {
            named: [(point.key.clone(), point)].into(),
            ..TypeTable::default()
        }
    }

    #[test]
    fn keys_round_trip() {
        let t = table();
        for k in [
            "s8",
            "list<string>",
            "option<list<dep:m/o@1.0.0#point>>",
            "result",
            "result<u8>",
            "result<_, string>",
            "result<s32, string>",
            "tuple<s32, tuple<char, bool>>",
            "dep:m/o@1.0.0#point",
        ] {
            assert_eq!(t.parse(k).unwrap().key(), k);
        }
        assert_eq!(t.parse(" tuple<u8,u8> ").unwrap().key(), "tuple<u8, u8>");
        assert!(t.parse("nope").is_err());
        assert!(t.parse("list<s32").is_err());
        assert!(t.parse("s32 s32").is_err());
    }

    #[test]
    fn resource_keys() {
        let r = Rc::new(Resource {
            key: "dep:m/o@1.0.0#acc".into(),
            name: "acc".into(),
            docs: String::new(),
            iface: "dep:m/o@1.0.0".into(),
        });
        let mut t = table();
        t.resources.insert(r.key.clone(), r);
        for k in [
            "dep:m/o@1.0.0#acc",
            "borrow<dep:m/o@1.0.0#acc>",
            "list<dep:m/o@1.0.0#acc>",
            "option<dep:m/o@1.0.0#acc>",
        ] {
            assert_eq!(t.parse(k).unwrap().key(), k);
        }
        assert_eq!(
            t.parse("borrow<dep:m/o@1.0.0#acc>").unwrap().flat(),
            vec![ValType::I32]
        );
        assert_eq!(t.parse("dep:m/o@1.0.0#acc").unwrap().size_align(), (4, 4));
        // borrows only as a whole type, only of known resources
        assert!(t.parse("list<borrow<dep:m/o@1.0.0#acc>>").is_err());
        assert!(t.parse("borrow<s32>").is_err());
        assert!(t.parse("borrow<nope>").is_err());
    }

    #[test]
    fn layout() {
        let t = table();
        let p = t.parse("dep:m/o@1.0.0#point").unwrap();
        assert_eq!(p.size_align(), (8, 4));
        assert_eq!(p.flat(), vec![ValType::I32, ValType::I32]);
        let o = t.parse("option<f64>").unwrap();
        assert_eq!(o.size_align(), (16, 8));
        assert_eq!(o.flat(), vec![ValType::I32, ValType::F64]);
        let r = t.parse("result<s32, f32>").unwrap();
        assert_eq!(r.variant_flat().unwrap(), vec![ValType::I32, ValType::I32]);
        let r = t.parse("result<s64, f32>").unwrap();
        assert_eq!(r.variant_flat().unwrap(), vec![ValType::I32, ValType::I64]);
    }
}
