//! Reader for the archives of Apple's `NSArchiver` ("typedstream", version 4).
//!
//! The input is untrusted. Every step either consumes input or spends from
//! [`Limits::max_nodes`]; nesting is limited, nothing is allocated from a length
//! that has not been checked against the remaining input, and byte strings are
//! borrowed from the input. Malformed data gives an [`Error`], never a panic.
//!
//! # Format
//! There is no official description; this follows what `NSArchiver` writes.
//! - Header: byte 4, the length-prefixed signature `streamtyped` (little-endian) or
//!   `typedstream` (big-endian, PowerPC Macs), and the system version.
//! - Then groups: an Objective-C type encoding (a shared string) and one value per
//!   type in it.
//! - Integers are one signed byte, or a tag: `81` + 2 bytes, `82` + 4, `87` + 8.
//!   Reals are `83` + raw IEEE, or an integer when the value is a whole number.
//! - `84` announces something new, `85` is nil, `86` ends an object. Any other
//!   integer *n* refers back to number `n + 110`. Strings have one numbering;
//!   objects, classes and C strings share another.

use std::fmt;

const TAG_INT16: i8 = -127;
const TAG_INT32: i8 = -126;
const TAG_REAL: i8 = -125;
const TAG_NEW: i8 = -124;
const TAG_NIL: i8 = -123;
const TAG_END: i8 = -122;
const TAG_INT64: i8 = -121;
/// Smallest one-byte value that is not a tag; also reference number 0.
const FIRST_REFERENCE: i64 = -110;

/// Type encodings are re-read each time they are used, so they must stay short.
const MAX_ENCODING_LEN: usize = 256;
const MAX_TYPE_DEPTH: u32 = 8;
const MAX_OBJECT_DEPTH: u32 = 32;
const MAX_CLASS_CHAIN: usize = 32;

#[derive(Clone, Copy, Debug)]
pub struct Limits {
    pub max_input: usize,
    /// Objects, classes, strings and values together. Each needs up to about 200
    /// bytes of memory; a point of a polygon takes 5.
    pub max_nodes: usize,
}

impl Default for Limits {
    fn default() -> Self {
        Limits {
            max_input: 256 << 20,
            max_nodes: 2_000_000,
        }
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Error {
    /// Not a typedstream (a keyed archive or property list, for example).
    BadSignature,
    UnexpectedEnd,
    /// Structure not allowed by the format, at this byte offset.
    Malformed(usize),
    /// A type encoding this reader does not know, at this byte offset.
    UnsupportedType(usize),
    LimitExceeded,
}

impl fmt::Display for Error {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Error::BadSignature => f.write_str("not an NSArchiver typedstream"),
            Error::UnexpectedEnd => f.write_str("the archive is cut short"),
            Error::Malformed(at) => write!(f, "malformed archive at byte {at}"),
            Error::UnsupportedType(at) => write!(f, "unsupported type encoding at byte {at}"),
            Error::LimitExceeded => f.write_str("the archive exceeds the size limits"),
        }
    }
}

impl std::error::Error for Error {}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct ObjectId(usize);
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct ClassId(usize);

#[derive(Clone, Debug, PartialEq)]
pub enum Value<'a> {
    Nil,
    /// Any integer or BOOL. Unsigned 64-bit values are reinterpreted as signed.
    Int(i64),
    Real(f64),
    /// C string, selector, NSString contents or byte array.
    Bytes(&'a [u8]),
    Object(ObjectId),
    Class(ClassId),
    /// Fields of a struct, or elements of an array that is not a byte array.
    List(Vec<Value<'a>>),
}

#[derive(Debug)]
struct Class<'a> {
    name: &'a [u8],
    version: i64,
    superclass: Option<ClassId>,
}

#[derive(Debug)]
struct Object<'a> {
    class: Option<ClassId>,
    values: Vec<Value<'a>>,
}

/// Entry of the numbering shared by objects, classes and C strings.
#[derive(Clone, Copy)]
enum Shared<'a> {
    Object(ObjectId),
    Class(ClassId),
    CString(&'a [u8]),
}

/// A parsed archive. Objects may refer to each other in cycles.
#[derive(Debug)]
pub struct Archive<'a> {
    classes: Vec<Class<'a>>,
    objects: Vec<Object<'a>>,
    roots: Vec<Value<'a>>,
}

impl<'a> Archive<'a> {
    pub fn parse(input: &'a [u8]) -> Result<Self, Error> {
        Self::parse_with_limits(input, Limits::default())
    }

    /// Zero bytes after the last group are allowed: DICOM pads values to even length.
    pub fn parse_with_limits(input: &'a [u8], limits: Limits) -> Result<Self, Error> {
        let body = input.get(13..).ok_or(Error::BadSignature)?;
        let big_endian = match input.get(..13) {
            Some(b"\x04\x0bstreamtyped") => false,
            Some(b"\x04\x0btypedstream") => true,
            _ => return Err(Error::BadSignature),
        };
        if input.len() > limits.max_input {
            return Err(Error::LimitExceeded);
        }
        let mut reader = Reader {
            input,
            pos: input.len() - body.len(),
            big_endian,
            nodes_left: limits.max_nodes,
            strings: Vec::new(),
            shared: Vec::new(),
            archive: Archive {
                classes: Vec::new(),
                objects: Vec::new(),
                roots: Vec::new(),
            },
        };
        reader.integer()?; // system version
        let mut roots = Vec::new();
        let end = input.iter().rposition(|&b| b != 0).map_or(0, |i| i + 1);
        while reader.pos < end {
            reader.group(&mut roots, 0)?;
        }
        reader.archive.roots = roots;
        Ok(reader.archive)
    }

    pub fn roots(&self) -> &[Value<'a>] {
        &self.roots
    }

    /// Values of an object in the order they were encoded.
    pub fn values(&self, id: ObjectId) -> &[Value<'a>] {
        self.objects.get(id.0).map_or(&[], |o| &o.values)
    }

    /// Whether the object's class or one of its superclasses has this name.
    pub fn is_kind_of(&self, id: ObjectId, name: &str) -> bool {
        self.class_chain(id).any(|c| c.name == name.as_bytes())
    }

    /// Version of the named class in the object's class chain.
    pub fn class_version(&self, id: ObjectId, name: &str) -> Option<i64> {
        self.class_chain(id)
            .find(|c| c.name == name.as_bytes())
            .map(|c| c.version)
    }

    fn class_chain(&self, id: ObjectId) -> impl Iterator<Item = &Class<'a>> {
        let first = self.objects.get(id.0).and_then(|o| o.class);
        let get = |id: ClassId| self.classes.get(id.0);
        std::iter::successors(first.and_then(get), move |c| c.superclass.and_then(get))
            .take(MAX_CLASS_CHAIN)
    }
}

struct Reader<'a> {
    input: &'a [u8],
    pos: usize,
    big_endian: bool,
    nodes_left: usize,
    strings: Vec<&'a [u8]>,
    shared: Vec<Shared<'a>>,
    archive: Archive<'a>,
}

impl<'a> Reader<'a> {
    fn malformed<T>(&self) -> Result<T, Error> {
        Err(Error::Malformed(self.pos))
    }

    fn spend_node(&mut self) -> Result<(), Error> {
        self.nodes_left = self.nodes_left.checked_sub(1).ok_or(Error::LimitExceeded)?;
        Ok(())
    }

    fn take(&mut self, len: usize) -> Result<&'a [u8], Error> {
        let end = self.pos.checked_add(len).ok_or(Error::UnexpectedEnd)?;
        let bytes = self.input.get(self.pos..end).ok_or(Error::UnexpectedEnd)?;
        self.pos = end;
        Ok(bytes)
    }

    fn array<const N: usize>(&mut self) -> Result<[u8; N], Error> {
        let mut out = [0; N];
        out.copy_from_slice(self.take(N)?);
        if self.big_endian {
            out.reverse(); // now little-endian
        }
        Ok(out)
    }

    fn peek(&self) -> Result<i8, Error> {
        self.input
            .get(self.pos)
            .map(|b| *b as i8)
            .ok_or(Error::UnexpectedEnd)
    }

    fn skip_if(&mut self, tag: i8) -> Result<bool, Error> {
        let found = self.peek()? == tag;
        self.pos += usize::from(found);
        Ok(found)
    }

    fn integer(&mut self) -> Result<i64, Error> {
        let [head] = self.array::<1>()?;
        match head as i8 {
            TAG_INT16 => Ok(i16::from_le_bytes(self.array()?).into()),
            TAG_INT32 => Ok(i32::from_le_bytes(self.array()?).into()),
            TAG_INT64 => Ok(i64::from_le_bytes(self.array()?)),
            v if i64::from(v) < FIRST_REFERENCE => self.malformed(),
            v => Ok(v.into()),
        }
    }

    fn length(&mut self) -> Result<usize, Error> {
        usize::try_from(self.integer()?).or_else(|_| self.malformed())
    }

    fn reference(&mut self) -> Result<usize, Error> {
        let n = self.integer()?.checked_sub(FIRST_REFERENCE);
        n.and_then(|n| usize::try_from(n).ok())
            .map_or_else(|| self.malformed(), Ok)
    }

    fn unshared_string(&mut self) -> Result<Option<&'a [u8]>, Error> {
        if self.skip_if(TAG_NIL)? {
            return Ok(None);
        }
        let len = self.length()?;
        self.take(len).map(Some)
    }

    fn shared_string(&mut self) -> Result<Option<&'a [u8]>, Error> {
        if self.skip_if(TAG_NIL)? {
            return Ok(None);
        }
        if self.skip_if(TAG_NEW)? {
            self.spend_node()?;
            let string = self.unshared_string()?.unwrap_or_default();
            self.strings.push(string);
            return Ok(Some(string));
        }
        let n = self.reference()?;
        self.strings
            .get(n)
            .copied()
            .map_or_else(|| self.malformed(), |s| Ok(Some(s)))
    }

    fn c_string(&mut self) -> Result<Option<&'a [u8]>, Error> {
        if self.skip_if(TAG_NIL)? {
            return Ok(None);
        }
        if self.skip_if(TAG_NEW)? {
            let string = self.shared_string()?.unwrap_or_default();
            self.shared.push(Shared::CString(string));
            return Ok(Some(string));
        }
        let n = self.reference()?;
        match self.shared.get(n) {
            Some(Shared::CString(s)) => Ok(Some(s)),
            _ => self.malformed(),
        }
    }

    fn class(&mut self) -> Result<Option<ClassId>, Error> {
        // Superclasses follow their subclass, so this is a loop and not recursion.
        let mut first = None;
        let mut previous: Option<ClassId> = None;
        loop {
            let (id, is_last) = if self.skip_if(TAG_NIL)? {
                (None, true)
            } else if self.skip_if(TAG_NEW)? {
                self.spend_node()?;
                let Some(name) = self.shared_string()? else {
                    return self.malformed();
                };
                let version = self.integer()?;
                let id = ClassId(self.archive.classes.len());
                self.archive.classes.push(Class {
                    name,
                    version,
                    superclass: None,
                });
                self.shared.push(Shared::Class(id));
                (Some(id), false)
            } else {
                let n = self.reference()?;
                match self.shared.get(n) {
                    Some(Shared::Class(id)) => (Some(*id), true),
                    _ => return self.malformed(),
                }
            };
            if let Some(class) = previous.and_then(|p| self.archive.classes.get_mut(p.0)) {
                class.superclass = id;
            } else {
                first = id;
            }
            if is_last {
                return Ok(first);
            }
            previous = id;
        }
    }

    fn object(&mut self, depth: u32) -> Result<Value<'a>, Error> {
        if self.skip_if(TAG_NIL)? {
            return Ok(Value::Nil);
        }
        if !self.skip_if(TAG_NEW)? {
            let n = self.reference()?;
            return match self.shared.get(n) {
                Some(Shared::Object(id)) => Ok(Value::Object(*id)),
                Some(Shared::Class(id)) => Ok(Value::Class(*id)),
                _ => self.malformed(),
            };
        }
        if depth >= MAX_OBJECT_DEPTH {
            return Err(Error::LimitExceeded);
        }
        self.spend_node()?;
        // Numbered before its contents, which may refer back to it.
        let id = ObjectId(self.archive.objects.len());
        self.archive.objects.push(Object {
            class: None,
            values: Vec::new(),
        });
        self.shared.push(Shared::Object(id));
        let class = self.class()?;
        let mut values = Vec::new();
        while !self.skip_if(TAG_END)? {
            self.group(&mut values, depth + 1)?;
        }
        values.shrink_to_fit();
        self.archive.objects[id.0] = Object { class, values };
        Ok(Value::Object(id))
    }

    /// One type encoding and its values.
    fn group(&mut self, out: &mut Vec<Value<'a>>, depth: u32) -> Result<(), Error> {
        let Some(encoding) = self.shared_string()?.filter(|e| !e.is_empty()) else {
            return self.malformed();
        };
        if encoding.len() > MAX_ENCODING_LEN {
            return Err(Error::LimitExceeded);
        }
        let mut types = encoding;
        while !types.is_empty() {
            let value = self.value(&mut types, depth, 0)?;
            out.push(value);
        }
        Ok(())
    }

    /// Reads the value for the first type in `types` and moves past that type.
    fn value(
        &mut self,
        types: &mut &'a [u8],
        depth: u32,
        type_depth: u32,
    ) -> Result<Value<'a>, Error> {
        if type_depth > MAX_TYPE_DEPTH {
            return Err(Error::LimitExceeded);
        }
        self.spend_node()?;
        let unsupported = Err(Error::UnsupportedType(self.pos));
        let Some((&code, rest)) = types.split_first() else {
            return unsupported;
        };
        *types = rest;
        let bytes = |v: Option<&'a [u8]>| v.map_or(Value::Nil, Value::Bytes);
        Ok(match code {
            b'c' | b'C' | b'B' | b's' | b'S' | b'i' | b'I' | b'l' | b'L' | b'q' | b'Q' => {
                Value::Int(self.integer()?)
            }
            b'f' if self.skip_if(TAG_REAL)? => {
                Value::Real(f32::from_le_bytes(self.array()?).into())
            }
            b'd' if self.skip_if(TAG_REAL)? => Value::Real(f64::from_le_bytes(self.array()?)),
            b'f' | b'd' => Value::Real(self.integer()? as f64),
            b'@' => self.object(depth)?,
            b'#' => self.class()?.map_or(Value::Nil, Value::Class),
            b'*' => bytes(self.c_string()?),
            b'%' | b':' => bytes(self.shared_string()?),
            b'+' => bytes(self.unshared_string()?),
            b'[' => {
                let digits = types.iter().take_while(|b| b.is_ascii_digit()).count();
                let (number, element) = types.split_at(digits);
                let count = std::str::from_utf8(number)
                    .ok()
                    .and_then(|n| n.parse::<usize>().ok());
                let (Some(count), Some(end)) = (count, type_end(element, b'[', b']')) else {
                    return unsupported;
                };
                *types = &element[end + 1..];
                let element = &element[..end];
                if matches!(element, b"c" | b"C") {
                    return self.take(count).map(Value::Bytes);
                }
                let mut list = Vec::new();
                for _ in 0..count {
                    let mut one = element;
                    list.push(self.value(&mut one, depth, type_depth + 1)?);
                    if !one.is_empty() {
                        return unsupported;
                    }
                }
                Value::List(list)
            }
            b'{' => {
                let Some(end) = type_end(types, b'{', b'}') else {
                    return unsupported;
                };
                let inner = &types[..end];
                *types = &types[end + 1..];
                let Some(name) = inner.iter().position(|&b| b == b'=') else {
                    return unsupported;
                };
                let mut fields = &inner[name + 1..];
                let mut list = Vec::new();
                while !fields.is_empty() {
                    list.push(self.value(&mut fields, depth, type_depth + 1)?);
                }
                Value::List(list)
            }
            _ => return unsupported,
        })
    }
}

/// Index of the bracket that closes the one just before `types`.
fn type_end(types: &[u8], open: u8, close: u8) -> Option<usize> {
    let mut depth = 0usize;
    types.iter().position(|&b| {
        if b == close && depth == 0 {
            return true;
        }
        depth = depth + usize::from(b == open) - usize::from(b == close);
        false
    })
}
