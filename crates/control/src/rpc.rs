//! Messages of XML-RPC.

use crate::order::{Order, Wrong, order};
use roxmltree::{Document, Node, ParsingOptions};

/// Elements of one message.
const MOST: u32 = 200;

/// What the viewer has done.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct Answer {
    /// Study Instance UIDs of what is shown now.
    pub studies: Vec<String>,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum NotDone {
    /// The library has nothing that fits.
    NotFound,
    /// It fits studies of more than one patient, so nothing was shown.
    SeveralPatients,
    /// The program is closing, or something else goes on.
    NotNow,
}

/// The method and its values, which are one structure of texts and numbers.
pub(crate) fn read(xml: &str) -> Result<Order, Wrong> {
    let options = ParsingOptions {
        // Without a DTD nothing in it can grow or lead anywhere.
        allow_dtd: false,
        nodes_limit: MOST,
        ..ParsingOptions::default()
    };
    let document = Document::parse_with_options(xml, options).map_err(|_| Wrong::Form)?;
    let call = document.root_element();
    if !call.has_tag_name("methodCall") {
        return Err(Wrong::Form);
    }
    let method = one(call, "methodName").and_then(|n| n.text());
    let method = method.ok_or(Wrong::Form)?.trim();
    let mut values = Vec::new();
    if let Some(params) = one(call, "params") {
        let mut all = elements(params);
        if let Some(param) = all.next() {
            let structure = one(param, "value").and_then(|v| one(v, "struct"));
            for member in elements(structure.ok_or(Wrong::Values)?) {
                let name = one(member, "name").and_then(|n| n.text());
                let value = one(member, "value").ok_or(Wrong::Values)?;
                let name = name.ok_or(Wrong::Values)?.trim().to_owned();
                values.push((name, text(value)?));
            }
        }
        if all.next().is_some() {
            return Err(Wrong::Values);
        }
    }
    order(method, &values)
}

fn elements<'a, 'i>(node: Node<'a, 'i>) -> impl Iterator<Item = Node<'a, 'i>> {
    node.children().filter(Node::is_element)
}

fn one<'a, 'i>(node: Node<'a, 'i>, name: &str) -> Option<Node<'a, 'i>> {
    elements(node).find(|n| n.has_tag_name(name))
}

/// A text without a type, or a simple value.
fn text(value: Node) -> Result<String, Wrong> {
    let inner = match elements(value).next() {
        None => value,
        Some(typed) if ["string", "int", "i4"].contains(&typed.tag_name().name()) => typed,
        Some(_) => return Err(Wrong::Values),
    };
    match elements(inner).next() {
        None => Ok(inner.text().unwrap_or_default().to_owned()),
        Some(_) => Err(Wrong::Values),
    }
}

fn escaped(text: &str) -> String {
    text.replace('&', "&amp;")
        .replace('<', "&lt;")
        .replace('>', "&gt;")
}

fn response(value: &str) -> String {
    format!("<?xml version=\"1.0\"?>\n<methodResponse>{value}</methodResponse>")
}

/// As Horos answers: a number for the error as text, 0 for none, and what was found.
pub(crate) fn answered(answer: &Result<Answer, NotDone>) -> String {
    let error = match answer {
        Ok(_) => "0",
        Err(NotDone::NotFound) => "-1",
        Err(NotDone::SeveralPatients) => "-2",
        Err(NotDone::NotNow) => "-3",
    };
    let one = |uid: &String| {
        format!(
            "<value><struct><member><name>studyInstanceUID</name><value><string>{}</string>\
             </value></member></struct></value>",
            escaped(uid)
        )
    };
    let elements: String = answer.iter().flat_map(|a| &a.studies).map(one).collect();
    response(&format!(
        "<params><param><value><struct>\
         <member><name>error</name><value><string>{error}</string></value></member>\
         <member><name>elements</name><value><array><data>{elements}</data></array></value></member>\
         </struct></value></param></params>"
    ))
}

pub(crate) fn refused(wrong: Wrong) -> String {
    // The numbers that others use as well (Specification for Fault Code Interoperability).
    let (code, text) = match wrong {
        Wrong::Form => (-32700, "this is no call that is understood"),
        Wrong::Method => (-32601, "this method is not offered"),
        Wrong::Values => (-32602, "a value is missing or not known"),
    };
    response(&format!(
        "<fault><value><struct>\
         <member><name>faultCode</name><value><int>{code}</int></value></member>\
         <member><name>faultString</name><value><string>{text}</string></value></member>\
         </struct></value></fault>"
    ))
}
