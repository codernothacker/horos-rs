//! Structured reports (PS3.3 C.17.3) as lines to read.
//!
//! Nobody has checked these files. The tree is walked without recursion, and depth, lines and
//! letters have a limit. What is beyond it is missing at the end, and [`Report::cut`] says so.

use dicom_core::Tag;

use crate::DicomFile;
use crate::attrs::{Attr, Obj, items, text};

const VALUE_TYPE: Attr = Attr(Tag(0x0040, 0xA040), "ValueType");
const RELATION: Attr = Attr(Tag(0x0040, 0xA010), "RelationshipType");
const NAME: Attr = Attr(Tag(0x0040, 0xA043), "ConceptNameCodeSequence");
const CONTENT: Attr = Attr(Tag(0x0040, 0xA730), "ContentSequence");
const TEXT_VALUE: Attr = Attr(Tag(0x0040, 0xA160), "TextValue");
const CODE: Attr = Attr(Tag(0x0040, 0xA168), "ConceptCodeSequence");
const DATE_TIME: Attr = Attr(Tag(0x0040, 0xA120), "DateTime");
const DATE: Attr = Attr(Tag(0x0040, 0xA121), "Date");
const TIME: Attr = Attr(Tag(0x0040, 0xA122), "Time");
const PERSON: Attr = Attr(Tag(0x0040, 0xA123), "PersonName");
const UID: Attr = Attr(Tag(0x0040, 0xA124), "UID");
const MEASURED: Attr = Attr(Tag(0x0040, 0xA300), "MeasuredValueSequence");
const NUMBER: Attr = Attr(Tag(0x0040, 0xA30A), "NumericValue");
const UNITS: Attr = Attr(Tag(0x0040, 0x08EA), "MeasurementUnitsCodeSequence");
const QUALIFIER: Attr = Attr(Tag(0x0040, 0xA301), "NumericValueQualifierCodeSequence");
const REFERENCED: Attr = Attr(Tag(0x0008, 0x1199), "ReferencedSOPSequence");
const REFERENCED_CLASS: Attr = Attr(Tag(0x0008, 0x1150), "ReferencedSOPClassUID");
const REFERENCED_IMAGE: Attr = Attr(Tag(0x0008, 0x1155), "ReferencedSOPInstanceUID");
const REFERENCED_FRAMES: Attr = Attr(Tag(0x0008, 0x1160), "ReferencedFrameNumber");
const REFERENCED_ITEM: Attr = Attr(Tag(0x0040, 0xDB73), "ReferencedContentItemIdentifier");
const GRAPHIC_TYPE: Attr = Attr(Tag(0x0070, 0x0023), "GraphicType");
const RANGE_TYPE: Attr = Attr(Tag(0x0040, 0xA130), "TemporalRangeType");
const COMPLETION: Attr = Attr(Tag(0x0040, 0xA491), "CompletionFlag");
const VERIFICATION: Attr = Attr(Tag(0x0040, 0xA493), "VerificationFlag");
const PRELIMINARY: Attr = Attr(Tag(0x0040, 0xA496), "PreliminaryFlag");
const OBSERVERS: Attr = Attr(Tag(0x0040, 0xA073), "VerifyingObserverSequence");
const OBSERVER: Attr = Attr(Tag(0x0040, 0xA075), "VerifyingObserverName");
const VERIFIED_AT: Attr = Attr(Tag(0x0040, 0xA030), "VerificationDateTime");
const CONTENT_DATE: Attr = Attr(Tag(0x0008, 0x0023), "ContentDate");
const CONTENT_TIME: Attr = Attr(Tag(0x0008, 0x0033), "ContentTime");
const PATIENT_NAME: Attr = Attr(Tag(0x0010, 0x0010), "PatientName");
const PATIENT_ID: Attr = Attr(Tag(0x0010, 0x0020), "PatientID");
const BIRTH_DATE: Attr = Attr(Tag(0x0010, 0x0030), "PatientBirthDate");
const STUDY_DATE: Attr = Attr(Tag(0x0008, 0x0020), "StudyDate");
const CODE_VALUE: Attr = Attr(Tag(0x0008, 0x0100), "CodeValue");
const LONG_CODE_VALUE: Attr = Attr(Tag(0x0008, 0x0119), "LongCodeValue");
const URN_CODE_VALUE: Attr = Attr(Tag(0x0008, 0x0120), "URNCodeValue");
const SCHEME: Attr = Attr(Tag(0x0008, 0x0102), "CodingSchemeDesignator");
const MEANING: Attr = Attr(Tag(0x0008, 0x0104), "CodeMeaning");

/// Headings in headings. Reports have fewer than ten.
pub const MOST_DEPTH: usize = 24;
pub const MOST_LINES: usize = 20_000;
/// Bytes of UTF-8 in a whole report.
pub const MOST_TEXT: usize = 4 << 20;
/// Images and frames that a report leads to.
const MOST_LINKS: usize = 20_000;

const KEY_OBJECTS: &str = "1.2.840.10008.5.1.4.1.1.88.59";

/// Storage of all kinds of structured reports, selections of key objects among them.
pub fn is_report(sop_class_uid: &str) -> bool {
    let kind = sop_class_uid.strip_prefix("1.2.840.10008.5.1.4.1.1.88.");
    kind.is_some_and(|k| !k.is_empty())
}

/// An image or another object that a report names. It need not be there.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Link {
    pub sop_class_uid: String,
    pub sop_instance_uid: String,
    /// From 1. All of the image without any.
    pub frames: Vec<u32>,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum LineKind {
    Heading,
    /// Words that somebody has written.
    Text,
    /// A code, a number with its unit, a date or a name.
    Value,
    /// Leads to [`Line::links`].
    Link,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Line {
    /// 0 for what is directly below the title.
    pub depth: usize,
    pub kind: LineKind,
    /// What it is about, by the meaning of its code.
    pub name: String,
    pub value: String,
    pub links: Vec<Link>,
}

/// Whose document it is, as its own file says it. For reading, each part can be empty.
#[derive(Clone, Default, PartialEq, Eq)]
pub struct Whose {
    pub name: String,
    pub id: String,
    pub birth_date: String,
    pub study_date: String,
}

/// Prints no names.
impl std::fmt::Debug for Whose {
    fn fmt(&self, f: &mut std::fmt::Formatter) -> std::fmt::Result {
        f.write_str("Whose")
    }
}

impl Whose {
    pub fn read(file: &DicomFile) -> Self {
        let root = file.data_set();
        let of = |a: Attr| text(root, a).unwrap_or_default();
        let short = |value: String| -> String {
            let one = |c| if c == '\n' { ' ' } else { c };
            clean_letters(&value).map(one).take(200).collect()
        };
        Self {
            name: short(person(&of(PATIENT_NAME))),
            id: short(of(PATIENT_ID)),
            birth_date: short(date(&of(BIRTH_DATE))),
            study_date: short(date(&of(STUDY_DATE))),
        }
    }

    /// Name, ID and birth date. `None` without name and ID: a birth date alone names nobody.
    pub fn person(&self) -> Option<String> {
        let nobody = self.name.is_empty() && self.id.is_empty();
        let born = match self.birth_date.as_str() {
            "" => String::new(),
            day => format!("born {day}"),
        };
        let name = match self.name.as_str() {
            "" => "No name",
            name => name,
        };
        let parts = [name, &self.id, &born];
        let parts = parts.into_iter().filter(|p| !p.is_empty());
        (!nobody).then(|| parts.collect::<Vec<_>>().join(", "))
    }
}

/// Said where the name is left out.
pub const HIDDEN: &str = "The name is hidden. Names inside the document are not.";
/// Said where there is none.
pub const NOBODY: &str = "The file names no patient";

#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct Report {
    pub whose: Whose,
    pub title: String,
    /// Why it may still change or be wrong: nobody has verified it, or it is not complete.
    pub open: Vec<String>,
    /// What else the file says about its state, in words.
    pub state: Vec<String>,
    pub lines: Vec<Line>,
    /// The limit that was reached. The rest is not in the lines.
    pub cut: Option<&'static str>,
}

/// Room for what is still taken over from the file.
struct Room {
    text: usize,
    links: usize,
    cut: Option<&'static str>,
}

impl Room {
    fn take(&mut self, words: &str) -> String {
        let mut clean = String::new();
        for c in clean_letters(words) {
            if clean.len() + c.len_utf8() > self.text {
                self.cut = Some("too much text");
                break;
            }
            clean.push(c);
        }
        self.text -= clean.len();
        clean
    }
}

/// Without letters that do something instead of being read, such as writing backwards.
fn clean_letters(words: &str) -> impl Iterator<Item = char> + '_ {
    let mut before = ' ';
    words.trim().chars().filter_map(move |c| {
        let last = std::mem::replace(&mut before, c);
        match c {
            '\n' if last == '\r' => None,
            '\r' | '\n' => Some('\n'),
            '\t' => Some(' '),
            '\u{200e}' | '\u{200f}' | '\u{202a}'..='\u{202e}' | '\u{2066}'..='\u{2069}' => None,
            c if c.is_control() => None,
            c => Some(c),
        }
    })
}

/// The meaning of a code, or the code itself where it says none.
fn code(obj: &Obj, a: Attr) -> Option<String> {
    let code = items(obj, a).first()?;
    text(code, MEANING).or_else(|| {
        let value = text(code, CODE_VALUE)
            .or_else(|| text(code, LONG_CODE_VALUE))
            .or_else(|| text(code, URN_CODE_VALUE))?;
        Some(match text(code, SCHEME) {
            Some(scheme) => format!("{value} ({scheme})"),
            None => value,
        })
    })
}

fn date(value: &str) -> String {
    match value.as_bytes() {
        [_, _, _, _, _, _, _, _] if value.bytes().all(|b| b.is_ascii_digit()) => {
            format!("{}-{}-{}", &value[..4], &value[4..6], &value[6..])
        }
        _ => value.to_owned(),
    }
}

/// Without parts of a second.
fn time(value: &str) -> String {
    let whole = value.split('.').next().unwrap_or(value);
    let digits = whole.bytes().all(|b| b.is_ascii_digit());
    match whole.len() {
        4 if digits => format!("{}:{}", &whole[..2], &whole[2..]),
        6 if digits => format!("{}:{}:{}", &whole[..2], &whole[2..4], &whole[4..]),
        _ => value.to_owned(),
    }
}

fn date_time(value: &str) -> String {
    if !value.is_ascii() {
        return value.to_owned();
    }
    let (value, zone) = match value.rfind(['+', '-']) {
        Some(at) if at >= 8 => value.split_at(at),
        _ => (value, ""),
    };
    let text = match value.split_at_checked(8) {
        Some((day, "")) => date(day),
        Some((day, hour)) => format!("{} {}", date(day), time(hour)),
        None => value.to_owned(),
    };
    match zone {
        "" => text,
        zone => format!("{text} {zone}"),
    }
}

fn person(value: &str) -> String {
    let name = value.split('=').find(|v| !v.trim().is_empty());
    let name = name.unwrap_or_default();
    let parts = name.split('^').map(str::trim).filter(|p| !p.is_empty());
    let parts: Vec<_> = parts.collect();
    match parts[..] {
        [family, ref given @ ..] if !given.is_empty() => format!("{family}, {}", given.join(" ")),
        _ => name.trim().to_owned(),
    }
}

/// "CIRCLE" as "Circle".
fn word(value: &str) -> String {
    let lower = value.to_lowercase();
    let mut letters = lower.chars();
    letters.next().map_or(String::new(), |first| {
        first.to_uppercase().chain(letters).collect()
    })
}

impl Report {
    /// `None` when the file is no structured report.
    pub fn read(file: &DicomFile) -> Option<Self> {
        let root = file.data_set();
        let container = text(root, VALUE_TYPE).as_deref() == Some("CONTAINER");
        let class = file.metadata().sop_class_uid.as_deref();
        if !container && !class.is_some_and(is_report) {
            return None;
        }
        let mut room = Room {
            text: MOST_TEXT,
            links: MOST_LINKS,
            cut: None,
        };
        let (open, state) = state(root, class);
        let mut report = Self {
            whose: Whose::read(file),
            title: room.take(&code(root, NAME).unwrap_or_else(|| "Structured Report".into())),
            open,
            state: state.iter().map(|s| room.take(s)).collect(),
            ..Self::default()
        };
        // What is left of each level.
        let mut levels = vec![items(root, CONTENT).iter()];
        while let Some(level) = levels.last_mut() {
            let Some(item) = level.next() else {
                levels.pop();
                continue;
            };
            if report.lines.len() == MOST_LINES {
                room.cut = Some("too many lines");
            }
            if room.cut.is_some() {
                break;
            }
            let depth = levels.len() - 1;
            report.lines.push(line(item, depth, &mut room));
            let below = items(item, CONTENT);
            if !below.is_empty() {
                if levels.len() == MOST_DEPTH {
                    room.cut = Some("too many headings inside each other");
                    break;
                }
                levels.push(below.iter());
            }
        }
        report.cut = room.cut;
        Some(report)
    }

    /// All of it, with two spaces for each level. It begins with whose it is, or says why not.
    pub fn text(&self, hide_name: bool) -> String {
        let whose = match self.whose.person() {
            Some(_) if hide_name => HIDDEN.to_owned(),
            Some(person) => format!("Patient: {person}"),
            None => format!("{NOBODY}."),
        };
        let mut all = format!("{whose}\n");
        if !self.whose.study_date.is_empty() {
            all += &format!("Study of {}\n", self.whose.study_date);
        }
        all += &format!("\n{}\n", self.title);
        for state in self.open.iter().chain(&self.state) {
            all += &format!("{state}\n");
        }
        all.push('\n');
        for line in &self.lines {
            let space = "  ".repeat(line.depth);
            let text = line.text();
            for part in text.split('\n') {
                all += &format!("{space}{part}\n");
            }
        }
        if let Some(why) = self.cut {
            all += &format!("\nThe rest of the document is left out: {why}.\n");
        }
        all
    }
}

impl Line {
    pub fn text(&self) -> String {
        match (self.name.as_str(), self.value.as_str()) {
            (name, "") => name.into(),
            ("", value) => value.into(),
            (name, value) => format!("{name}: {value}"),
        }
    }
}

/// What is not finished, and who stands for it.
fn state(root: &Obj, class: Option<&str>) -> (Vec<String>, Vec<String>) {
    let (mut open, mut all) = (Vec::new(), Vec::new());
    let is = |a: Attr, value: &str| text(root, a).as_deref() == Some(value);
    if is(COMPLETION, "PARTIAL") {
        open.push("Not complete".into());
    }
    if is(PRELIMINARY, "PRELIMINARY") {
        open.push("Preliminary".into());
    }
    if is(VERIFICATION, "UNVERIFIED") {
        open.push("Not verified".into());
    } else if !is(VERIFICATION, "VERIFIED") {
        // A selection of images is never verified.
        if class != Some(KEY_OBJECTS) {
            open.push("The file does not say whether it is verified".into());
        }
    } else {
        let observers = items(root, OBSERVERS).iter().take(20);
        let of = |o: &Obj| {
            let name = text(o, OBSERVER).map_or(String::new(), |n| person(&n));
            let at = text(o, VERIFIED_AT).map_or(String::new(), |t| date_time(&t));
            match (name.as_str(), at.as_str()) {
                ("", "") => "Verified".to_owned(),
                (name, "") => format!("Verified by {name}"),
                ("", at) => format!("Verified on {at}"),
                (name, at) => format!("Verified by {name} on {at}"),
            }
        };
        let before = all.len();
        all.extend(observers.map(of));
        if all.len() == before {
            all.push("Verified".into());
        }
    }
    if let Some(day) = text(root, CONTENT_DATE) {
        let at = text(root, CONTENT_TIME).map_or(String::new(), |t| format!(" {}", time(&t)));
        all.push(format!("Written on {}{at}", date(&day)));
    }
    (open, all)
}

fn line(item: &Obj, depth: usize, room: &mut Room) -> Line {
    let kind = text(item, VALUE_TYPE).unwrap_or_default();
    let name = code(item, NAME).unwrap_or_default();
    let of = |a: Attr| text(item, a).unwrap_or_default();
    let mut links = Vec::new();
    let (what, value) = match kind.as_str() {
        "CONTAINER" => (LineKind::Heading, String::new()),
        "TEXT" => (LineKind::Text, of(TEXT_VALUE)),
        "CODE" => (LineKind::Value, code(item, CODE).unwrap_or_default()),
        "NUM" => (LineKind::Value, number(item)),
        "DATETIME" => (LineKind::Value, date_time(&of(DATE_TIME))),
        "DATE" => (LineKind::Value, date(&of(DATE))),
        "TIME" => (LineKind::Value, time(&of(TIME))),
        "PNAME" => (LineKind::Value, person(&of(PERSON))),
        "UIDREF" => (LineKind::Value, of(UID)),
        "IMAGE" | "COMPOSITE" | "WAVEFORM" => {
            links = links_of(item, room);
            let what = match kind.as_str() {
                "IMAGE" => "Image",
                "WAVEFORM" => "Waveform",
                _ => "Object",
            };
            (LineKind::Link, what.to_owned())
        }
        "SCOORD" | "SCOORD3D" => (LineKind::Value, word(&of(GRAPHIC_TYPE))),
        "TCOORD" => (LineKind::Value, word(&of(RANGE_TYPE))),
        // Points to another item, and has no value.
        _ if item.get(REFERENCED_ITEM.0).is_some() => {
            let place = item
                .get(REFERENCED_ITEM.0)
                .and_then(|e| e.to_multi_int::<u32>().ok());
            let place = place.unwrap_or_default();
            let place: Vec<_> = place.iter().take(32).map(u32::to_string).collect();
            let relation = word(&of(RELATION));
            (
                LineKind::Value,
                format!("{relation} item {}", place.join(".")),
            )
        }
        other => (LineKind::Value, format!("Content of the kind {other}")),
    };
    Line {
        depth,
        kind: what,
        name: room.take(&name),
        value: room.take(&value),
        links,
    }
}

/// As it is written in the file, with its unit.
fn number(item: &Obj) -> String {
    let measured = items(item, MEASURED).first();
    let value = measured.and_then(|m| text(m, NUMBER));
    let unit = measured.and_then(|m| {
        let code = items(m, UNITS).first()?;
        let none = text(code, CODE_VALUE).as_deref() == Some("1")
            && text(code, SCHEME).as_deref() == Some("UCUM");
        if none {
            None
        } else {
            crate::document::code(m, UNITS)
        }
    });
    let mut all = match (value, unit) {
        (Some(value), Some(unit)) => format!("{value} {unit}"),
        (Some(value), None) => value,
        (None, _) => String::new(),
    };
    if let Some(why) = code(item, QUALIFIER) {
        all = match all.as_str() {
            "" => why,
            value => format!("{value} ({why})"),
        };
    }
    if all.is_empty() {
        all = "no value".into();
    }
    all
}

fn links_of(item: &Obj, room: &mut Room) -> Vec<Link> {
    let mut all = Vec::new();
    for object in items(item, REFERENCED) {
        let Some(instance) = text(object, REFERENCED_IMAGE) else {
            continue;
        };
        if room.links == 0 {
            room.cut = Some("too many references");
            break;
        }
        room.links -= 1;
        let frames = object.get(REFERENCED_FRAMES.0);
        let frames = frames.and_then(|e| e.to_multi_int::<u32>().ok());
        let mut frames = frames.unwrap_or_default();
        frames.truncate(room.links.min(1000));
        room.links -= frames.len();
        let mut class = text(object, REFERENCED_CLASS).unwrap_or_default();
        let mut instance = instance;
        // No UID is longer.
        class.truncate(class.floor_char_boundary(64));
        instance.truncate(instance.floor_char_boundary(64));
        all.push(Link {
            sop_class_uid: class,
            sop_instance_uid: instance,
            frames,
        });
    }
    all
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn values_in_words() {
        assert_eq!(date("20260915"), "2026-09-15");
        assert_eq!(date("2026"), "2026");
        assert_eq!(date("2026.09."), "2026.09.");
        assert_eq!(time("101500.123"), "10:15:00");
        assert_eq!(time("1015"), "10:15");
        assert_eq!(
            date_time("20260915101500.5+0100"),
            "2026-09-15 10:15:00 +0100"
        );
        assert_eq!(date_time("20260915"), "2026-09-15");
        assert_eq!(date_time("202609"), "202609");
        assert_eq!(
            date_time("\u{e4}\u{e4}\u{e4}\u{e4}\u{e4}"),
            "\u{e4}\u{e4}\u{e4}\u{e4}\u{e4}"
        );
        assert_eq!(person("Example^Erika^M=\u{5c71}"), "Example, Erika M");
        assert_eq!(person("=\u{5c71}^\u{592a}"), "\u{5c71}, \u{592a}");
        assert_eq!(word("POLYLINE"), "Polyline");
        assert_eq!(word(""), "");
    }

    #[test]
    fn letters_that_do_something_are_left_out() {
        let clean = |t| clean_letters(t).collect::<String>();
        assert_eq!(clean("a\r\nb\rc\nd\te"), "a\nb\nc\nd e");
        assert_eq!(clean("x\u{202e}gpj.\u{7}\0y"), "xgpj.y");
        assert_eq!(clean("  \u{f6}\u{5c71}  "), "\u{f6}\u{5c71}");
    }
}
