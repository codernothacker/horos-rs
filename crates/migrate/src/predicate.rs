//! The rules of smart albums: texts of `NSPredicate`.
//!
//! A subset of the language is read. What is read can be asked about the studies in the
//! database, and a part of it can be turned into a [`StudyFilter`] with the same meaning.
//! Everything else is refused, never guessed.

use std::collections::BTreeSet;
use std::iter::Peekable;
use std::vec::IntoIter;

use unicode_normalization::UnicodeNormalization;
use unicode_normalization::char::is_combining_mark;
use viewer_library::{DateRange, StudyFilter, StudyStatus};

use crate::source::{HorosTime, Series, Study, StudyText, Tables};

/// Why a smart album did not stay one.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash, thiserror::Error)]
#[non_exhaustive]
pub enum NotExact {
    /// Its content is not known either.
    #[error("the rule uses something that this program does not understand")]
    NotUnderstood,
    #[error("the library compares text in another way")]
    Text,
    /// `date >= today` is one of the library, but not an end that moves, or hours.
    #[error("the library has no such rule for dates relative to now")]
    RelativeDate,
    #[error("the rule compares the time of day, and the library only the date")]
    TimeOfDay,
    #[error("the time zone of the Mac is not known")]
    TimeZone,
    /// The library counts whole days back from now. Horos counts hours, or from midnight.
    #[error("the library has no such rule for when a study was added or opened")]
    AddedOrOpened,
    /// Horos leaves SR, PR, OT, SC and KO out when a study has another modality.
    #[error("Horos and the library list this modality for different studies")]
    Modality,
    #[error("the library has no rule for this combination")]
    Combination,
    /// The last check: both were asked, and gave different studies.
    #[error("the rule would find other studies in the library")]
    OtherResult,
}

const MAX_LENGTH: usize = 1 << 16;
const MAX_DEPTH: u32 = 64;
/// 2001-01-01 in seconds since 1970.
const REFERENCE: i64 = 978_307_200;
const DAY: i64 = 86_400;

#[derive(Clone, Copy, Debug, PartialEq)]
enum Field {
    Text(StudyText),
    Date(DateField),
    State,
    Locked,
    /// Of any series of the study.
    Series(SeriesField),
}

#[derive(Clone, Copy, Debug, PartialEq)]
enum DateField {
    Study,
    Added,
    Opened,
    Birth,
}

#[derive(Clone, Copy, Debug, PartialEq)]
enum SeriesField {
    Name,
    Modality,
    Description,
    Comment,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Op {
    Eq,
    Ne,
    Lt,
    Le,
    Gt,
    Ge,
    Contains,
    Begins,
    Ends,
    Like,
}

#[derive(Clone, Debug, PartialEq)]
enum Value {
    Null,
    Text(String),
    Number(f64),
    /// Seconds before now.
    Ago(i64),
    /// Days before the last midnight.
    DaysAgo(i64),
}

#[derive(Clone, Copy, Debug, Default, PartialEq)]
struct Fold {
    case: bool,
    marks: bool,
}

#[derive(Clone, Debug, PartialEq)]
enum Expr {
    Constant(bool),
    And(Vec<Expr>),
    Or(Vec<Expr>),
    Not(Box<Expr>),
    Compare(Field, Op, Fold, Value),
}

/// A rule that was understood.
#[derive(Clone, Debug, PartialEq)]
pub(crate) struct Rule(Expr);

/// The moment a rule is asked at, in seconds since 2001.
#[derive(Clone, Copy, Debug)]
pub(crate) struct Moment {
    pub now: HorosTime,
    pub last_midnight: HorosTime,
}

// Reading

#[derive(Clone, Debug, PartialEq)]
enum Token {
    /// Also keywords and names with dots.
    Word(String),
    Variable(String),
    Text(String),
    Number(f64),
    Sign(&'static str),
}

fn tokens(text: &str) -> Option<Vec<Token>> {
    const SIGNS: [&str; 21] = [
        "==", "!=", "<>", "<=", ">=", "=<", "=>", "&&", "||", "=", "<", ">", "!", "(", ")", "{",
        "}", ",", "[", "]", "-",
    ];
    let word = |c: char| c.is_alphanumeric() || matches!(c, '_' | '.');
    let mut out = Vec::new();
    let mut rest = text.trim_start();
    while let Some(first) = rest.chars().next() {
        if first == '\'' || first == '"' {
            let mut value = String::new();
            let mut chars = rest[1..].char_indices();
            let end = loop {
                match chars.next()? {
                    (i, c) if c == first => break i + 2,
                    // Other escapes than these mean something else.
                    (_, '\\') => match chars.next()?.1 {
                        c @ ('\\' | '\'' | '"') => value.push(c),
                        _ => return None,
                    },
                    (_, c) => value.push(c),
                }
            };
            out.push(Token::Text(value));
            rest = &rest[end..];
        } else if first.is_ascii_digit() {
            let exponent =
                |i: usize, c: char| matches!(c, '+' | '-') && rest[..i].ends_with(['e', 'E']);
            let end = rest
                .char_indices()
                .find(|(i, c)| !word(*c) && !exponent(*i, *c));
            let end = end.map_or(rest.len(), |(i, _)| i);
            let number: f64 = rest[..end].parse().ok()?;
            out.push(Token::Number(number.is_finite().then_some(number)?));
            rest = &rest[end..];
        } else if word(first) || first == '$' {
            let start = usize::from(first == '$');
            let end = rest[start..].find(|c| !word(c));
            let end = end.map_or(rest.len(), |i| i + start);
            let name = rest[start..end].to_owned();
            out.push(match start {
                0 => Token::Word(name),
                _ => Token::Variable(name),
            });
            rest = &rest[end..];
        } else {
            let sign = SIGNS.into_iter().find(|s| rest.starts_with(s))?;
            out.push(Token::Sign(sign));
            rest = &rest[sign.len()..];
        }
        rest = rest.trim_start();
    }
    Some(out)
}

struct Parser {
    tokens: Peekable<IntoIter<Token>>,
}

impl Parser {
    fn sign(&mut self, sign: &str) -> bool {
        let is = |t: &Token| matches!(t, Token::Sign(s) if *s == sign);
        self.tokens.next_if(is).is_some()
    }

    fn word(&mut self, word: &str) -> bool {
        let is = |t: &Token| matches!(t, Token::Word(w) if w.eq_ignore_ascii_case(word));
        self.tokens.next_if(is).is_some()
    }

    fn or(&mut self, depth: u32) -> Option<Expr> {
        let mut all = vec![self.and(depth)?];
        while self.word("OR") || self.sign("||") {
            all.push(self.and(depth)?);
        }
        Some(match all.len() {
            1 => all.remove(0),
            _ => Expr::Or(all),
        })
    }

    fn and(&mut self, depth: u32) -> Option<Expr> {
        let mut all = vec![self.not(depth)?];
        while self.word("AND") || self.sign("&&") {
            all.push(self.not(depth)?);
        }
        Some(match all.len() {
            1 => all.remove(0),
            _ => Expr::And(all),
        })
    }

    fn not(&mut self, depth: u32) -> Option<Expr> {
        let depth = depth.checked_sub(1)?;
        if self.word("NOT") || self.sign("!") {
            return Some(Expr::Not(Box::new(self.not(depth)?)));
        }
        if self.sign("(") {
            let inner = self.or(depth)?;
            return self.sign(")").then_some(inner);
        }
        for (word, value) in [("TRUEPREDICATE", true), ("FALSEPREDICATE", false)] {
            if self.word(word) {
                return Some(Expr::Constant(value));
            }
        }
        self.comparison()
    }

    fn comparison(&mut self) -> Option<Expr> {
        let any = self.word("ANY") || self.word("SOME");
        let Token::Word(name) = self.tokens.next()? else {
            return None;
        };
        let field = field(&name, any)?;
        if self.word("BETWEEN") {
            let [from, to] = <[Value; 2]>::try_from(self.list()?).ok()?;
            let end = |op, value| comparison(field, op, Fold::default(), value);
            return Some(Expr::And(vec![end(Op::Ge, from)?, end(Op::Le, to)?]));
        }
        if self.word("IN") {
            let one = |v| comparison(field, Op::Eq, Fold::default(), v);
            let all = self.list()?.into_iter().map(one);
            return Some(Expr::Or(all.collect::<Option<_>>()?));
        }
        let op = match self.tokens.next()? {
            Token::Sign("=" | "==") => Op::Eq,
            Token::Sign("!=" | "<>") => Op::Ne,
            Token::Sign("<") => Op::Lt,
            Token::Sign("<=" | "=<") => Op::Le,
            Token::Sign(">") => Op::Gt,
            Token::Sign(">=" | "=>") => Op::Ge,
            Token::Word(w) => match w.to_ascii_uppercase().as_str() {
                "CONTAINS" => Op::Contains,
                "BEGINSWITH" => Op::Begins,
                "ENDSWITH" => Op::Ends,
                "LIKE" => Op::Like,
                _ => return None,
            },
            _ => return None,
        };
        let mut fold = Fold::default();
        if self.sign("[") {
            let Token::Word(flags) = self.tokens.next()? else {
                return None;
            };
            for flag in flags.chars() {
                match flag {
                    'c' | 'C' => fold.case = true,
                    'd' | 'D' => fold.marks = true,
                    _ => return None,
                }
            }
            if !self.sign("]") {
                return None;
            }
        }
        let value = self.value()?;
        comparison(field, op, fold, value)
    }

    fn list(&mut self) -> Option<Vec<Value>> {
        let mut values = Vec::new();
        if !self.sign("{") {
            return None;
        }
        loop {
            values.push(self.value()?);
            if self.sign("}") {
                return Some(values);
            }
            if !self.sign(",") {
                return None;
            }
        }
    }

    fn value(&mut self) -> Option<Value> {
        if self.sign("-") {
            return match self.tokens.next()? {
                Token::Number(n) => Some(Value::Number(-n)),
                _ => None,
            };
        }
        match self.tokens.next()? {
            Token::Text(t) => Some(Value::Text(t)),
            Token::Number(n) => Some(Value::Number(n)),
            Token::Variable(name) => variable(&name),
            Token::Word(w) => match w.to_ascii_uppercase().as_str() {
                "NIL" | "NULL" => Some(Value::Null),
                "TRUE" | "YES" => Some(Value::Number(1.0)),
                "FALSE" | "NO" => Some(Value::Number(0.0)),
                "CAST" => {
                    let ok = self.sign("(");
                    let value = self.value()?;
                    let ok = ok && self.sign(",");
                    let ok = ok && self.tokens.next()? == Token::Text("NSDate".into());
                    let is_time =
                        matches!(value, Value::Number(_) | Value::Ago(_) | Value::DaysAgo(_));
                    (ok && self.sign(")") && is_time).then_some(value)
                }
                _ => None,
            },
            Token::Sign(_) => None,
        }
    }
}

/// `$NSDATE_TODAY`, or `$TODAY` as older versions had it.
fn variable(name: &str) -> Option<Value> {
    let name = name.to_ascii_uppercase();
    Some(match name.strip_prefix("NSDATE_").unwrap_or(&name) {
        "LASTHOUR" => Value::Ago(3600),
        "LAST6HOURS" => Value::Ago(6 * 3600),
        "LAST12HOURS" => Value::Ago(12 * 3600),
        "TODAY" => Value::DaysAgo(0),
        "YESTERDAY" => Value::DaysAgo(1),
        "2DAYS" => Value::DaysAgo(2),
        "WEEK" => Value::DaysAgo(7),
        "MONTH" => Value::DaysAgo(31),
        "2MONTHS" => Value::DaysAgo(62),
        "3MONTHS" => Value::DaysAgo(93),
        "YEAR" => Value::DaysAgo(365),
        _ => return None,
    })
}

fn field(name: &str, any: bool) -> Option<Field> {
    if let Some(name) = name.strip_prefix("series.") {
        // Without ANY it is an error in Horos.
        return any.then_some(Field::Series(match name {
            "name" => SeriesField::Name,
            "modality" => SeriesField::Modality,
            "seriesDescription" => SeriesField::Description,
            "comment" => SeriesField::Comment,
            _ => return None,
        }));
    }
    if any {
        return None;
    }
    let text = StudyText::ALL.into_iter().find(|t| t.key() == name);
    Some(match (text, name) {
        (Some(text), _) => Field::Text(text),
        (_, "date") => Field::Date(DateField::Study),
        (_, "dateAdded") => Field::Date(DateField::Added),
        (_, "dateOpened") => Field::Date(DateField::Opened),
        (_, "dateOfBirth") => Field::Date(DateField::Birth),
        (_, "stateText") => Field::State,
        (_, "lockedStudy") => Field::Locked,
        _ => return None,
    })
}

/// `None` for comparisons whose meaning is not certain, such as the order of texts.
fn comparison(field: Field, op: Op, fold: Fold, value: Value) -> Option<Expr> {
    let ordered = matches!(op, Op::Lt | Op::Le | Op::Gt | Op::Ge);
    let equal = matches!(op, Op::Eq | Op::Ne);
    let value = match (field, value) {
        // SQL knows no "any is not null" that means the same to everyone.
        (Field::Series(_), Value::Null) => return None,
        (_, Value::Null) => {
            return equal.then_some(Expr::Compare(field, op, fold, Value::Null));
        }
        (Field::Text(_) | Field::Series(_), Value::Text(t)) => {
            if ordered || (t.is_empty() && !equal) {
                return None;
            }
            Value::Text(t)
        }
        (Field::Date(_), v @ (Value::Number(_) | Value::Ago(_) | Value::DaysAgo(_))) => {
            (ordered || equal).then_some(v)?
        }
        (Field::State | Field::Locked, Value::Number(n)) => {
            (ordered || equal).then_some(Value::Number(n))?
        }
        _ => return None,
    };
    Some(Expr::Compare(field, op, fold, value))
}

impl Rule {
    pub fn parse(text: &str) -> Result<Self, NotExact> {
        // As in Horos.
        if text.is_empty() {
            return Ok(Self(Expr::Constant(true)));
        }
        let parse = || {
            if text.len() > MAX_LENGTH {
                return None;
            }
            let tokens = tokens(text)?.into_iter().peekable();
            let mut parser = Parser { tokens };
            let expr = parser.or(MAX_DEPTH)?;
            parser.tokens.next().is_none().then_some(Self(expr))
        };
        parse().ok_or(NotExact::NotUnderstood)
    }

    /// Whether Horos would show the study.
    pub fn matches(&self, study: &Study, tables: &Tables, at: Moment) -> bool {
        let series = study.series.iter().map(|s| &tables.series[*s]);
        let series: Vec<&Series> = series.collect();
        eval(&self.0, study, &series, at) == Some(true)
    }
}

// Asking. As in SQL, a comparison with a missing value is neither true nor false. Core Data
// makes an exception: a missing value differs from every other.

fn eval(expr: &Expr, study: &Study, series: &[&Series], at: Moment) -> Option<bool> {
    let each = |all: &[Expr], decisive: bool| {
        let mut unknown = false;
        for e in all {
            match eval(e, study, series, at) {
                Some(v) if v == decisive => return Some(decisive),
                Some(_) => {}
                None => unknown = true,
            }
        }
        (!unknown).then_some(!decisive)
    };
    match expr {
        Expr::Constant(v) => Some(*v),
        Expr::And(all) => each(all, false),
        Expr::Or(all) => each(all, true),
        Expr::Not(e) => eval(e, study, series, at).map(|v| !v),
        Expr::Compare(Field::Series(f), op, fold, value) => {
            let of = |s: &&Series| {
                let text = match f {
                    SeriesField::Name => &s.name,
                    SeriesField::Modality => &s.modality,
                    SeriesField::Description => &s.description,
                    SeriesField::Comment => &s.comment,
                };
                compare_text(text.as_deref(), *op, *fold, value)
            };
            Some(series.iter().any(|s| of(s) == Some(true)))
        }
        Expr::Compare(Field::Text(f), op, fold, value) => {
            compare_text(study.text(*f), *op, *fold, value)
        }
        Expr::Compare(Field::Date(f), op, _, value) => {
            let time = match f {
                DateField::Study => study.date,
                DateField::Added => study.date_added,
                DateField::Opened => study.date_opened,
                DateField::Birth => study.date_of_birth,
            };
            let other = match value {
                Value::Number(n) => Some(*n),
                Value::Ago(s) => Some(at.now - *s as f64),
                Value::DaysAgo(d) => Some(at.last_midnight - (d * DAY) as f64),
                _ => None,
            };
            compare(time, *op, other)
        }
        Expr::Compare(field, op, _, value) => {
            let number = match field {
                Field::State => study.state,
                _ => study.locked,
            };
            let other = match value {
                Value::Number(n) => Some(*n),
                _ => None,
            };
            compare(number.map(|n| n as f64), *op, other)
        }
    }
}

/// `other` is `None` for a comparison with NIL.
fn compare(value: Option<f64>, op: Op, other: Option<f64>) -> Option<bool> {
    let (value, other) = match (value, other) {
        (None, Some(_)) => return (op == Op::Ne).then_some(true),
        (value, None) => return Some(value.is_none() == (op == Op::Eq)),
        (Some(value), Some(other)) => (value, other),
    };
    match op {
        Op::Eq => Some(value == other),
        Op::Ne => Some(value != other),
        Op::Lt => Some(value < other),
        Op::Le => Some(value <= other),
        Op::Gt => Some(value > other),
        Op::Ge => Some(value >= other),
        _ => None,
    }
}

fn folded(text: &str, fold: Fold) -> String {
    let text = text.nfd().filter(|c| !fold.marks || !is_combining_mark(*c));
    match fold.case {
        true => text.flat_map(char::to_lowercase).nfc().collect(),
        false => text.nfc().collect(),
    }
}

fn compare_text(value: Option<&str>, op: Op, fold: Fold, other: &Value) -> Option<bool> {
    let Value::Text(other) = other else {
        return Some(value.is_none() == (op == Op::Eq));
    };
    let Some(value) = value else {
        return (op == Op::Ne).then_some(true);
    };
    let (value, other) = (folded(value, fold), folded(other, fold));
    Some(match op {
        Op::Eq => value == other,
        Op::Ne => value != other,
        Op::Contains => value.contains(&other),
        Op::Begins => value.starts_with(&other),
        Op::Ends => value.ends_with(&other),
        Op::Like => is_like(&value, &other),
        _ => return None,
    })
}

/// `*` stands for any text and `?` for one character.
fn is_like(text: &str, pattern: &str) -> bool {
    let (text, pattern): (Vec<char>, Vec<char>) =
        (text.chars().collect(), pattern.chars().collect());
    let (mut t, mut p) = (0, 0);
    // The last `*`, and the place in the text where what follows it was tried.
    let mut back = None;
    while t < text.len() {
        match pattern.get(p) {
            Some('*') => {
                back = Some((p, t));
                p += 1;
            }
            Some(c) if *c == '?' || *c == text[t] => {
                p += 1;
                t += 1;
            }
            _ => {
                let Some((star, tried)) = back else {
                    return false;
                };
                back = Some((star, tried + 1));
                (p, t) = (star + 1, tried + 1);
            }
        }
    }
    pattern[p..].iter().all(|c| *c == '*')
}

// Turning into a filter

/// What the source tells about the way it has to be read.
#[derive(Clone, Debug, Default)]
pub(crate) struct Context {
    /// Differences between local time on the Mac and UTC, in seconds. With summer time
    /// there are two.
    pub offsets: Vec<i64>,
    /// Modalities of the series in the database.
    pub modalities: BTreeSet<String>,
    /// Rules that count hours back from now are taken over. Not for a database of Horos: its
    /// studies are asked with the dates that Horos has noted, and those are others here.
    pub hours: bool,
}

/// Modalities that DICOM defines (PS3.3 C.7.3.1.1.1) or once did. A rule finds a modality
/// by a part of its name, so `US` also means `IVUS`.
const MODALITIES: &[&str] = &[
    "ANN",
    "AR",
    "AS",
    "ASMT",
    "AU",
    "BDUS",
    "BI",
    "BMD",
    "CD",
    "CF",
    "CFM",
    "CP",
    "CR",
    "CS",
    "CT",
    "CTPROTOCOL",
    "DD",
    "DF",
    "DG",
    "DM",
    "DMS",
    "DOC",
    "DS",
    "DX",
    "EC",
    "ECG",
    "EEG",
    "EMG",
    "EOG",
    "EPS",
    "ES",
    "FA",
    "FID",
    "FS",
    "GM",
    "HC",
    "HD",
    "IO",
    "IOL",
    "IVOCT",
    "IVUS",
    "KER",
    "KO",
    "LEN",
    "LP",
    "LS",
    "M3D",
    "MA",
    "MG",
    "MR",
    "MS",
    "NM",
    "OAM",
    "OCT",
    "OP",
    "OPM",
    "OPR",
    "OPT",
    "OPTBSV",
    "OPTENF",
    "OPV",
    "OSS",
    "OT",
    "PA",
    "PLAN",
    "POS",
    "PR",
    "PT",
    "PX",
    "REG",
    "RESP",
    "RF",
    "RG",
    "RTDOSE",
    "RTIMAGE",
    "RTINTENT",
    "RTPLAN",
    "RTRAD",
    "RTRECORD",
    "RTSEGANN",
    "RTSTRUCT",
    "RWV",
    "SC",
    "SEG",
    "SM",
    "SMR",
    "SR",
    "SRF",
    "ST",
    "STAIN",
    "TEXTUREMAP",
    "TG",
    "TH",
    "US",
    "VA",
    "VF",
    "XA",
    "XAPROTOCOL",
    "XC",
];
/// Horos shows these only for studies without another modality, see
/// `displayedModalitiesForSeries` in `DicomStudy.m`. `RT` is what it shows for `RTSTRUCT`.
const SPECIAL: [&str; 6] = ["SR", "SC", "PR", "OT", "KO", "RT"];

impl Context {
    /// All modalities that a rule with this text finds.
    fn modalities(&self, part: &str, fold: Fold) -> Result<Vec<String>, NotExact> {
        // The library has them in capital letters.
        let plain = part
            .bytes()
            .all(|b| b.is_ascii_uppercase() || b.is_ascii_digit());
        if !(plain || fold.case && part.bytes().all(|b| b.is_ascii_alphanumeric())) {
            return Err(NotExact::Modality);
        }
        let part = part.to_ascii_uppercase();
        if SPECIAL.iter().any(|m| m.contains(&part)) {
            return Err(NotExact::Modality);
        }
        let known = MODALITIES.iter().map(|m| (*m).to_owned());
        let used = self.modalities.iter().map(|m| m.trim().to_uppercase());
        let finds = |m: &String| m.contains(&part) && m != "RTSTRUCT";
        let all: BTreeSet<String> = known.chain(used).filter(finds).collect();
        if all.is_empty() {
            return Err(NotExact::Modality);
        }
        Ok(all.into_iter().collect())
    }

    /// Day since 1970 and second of the day, in the time of the Mac. Only for the first and
    /// the last second of a day; see [`NotExact::TimeOfDay`].
    fn local(&self, time: HorosTime) -> Result<(i64, i64), NotExact> {
        if self.offsets.is_empty() {
            return Err(NotExact::TimeZone);
        }
        if time.fract() != 0.0 || time.abs() > 1e11 {
            return Err(NotExact::TimeOfDay);
        }
        let of = |offset: &i64| {
            let local = time as i64 + REFERENCE + offset;
            (local.div_euclid(DAY), local.rem_euclid(DAY))
        };
        let ends = self.offsets.iter().map(of);
        let ends: BTreeSet<_> = ends.filter(|(_, s)| [0, DAY - 1].contains(s)).collect();
        let mut ends = ends.into_iter();
        match (ends.next(), ends.next()) {
            (Some(one), None) => Ok(one),
            _ => Err(NotExact::TimeOfDay),
        }
    }
}

/// `YYYYMMDD` of a day since 1970, after Howard Hinnant's `civil_from_days`.
pub(crate) fn calendar_date(day: i64) -> Option<String> {
    let z = day + 719_468;
    let era = z.div_euclid(146_097);
    let doe = z.rem_euclid(146_097);
    let yoe = (doe - doe / 1460 + doe / 36_524 - doe / 146_096) / 365;
    let doy = doe - (365 * yoe + yoe / 4 - yoe / 100);
    let mp = (5 * doy + 2) / 153;
    let (d, m) = (
        doy - (153 * mp + 2) / 5 + 1,
        if mp < 10 { mp + 3 } else { mp - 9 },
    );
    let year = yoe + era * 400 + i64::from(m <= 2);
    (1..=9999)
        .contains(&year)
        .then(|| format!("{year:04}{m:02}{d:02}"))
}

/// Days since 1970 of `YYYYMMDD`.
pub(crate) fn day_number(date: &str) -> Option<i64> {
    if date.len() != 8 || !date.bytes().all(|b| b.is_ascii_digit()) {
        return None;
    }
    let part = |r: std::ops::Range<usize>| date[r].parse::<i64>().ok();
    let (y, m, d) = (part(0..4)?, part(4..6)?, part(6..8)?);
    let y = y - i64::from(m <= 2);
    let (era, yoe) = (y.div_euclid(400), y.rem_euclid(400));
    let doy = (153 * (if m > 2 { m - 3 } else { m + 9 }) + 2) / 5 + d - 1;
    let day = era * 146_097 + yoe * 365 + yoe / 4 - yoe / 100 + doy - 719_468;
    // Refuses the 31st of February.
    (calendar_date(day).as_deref() == Some(date)).then_some(day)
}

/// Offset of the Mac, from one study with its date in Horos and in the file.
pub(crate) fn offset(horos: HorosTime, date: &str, time: &str) -> Option<i64> {
    const QUARTER: i64 = 900;
    let digits = time
        .get(..6)
        .filter(|t| t.bytes().all(|b| b.is_ascii_digit()))?;
    let part = |r: std::ops::Range<usize>| digits[r].parse::<i64>().ok();
    let seconds = part(0..2)? * 3600 + part(2..4)? * 60 + part(4..6)?;
    if horos.abs() > 1e11 {
        return None;
    }
    let utc = horos.floor() as i64 + REFERENCE;
    let offset = day_number(date)? * DAY + seconds - utc;
    let valid = offset % QUARTER == 0 && (-12 * 3600..=14 * 3600).contains(&offset);
    valid.then_some(offset)
}

/// Every term of an "and", with those inside it.
fn terms<'a>(expr: &'a Expr, out: &mut Vec<&'a Expr>) {
    match expr {
        Expr::And(all) => all.iter().for_each(|e| terms(e, out)),
        Expr::Constant(true) => {}
        other => out.push(other),
    }
}

/// Every choice of an "or".
fn choices<'a>(expr: &'a Expr, out: &mut Vec<&'a Expr>) {
    match expr {
        Expr::Or(all) => all.iter().for_each(|e| choices(e, out)),
        other => out.push(other),
    }
}

fn is_relative(expr: &Expr) -> bool {
    match expr {
        Expr::Constant(_) => false,
        Expr::And(all) | Expr::Or(all) => all.iter().any(is_relative),
        Expr::Not(one) => is_relative(one),
        Expr::Compare(_, _, _, value) => matches!(value, Value::Ago(_) | Value::DaysAgo(_)),
    }
}

impl Rule {
    /// Whether what it finds changes as time goes by. A list of what it finds now would be
    /// wrong tomorrow.
    pub fn is_relative(&self) -> bool {
        is_relative(&self.0)
    }

    /// A filter with the same meaning. Ask both about the studies all the same, see
    /// [`NotExact::OtherResult`].
    pub fn to_filter(&self, context: &Context) -> Result<StudyFilter, NotExact> {
        let mut filter = StudyFilter::default();
        let mut all = Vec::new();
        terms(&self.0, &mut all);
        // First and last day.
        let (mut from, mut to) = (None::<i64>, None::<i64>);
        let mut since = None::<u32>;
        let (mut not_empty, mut not_nil) = (false, false);
        for term in all {
            let mut any = Vec::new();
            choices(term, &mut any);
            match any[0] {
                Expr::Compare(Field::Text(StudyText::Modality), Op::Contains, ..) => {
                    let mut found = BTreeSet::new();
                    for one in &any {
                        let Expr::Compare(
                            Field::Text(StudyText::Modality),
                            Op::Contains,
                            fold,
                            Value::Text(part),
                        ) = one
                        else {
                            return Err(NotExact::Combination);
                        };
                        found.extend(context.modalities(part, *fold)?);
                    }
                    if !filter.modalities.is_empty() {
                        return Err(NotExact::Combination);
                    }
                    filter.modalities = found.into_iter().collect();
                }
                Expr::Compare(Field::State, Op::Eq, ..) => {
                    if !filter.statuses.is_empty() {
                        return Err(NotExact::Combination);
                    }
                    for one in &any {
                        let Expr::Compare(Field::State, Op::Eq, _, Value::Number(n)) = one else {
                            return Err(NotExact::Combination);
                        };
                        let known = StudyStatus::ALL
                            .into_iter()
                            .find(|s| *s as i64 as f64 == *n);
                        filter.statuses.push(known.ok_or(NotExact::Combination)?);
                    }
                }
                Expr::Constant(false) => return Err(NotExact::Combination),
                Expr::Compare(field, op, fold, value) if any.len() == 1 => match (field, value) {
                    (Field::Date(DateField::Study), Value::Number(time)) => {
                        let (day, second) = context.local(*time)?;
                        let first = second == 0;
                        match (op, first) {
                            (Op::Ge, true) => from = from.max(Some(day)),
                            (Op::Gt, false) => from = from.max(Some(day + 1)),
                            (Op::Lt, true) => to = Some(to.map_or(day - 1, |t| t.min(day - 1))),
                            (Op::Le, false) => to = Some(to.map_or(day, |t| t.min(day))),
                            _ => return Err(NotExact::TimeOfDay),
                        }
                    }
                    (Field::Date(which), Value::Ago(seconds))
                        if context.hours && *op == Op::Ge && seconds % 3600 == 0 =>
                    {
                        let hours = u32::try_from(seconds / 3600);
                        let hours = hours.map_err(|_| NotExact::RelativeDate)?;
                        let slot = match which {
                            DateField::Added => &mut filter.added_within_hours,
                            DateField::Opened => &mut filter.opened_within_hours,
                            DateField::Study if filter.study_date.is_none() => {
                                filter.study_date = Some(DateRange::LastHours(hours));
                                continue;
                            }
                            _ => return Err(NotExact::Combination),
                        };
                        *slot = Some(slot.map_or(hours, |h| h.min(hours)));
                    }
                    (Field::Date(DateField::Added | DateField::Opened), _) => {
                        return Err(NotExact::AddedOrOpened);
                    }
                    // Both count from midnight, and include dates in the future.
                    (Field::Date(DateField::Study), Value::DaysAgo(n)) if *op == Op::Ge => {
                        let n = u32::try_from(*n).map_err(|_| NotExact::RelativeDate)?;
                        since = Some(since.map_or(n, |s| s.min(n)));
                    }
                    (Field::Date(DateField::Study), Value::Ago(_) | Value::DaysAgo(_)) => {
                        return Err(NotExact::RelativeDate);
                    }
                    (Field::Locked, Value::Number(1.0)) if *op == Op::Eq => {
                        filter.locked = Some(true);
                    }
                    (Field::Text(StudyText::Comment), Value::Null) if *op == Op::Ne => {
                        not_nil = true;
                    }
                    (Field::Text(StudyText::Comment), Value::Text(t))
                        if *op == Op::Ne && t.is_empty() && *fold == Fold::default() =>
                    {
                        not_empty = true;
                    }
                    (Field::Text(_) | Field::Series(_), _) => return Err(NotExact::Text),
                    _ => return Err(NotExact::Combination),
                },
                _ => return Err(NotExact::Combination),
            }
        }
        if filter.study_date.is_some() && (since.is_some() || from.is_some() || to.is_some()) {
            return Err(NotExact::Combination);
        }
        if since.is_some() {
            if from.is_some() || to.is_some() {
                return Err(NotExact::Combination);
            }
            filter.study_date = since.map(DateRange::SinceDays);
        }
        if from.is_some() || to.is_some() {
            let date = |day: Option<i64>| {
                let date = day.map(|d| calendar_date(d).ok_or(NotExact::Combination));
                date.transpose()
            };
            filter.study_date = Some(DateRange::Between {
                from: date(from)?,
                to: date(to)?,
            });
        }
        // Only both together mean "there is a comment".
        match (not_empty, not_nil) {
            (true, true) => filter.has_comment = Some(true),
            (false, false) => {}
            _ => return Err(NotExact::Text),
        }
        Ok(filter)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const AT: Moment = Moment {
        now: 1_000_000.0,
        last_midnight: 950_400.0,
    };

    fn half_past() -> Context {
        Context {
            offsets: vec![19_800],
            ..Context::default()
        }
    }

    fn shows(rule: &str, study: &Study) -> bool {
        let rule = Rule::parse(rule).unwrap();
        rule.matches(study, &Tables::default(), AT)
    }

    fn filter(rule: &str) -> Result<StudyFilter, NotExact> {
        Rule::parse(rule)?.to_filter(&half_past())
    }

    #[test]
    fn asking() {
        let study = Study {
            date: Some(950_400.0),
            state: Some(2),
            ..Study::default()
        }
        .with(StudyText::Name, "MÜLLER^Jérôme")
        .with(StudyText::Modality, "CT\\PT");
        for (rule, expected) in [
            ("", true),
            ("TRUEPREDICATE", true),
            ("FALSEPREDICATE", false),
            ("name CONTAINS[cd] 'muller'", true),
            ("name CONTAINS[c] 'muller'", false),
            ("name CONTAINS[c] 'müller'", true),
            ("name CONTAINS 'müller'", false),
            ("name BEGINSWITH \"MÜ\" AND name ENDSWITH 'me'", true),
            ("name LIKE[cd] '*l?er*'", true),
            ("name LIKE '*l?er'", false),
            ("modality CONTAINS \"CT\" OR modality CONTAINS 'MR'", true),
            ("modality == 'CT'", false),
            ("stateText == 2 && !(stateText = 3)", true),
            ("stateText IN {1, 2}", true),
            ("NOT stateText BETWEEN {1, 3}", false),
            ("date >= $NSDATE_TODAY", true),
            ("date > $NSDATE_TODAY", false),
            ("date BETWEEN {$NSDATE_YESTERDAY, $NSDATE_TODAY}", true),
            ("date >= $NSDATE_LASTHOUR", false),
            ("date >= CAST($TODAY, \"NSDate\")", true),
            ("date <= CAST(950400.000000, \"NSDate\")", true),
            ("date < CAST(-1.5e3, 'NSDate')", false),
            // Missing values.
            ("comment != 'x'", true),
            ("comment != '' AND comment != NIL", false),
            ("comment == nil", true),
            ("comment CONTAINS 'x'", false),
            ("NOT (comment CONTAINS 'x')", false),
            (
                "dateOpened >= $NSDATE_LAST6HOURS OR lockedStudy == YES",
                false,
            ),
            // "and" binds more tightly than "or".
            ("stateText == 2 OR stateText == 3 AND stateText == 4", true),
        ] {
            assert_eq!(shows(rule, &study), expected, "{rule}");
        }
    }

    #[test]
    fn any_series() {
        let study = Study {
            series: vec![0, 1],
            ..Study::default()
        };
        let mut tables = Tables::default();
        for (modality, comment) in [("CT", None), ("MR", Some("x"))] {
            tables.series.push(Series {
                modality: Some(modality.into()),
                comment: comment.map(Into::into),
                ..Series::default()
            });
        }
        let rule = Rule::parse("ANY series.modality == 'MR' AND ANY series.comment != ''");
        assert!(rule.unwrap().matches(&study, &tables, AT));
        for refused in ["series.modality == 'MR'", "ALL series.modality == 'MR'"] {
            assert_eq!(Rule::parse(refused), Err(NotExact::NotUnderstood));
        }
    }

    #[test]
    fn not_understood() {
        let deep = "(".repeat(100_000) + "TRUEPREDICATE" + &")".repeat(100_000);
        for rule in [
            "name",
            "name ==",
            "name == 'x",
            "name == 'x' AND",
            "name MATCHES '.*'",
            "name < 'x'",
            "name CONTAINS ''",
            "name CONTAINS[x] 'x'",
            "name == '\\u0041'",
            "comment.length > 0",
            "SUBQUERY(series, $x, $x.id == 1).@count > 0",
            "noFiles > 3",
            "date >= 'yesterday'",
            "date >= $NSDATE_TOMORROW",
            "date >= CAST('x', 'NSDate')",
            "date >= CAST(1, 'NSNumber')",
            "stateText == 1e999",
            "(name == 'x'",
            "name == 'x')",
            "name == 'x' name == 'y'",
            "é",
            "&",
            deep.as_str(),
            &"NOT ".repeat(1000),
        ] {
            assert_eq!(Rule::parse(rule), Err(NotExact::NotUnderstood));
        }
    }

    #[test]
    fn filters() {
        let mr = filter("(modality CONTAINS[cd] 'mr')").unwrap();
        assert_eq!(mr.modalities, ["MR", "SMR"]);
        let both = filter("modality CONTAINS 'CT' OR modality CONTAINS 'XA'").unwrap();
        assert_eq!(
            both.modalities,
            ["CT", "CTPROTOCOL", "IVOCT", "OCT", "XA", "XAPROTOCOL"]
        );
        // 2004-01-01 00:00:00 and 2010-12-31 23:59:59, five and a half hours ahead of UTC.
        let dates = "date >= CAST(94588200.0, 'NSDate') AND date <= CAST(315512999.0, 'NSDate')";
        let between = |from: &str, to: &str| {
            let end = |e: &str| (!e.is_empty()).then(|| e.to_owned());
            Some(DateRange::Between {
                from: end(from),
                to: end(to),
            })
        };
        assert_eq!(
            filter(dates).unwrap().study_date,
            between("20040101", "20101231")
        );
        let before = filter("date < CAST(94588200.0, 'NSDate')").unwrap();
        assert_eq!(before.study_date, between("", "20031231"));
        let comment = filter("(comment != '' AND comment != NIL)").unwrap();
        assert_eq!(comment.has_comment, Some(true));
        let states = filter("stateText IN {1, 4} AND lockedStudy == 1").unwrap();
        assert_eq!(
            states.statuses,
            [StudyStatus::Unread, StudyStatus::Validated]
        );
        assert_eq!(states.locked, Some(true));
        assert_eq!(filter("").unwrap(), StudyFilter::default());
        let today = filter("(modality CONTAINS 'XC') AND (date >= $NSDATE_TODAY)").unwrap();
        assert_eq!(today.modalities, ["XC"]);
        assert_eq!(today.study_date, Some(DateRange::SinceDays(0)));
        let least = filter("date >= $NSDATE_MONTH AND date >= $NSDATE_WEEK").unwrap();
        assert_eq!(least.study_date, Some(DateRange::SinceDays(7)));
        for (rule, relative) in [
            ("NOT (stateText == 1 OR dateAdded < $NSDATE_LASTHOUR)", true),
            ("date BETWEEN {$NSDATE_YESTERDAY, $NSDATE_TODAY}", true),
            ("date >= CAST(94588200.0, 'NSDate')", false),
            ("", false),
        ] {
            assert_eq!(Rule::parse(rule).unwrap().is_relative(), relative, "{rule}");
        }
    }

    #[test]
    fn refused_filters() {
        for (rule, why) in [
            ("name CONTAINS[cd] 'x'", NotExact::Text),
            ("comment != ''", NotExact::Text),
            ("comment != NIL", NotExact::Text),
            ("date > $NSDATE_TODAY", NotExact::RelativeDate),
            ("date >= $NSDATE_LASTHOUR", NotExact::RelativeDate),
            (
                "date >= $NSDATE_YESTERDAY AND date < $NSDATE_TODAY",
                NotExact::RelativeDate,
            ),
            (
                "date >= $NSDATE_TODAY AND date >= CAST(94588200.0, 'NSDate')",
                NotExact::Combination,
            ),
            ("dateAdded >= $NSDATE_WEEK", NotExact::AddedOrOpened),
            ("dateOpened >= $NSDATE_LAST6HOURS", NotExact::AddedOrOpened),
            ("dateAdded >= $NSDATE_LASTHOUR", NotExact::AddedOrOpened),
            // A second before and after midnight.
            ("date >= CAST(94588199, 'NSDate')", NotExact::TimeOfDay),
            ("date >= CAST(94588201, 'NSDate')", NotExact::TimeOfDay),
            ("date > CAST(94588200, 'NSDate')", NotExact::TimeOfDay),
            ("date <= CAST(94588200, 'NSDate')", NotExact::TimeOfDay),
            ("date <= CAST(315512940, 'NSDate')", NotExact::TimeOfDay),
            ("date >= CAST(94588200.5, 'NSDate')", NotExact::TimeOfDay),
            ("modality CONTAINS 'SR'", NotExact::Modality),
            ("modality CONTAINS 'RT'", NotExact::Modality),
            ("modality CONTAINS 'mr'", NotExact::Modality),
            ("modality CONTAINS 'QQ'", NotExact::Modality),
            ("modality == 'MR'", NotExact::Text),
            (
                "modality CONTAINS 'MR' OR stateText == 1",
                NotExact::Combination,
            ),
            (
                "modality CONTAINS 'MR' AND modality CONTAINS 'CT'",
                NotExact::Combination,
            ),
            ("NOT modality CONTAINS 'MR'", NotExact::Combination),
            ("lockedStudy == 0", NotExact::Combination),
            ("stateText == 7", NotExact::Combination),
            ("FALSEPREDICATE", NotExact::Combination),
        ] {
            assert_eq!(filter(rule).unwrap_err(), why, "{rule}");
        }
        let rule = Rule::parse("date >= CAST(94588200, 'NSDate')").unwrap();
        let unknown = Context::default();
        assert_eq!(rule.to_filter(&unknown).unwrap_err(), NotExact::TimeZone);
        // With both offsets it could be the first or the last second of a day.
        let odd = Context {
            offsets: vec![19_800, 19_799],
            ..Context::default()
        };
        assert_eq!(rule.to_filter(&odd).unwrap_err(), NotExact::TimeOfDay);
    }

    #[test]
    fn days() {
        for (date, day) in [
            ("19700101", 0),
            ("20000229", 11_016),
            ("20010101", 11_323),
            ("19000301", -25_508),
        ] {
            assert_eq!(day_number(date), Some(day));
            assert_eq!(calendar_date(day).as_deref(), Some(date));
        }
        assert_eq!(day_number("20230229"), None);
        assert_eq!(day_number("2023022x"), None);
        // 2010-06-15 11:29:36, five and a half hours ahead of UTC.
        let of = |time| offset(298_274_376.0, "20100615", time);
        assert_eq!(of("112936.5"), Some(19_800));
        assert_eq!(of("112937"), None);
        assert_eq!(of("11"), None);
    }
}
