/// An element of the XML `EvtRender` writes for an event: a name, attributes, and child
/// elements and text, in order.
///
/// It reads the subset of XML that event rendering writes: elements, attributes in single or
/// double quotes, the five predefined entities and character references, comments,
/// processing instructions and CDATA. It has no namespaces beyond keeping a prefix in the name,
/// and no DTDs. Anything else is an error rather than a guess.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) struct XmlElement {
    pub(crate) name: String,
    pub(crate) attributes: Vec<XmlAttribute>,
    pub(crate) children: Vec<XmlNode>,
}

/// An attribute and its value, with entities resolved.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) struct XmlAttribute {
    pub(crate) name: String,
    pub(crate) value: String,
}

/// A child of an element.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) enum XmlNode {
    /// A child element.
    Element(XmlElement),
    /// Text, with entities resolved.
    Text(String),
}

/// How deep elements may nest, far deeper than any event, so a damaged string can't exhaust
/// the stack.
const MAX_DEPTH: usize = 64;

/// Why a string isn't event XML this reads.
#[must_use]
#[derive(Debug, Clone, Copy, PartialEq, Eq, thiserror::Error)]
#[error("the event XML is not well formed at byte {position}: {problem}")]
pub struct XmlError {
    position: usize,
    problem: &'static str,
}

impl XmlElement {
    /// The single root element of `text`.
    pub(crate) fn parse(text: &str) -> Result<Self, XmlError> {
        let mut reader = Reader { text, position: 0 };
        reader.skip_misc()?;
        let root = reader.element(0)?;
        reader.skip_misc()?;
        if reader.position != text.len() {
            return Err(reader.error("content after the root element"));
        }
        Ok(root)
    }

    /// The value of the attribute `name`.
    pub(crate) fn attribute(&self, name: &str) -> Option<&str> {
        self.attributes
            .iter()
            .find(|attribute| attribute.name == name)
            .map(|attribute| attribute.value.as_str())
    }

    /// The child elements.
    pub(crate) fn elements(&self) -> impl Iterator<Item = &Self> {
        self.children.iter().filter_map(|child| match child {
            XmlNode::Element(element) => Some(element),
            XmlNode::Text(_) => None,
        })
    }

    /// The first child element named `name`.
    pub(crate) fn child(&self, name: &str) -> Option<&Self> {
        self.elements().find(|element| element.name == name)
    }

    /// The text directly inside the element, joined.
    pub(crate) fn text(&self) -> String {
        let mut text = String::new();
        for child in &self.children {
            if let XmlNode::Text(part) = child {
                text.push_str(part);
            }
        }
        text
    }
}

struct Reader<'text> {
    text: &'text str,
    position: usize,
}

impl Reader<'_> {
    fn error(&self, problem: &'static str) -> XmlError {
        XmlError {
            position: self.position,
            problem,
        }
    }

    fn rest(&self) -> &str {
        &self.text[self.position..]
    }

    fn skip_whitespace(&mut self) {
        let rest = self.rest();
        self.position += rest.len() - rest.trim_start().len();
    }

    /// Skips whitespace, comments and processing instructions outside the root.
    fn skip_misc(&mut self) -> Result<(), XmlError> {
        loop {
            self.skip_whitespace();
            if self.rest().starts_with('\u{feff}') {
                self.position += '\u{feff}'.len_utf8();
            } else if self.rest().starts_with("<?") {
                self.skip_past("?>")?;
            } else if self.rest().starts_with("<!--") {
                self.skip_past("-->")?;
            } else {
                return Ok(());
            }
        }
    }

    fn skip_past(&mut self, end: &str) -> Result<(), XmlError> {
        let found = self
            .rest()
            .find(end)
            .ok_or(self.error("unterminated markup"))?;
        self.position += found + end.len();
        Ok(())
    }

    fn name(&mut self) -> Result<String, XmlError> {
        let rest = self.rest();
        let len = rest
            .find(|character: char| {
                !(character.is_alphanumeric() || matches!(character, '_' | '-' | '.' | ':'))
            })
            .unwrap_or(rest.len());
        if len == 0 {
            return Err(self.error("expected a name"));
        }
        let name = rest[..len].to_owned();
        self.position += len;
        Ok(name)
    }

    fn expect(&mut self, literal: &str) -> Result<(), XmlError> {
        if !self.rest().starts_with(literal) {
            return Err(self.error("unexpected character"));
        }
        self.position += literal.len();
        Ok(())
    }

    fn element(&mut self, depth: usize) -> Result<XmlElement, XmlError> {
        if depth > MAX_DEPTH {
            return Err(self.error("elements nest too deep"));
        }
        self.expect("<")?;
        let name = self.name()?;
        let mut attributes = Vec::new();
        loop {
            self.skip_whitespace();
            if self.rest().starts_with("/>") {
                self.position += 2;
                return Ok(XmlElement {
                    name,
                    attributes,
                    children: Vec::new(),
                });
            }
            if self.rest().starts_with('>') {
                self.position += 1;
                break;
            }
            let attribute_name = self.name()?;
            self.skip_whitespace();
            self.expect("=")?;
            self.skip_whitespace();
            let quote = self
                .rest()
                .chars()
                .next()
                .filter(|&quote| quote == '\'' || quote == '"')
                .ok_or(self.error("expected a quoted attribute value"))?;
            self.position += 1;
            let end = self
                .rest()
                .find(quote)
                .ok_or(self.error("unterminated attribute value"))?;
            let raw = &self.rest()[..end];
            let value = unescape(raw).ok_or(self.error("unknown entity"))?;
            self.position += end + 1;
            attributes.push(XmlAttribute {
                name: attribute_name,
                value,
            });
        }
        let children = self.content(depth)?;
        self.expect("</")?;
        let closing = self.name()?;
        if closing != name {
            return Err(self.error("closing tag doesn't match"));
        }
        self.skip_whitespace();
        self.expect(">")?;
        Ok(XmlElement {
            name,
            attributes,
            children,
        })
    }

    fn content(&mut self, depth: usize) -> Result<Vec<XmlNode>, XmlError> {
        let mut children = Vec::new();
        loop {
            let rest = self.rest();
            if rest.is_empty() {
                return Err(self.error("unclosed element"));
            }
            if rest.starts_with("</") {
                return Ok(children);
            }
            if rest.starts_with("<!--") {
                self.skip_past("-->")?;
            } else if rest.starts_with("<?") {
                self.skip_past("?>")?;
            } else if let Some(cdata) = rest.strip_prefix("<![CDATA[") {
                let end = cdata.find("]]>").ok_or(self.error("unterminated CDATA"))?;
                children.push(XmlNode::Text(cdata[..end].to_owned()));
                self.position += "<![CDATA[".len() + end + "]]>".len();
            } else if rest.starts_with('<') {
                children.push(XmlNode::Element(self.element(depth + 1)?));
            } else {
                let end = rest.find('<').unwrap_or(rest.len());
                let text = unescape(&rest[..end]).ok_or(self.error("unknown entity"))?;
                children.push(XmlNode::Text(text));
                self.position += end;
            }
        }
    }
}

/// `raw` with its entity and character references resolved, or `None` for one XML doesn't
/// define.
fn unescape(raw: &str) -> Option<String> {
    let mut text = String::with_capacity(raw.len());
    let mut rest = raw;
    while let Some(start) = rest.find('&') {
        text.push_str(&rest[..start]);
        let after = &rest[start + 1..];
        let end = after.find(';')?;
        let reference = &after[..end];
        let character = match reference {
            "lt" => '<',
            "gt" => '>',
            "amp" => '&',
            "quot" => '"',
            "apos" => '\'',
            _ => {
                let code = if let Some(hex) = reference.strip_prefix("#x") {
                    u32::from_str_radix(hex, 16).ok()?
                } else {
                    reference.strip_prefix('#')?.parse().ok()?
                };
                char::from_u32(code)?
            }
        };
        text.push(character);
        rest = &after[end + 1..];
    }
    text.push_str(rest);
    Some(text)
}

#[cfg(test)]
mod tests {
    use super::{XmlElement, XmlNode};

    #[test]
    fn elements_attributes_and_entities_are_read() {
        let root = XmlElement::parse(
            "<?xml version='1.0'?><!-- c --><Event xmlns='urn:x'><System>\
             <Provider Name='A &amp; B' Guid=\"{1}\"/><EventID Qualifiers='16384'>19</EventID>\
             </System><EventData><Data Name='x'>&lt;1&#x41;&#66;&gt;</Data>\
             <Data><![CDATA[<raw>]]></Data></EventData></Event>",
        )
        .expect("well formed");
        assert_eq!(root.name, "Event", "root");
        let system = root.child("System").expect("System");
        let provider = system.child("Provider").expect("Provider");
        assert_eq!(provider.attribute("Name"), Some("A & B"), "single quotes");
        assert_eq!(provider.attribute("Guid"), Some("{1}"), "double quotes");
        assert_eq!(system.child("EventID").expect("id").text(), "19", "text");
        let data: Vec<&XmlElement> = root.child("EventData").expect("data").elements().collect();
        assert_eq!(data[0].text(), "<1AB>", "entities and character references");
        assert_eq!(
            data[1].children,
            [XmlNode::Text("<raw>".to_owned())],
            "CDATA"
        );
    }

    #[test]
    fn broken_xml_is_an_error() {
        for text in [
            "",
            "<Event>",
            "<Event></System>",
            "<Event a=1/>",
            "<Event a='1/>",
            "<Event>&bogus;</Event>",
            "<Event>&#xd800;</Event>",
            "<Event/><Event/>",
            "<Event><!-- open</Event>",
            "<>",
        ] {
            assert!(XmlElement::parse(text).is_err(), "{text:?}");
        }
    }

    #[test]
    fn deep_nesting_is_refused_not_overflowed() {
        let text = format!("{}{}", "<a>".repeat(10_000), "</a>".repeat(10_000));
        assert!(XmlElement::parse(&text).is_err(), "10,000 levels");
        let shallow = format!("{}{}", "<a>".repeat(10), "</a>".repeat(10));
        assert!(XmlElement::parse(&shallow).is_ok(), "10 levels");
    }
}
