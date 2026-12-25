//! Writer for the archives that [`crate::typedstream`] reads. It writes only what an archive of
//! ROIs needs, and for that the same bytes as Apple's `NSArchiver` (see `tests/written.rs`).

use std::collections::HashMap;
use std::collections::hash_map::Entry;

/// Reference number 0.
const FIRST_REFERENCE: i32 = -110;
const NEW: u8 = 0x84;
const NIL: u8 = 0x85;
const END: u8 = 0x86;
const REAL: u8 = 0x83;

/// Name and version, then those of the superclass, and so on.
pub(crate) type Class = &'static [(&'static str, i32)];

const ARRAY: Class = &[("NSArray", 0), ("NSObject", 0)];
const MUTABLE_ARRAY: Class = &[("NSMutableArray", 0), ("NSArray", 0), ("NSObject", 0)];
const STRING: Class = &[("NSString", 1), ("NSObject", 0)];
const NUMBER: Class = &[("NSNumber", 0), ("NSValue", 0), ("NSObject", 0)];
const DATA: Class = &[("NSData", 0), ("NSObject", 0)];

/// The type that a number says it has.
#[derive(Clone, Copy, Debug, PartialEq)]
pub(crate) enum Number {
    Float(f32),
    Double(f64),
    Int(i32),
    Bool(bool),
}

impl Number {
    fn encoding(self) -> &'static str {
        match self {
            Number::Float(_) => "f",
            Number::Double(_) => "d",
            Number::Int(_) => "i",
            Number::Bool(_) => "c",
        }
    }

    /// For those that the system keeps only once.
    fn whole(self) -> Option<i32> {
        match self {
            Number::Float(v) if is_whole(v.into()) => Some(v as i32),
            Number::Double(v) if is_whole(v) => Some(v as i32),
            Number::Int(v) => Some(v),
            Number::Bool(v) => Some(v.into()),
            _ => None,
        }
    }
}

/// Written as an integer. Not -0, which would lose its sign.
fn is_whole(v: f64) -> bool {
    v.fract() == 0.0 && v.abs() < f64::from(1 << 24) && !(v == 0.0 && v.is_sign_negative())
}

pub(crate) struct Writer {
    out: Vec<u8>,
    /// Type encodings and names, in their own numbering.
    strings: HashMap<String, i32>,
    /// Objects, classes and C strings have another numbering. This is how many there are.
    shared: i32,
    classes: HashMap<&'static str, i32>,
    c_strings: HashMap<&'static str, i32>,
    /// By type and value.
    numbers: HashMap<(&'static str, i32), i32>,
}

impl Writer {
    pub fn new() -> Self {
        let mut out = b"\x04\x0bstreamtyped".to_vec();
        out.extend([0x81, 0xe8, 0x03]);
        Writer {
            out,
            strings: HashMap::new(),
            shared: 0,
            classes: HashMap::new(),
            c_strings: HashMap::new(),
            numbers: HashMap::new(),
        }
    }

    pub fn finish(self) -> Vec<u8> {
        self.out
    }

    /// Bytes until now.
    pub fn len(&self) -> usize {
        self.out.len()
    }

    /// An object of its own group, as `encodeObject:` does it.
    pub fn object(&mut self, class: Class, values: impl FnOnce(&mut Self)) {
        self.type_of("@");
        self.new_object(class, values);
    }

    pub fn nil(&mut self) {
        self.type_of("@");
        self.out.push(NIL);
    }

    pub fn array<T>(&mut self, items: &[T], each: impl FnMut(&mut Self, &T)) {
        self.items(ARRAY, items, each);
    }

    pub fn mutable_array<T>(&mut self, items: &[T], each: impl FnMut(&mut Self, &T)) {
        self.items(MUTABLE_ARRAY, items, each);
    }

    fn items<T>(&mut self, class: Class, items: &[T], mut each: impl FnMut(&mut Self, &T)) {
        self.object(class, |w| {
            w.count(items.len());
            for item in items {
                each(w, item);
            }
        });
    }

    fn count(&mut self, n: usize) {
        self.type_of("i");
        self.integer(n.try_into().unwrap_or(i32::MAX));
    }

    pub fn string(&mut self, text: &str) {
        self.object(STRING, |w| {
            w.type_of("+");
            w.bytes(text.as_bytes());
        });
    }

    pub fn data(&mut self, bytes: &[u8]) {
        self.object(DATA, |w| {
            w.count(bytes.len());
            w.type_of(&format!("[{}c]", bytes.len()));
            w.out.extend_from_slice(bytes);
        });
    }

    pub fn number(&mut self, n: Number) {
        self.type_of("@");
        if let Some(value) = n.whole() {
            match self.numbers.entry((n.encoding(), value)) {
                Entry::Occupied(at) => {
                    let at = *at.get();
                    self.reference(at);
                    return;
                }
                Entry::Vacant(place) => place.insert(self.shared),
            };
        }
        self.new_object(NUMBER, |w| {
            w.type_of("*");
            w.c_string(n.encoding());
            w.type_of(n.encoding());
            match (n, n.whole()) {
                (_, Some(whole)) => w.integer(whole),
                (Number::Double(v), None) => {
                    w.out.push(REAL);
                    w.out.extend(v.to_le_bytes());
                }
                (Number::Float(v), None) => {
                    w.out.push(REAL);
                    w.out.extend(v.to_le_bytes());
                }
                _ => {}
            }
        });
    }

    fn new_object(&mut self, class: Class, values: impl FnOnce(&mut Self)) {
        self.out.push(NEW);
        self.shared += 1;
        self.class(class);
        values(self);
        self.out.push(END);
    }

    fn class(&mut self, chain: Class) {
        for (name, version) in chain {
            if let Some(&at) = self.classes.get(name) {
                self.reference(at);
                return;
            }
            self.out.push(NEW);
            self.type_of(name);
            self.integer(*version);
            self.classes.insert(name, self.shared);
            self.shared += 1;
        }
        self.out.push(NIL);
    }

    fn c_string(&mut self, text: &'static str) {
        if let Some(&at) = self.c_strings.get(text) {
            self.reference(at);
            return;
        }
        self.out.push(NEW);
        self.c_strings.insert(text, self.shared);
        self.shared += 1;
        self.type_of(text);
    }

    /// A type encoding or a name.
    fn type_of(&mut self, text: &str) {
        if let Some(&at) = self.strings.get(text) {
            self.reference(at);
            return;
        }
        let at = self.strings.len() as i32;
        self.strings.insert(text.to_owned(), at);
        self.out.push(NEW);
        self.bytes(text.as_bytes());
    }

    fn bytes(&mut self, bytes: &[u8]) {
        self.integer(bytes.len().try_into().unwrap_or(i32::MAX));
        self.out.extend_from_slice(bytes);
    }

    fn reference(&mut self, number: i32) {
        self.integer(number + FIRST_REFERENCE);
    }

    fn integer(&mut self, v: i32) {
        // Smaller ones are tags.
        if (FIRST_REFERENCE..=127).contains(&v) {
            self.out.push(v as i8 as u8);
        } else if let Ok(v) = i16::try_from(v) {
            self.out.push(0x81);
            self.out.extend(v.to_le_bytes());
        } else {
            self.out.push(0x82);
            self.out.extend(v.to_le_bytes());
        }
    }
}
