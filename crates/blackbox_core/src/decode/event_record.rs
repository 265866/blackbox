use roxmltree::{Document, Error as XmlError, Node};

use crate::decode::hex_bytes;
use crate::utc_micros::UtcMicros;

/// A Windows event as `EvtRender` writes it, kept generically: the provider, ID and time, and
/// every field by its name, so an event from any provider or manifest version reads the same
/// way.
///
/// The `Computer` and `Security` parts of the event are not kept, since they name the machine
/// and the account.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct EventRecord {
    /// The provider's name, such as `Microsoft-Windows-WHEA-Logger`.
    pub provider: String,
    /// The event ID.
    pub event_id: u32,
    /// The event's version.
    pub version: u8,
    /// The level: 1 critical, 2 error, 3 warning, 4 information.
    pub level: u8,
    /// When the event was logged.
    pub time: UtcMicros,
    /// The channel, such as `System`.
    pub channel: String,
    /// The event's record number in its log.
    pub record_id: u64,
    /// The fields under `EventData` or `UserData`, in order.
    pub fields: Vec<EventField>,
    /// The bytes of a legacy event's `<Binary>` element.
    pub binary: Option<Vec<u8>>,
    /// The event's message, as Event Viewer would show it.
    pub message: EventMessage,
}

/// One field of an event.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct EventField {
    /// The field's name, or `None` for a legacy event's unnamed insertion string.
    pub name: Option<String>,
    /// The field's value as the event log renders it.
    pub value: String,
}

/// An event's message, which needs the provider's message file.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum EventMessage {
    /// The message as the provider's manifest or message file renders it.
    Text(String),
    /// Why there is no message, such as a provider whose message file is gone.
    Unavailable(String),
}

/// Why rendered event XML couldn't be read as an event.
#[must_use]
#[derive(Debug, Clone, PartialEq, Eq, thiserror::Error)]
pub enum EventXmlError {
    /// The text isn't well-formed XML.
    #[error("the event XML is not well formed: {0}")]
    Xml(#[from] XmlError),
    /// A part every event has is missing or not a number.
    #[error("the event XML has no valid {part}")]
    Missing {
        /// The part, such as `EventID`.
        part: &'static str,
    },
}

impl EventRecord {
    /// The event in `xml`, as `EvtRender` writes it with `EvtRenderEventXml`, with `message`.
    ///
    /// # Errors
    ///
    /// Returns an error when `xml` isn't well formed or lacks the provider, ID, time or record
    /// number.
    pub fn from_xml(xml: &str, message: EventMessage) -> Result<Self, EventXmlError> {
        let document = Document::parse(xml)?;
        let root = document.root_element();
        let system = child(root, "System").ok_or(EventXmlError::Missing { part: "System" })?;
        let text_of = |name: &'static str| -> Result<String, EventXmlError> {
            child(system, name)
                .map(text)
                .ok_or(EventXmlError::Missing { part: name })
        };
        let number_of = |name: &'static str| -> Result<u64, EventXmlError> {
            text_of(name)?
                .trim()
                .parse()
                .map_err(|_| EventXmlError::Missing { part: name })
        };
        let provider = child(system, "Provider")
            .and_then(|provider| {
                provider
                    .attribute("Name")
                    .or_else(|| provider.attribute("EventSourceName"))
            })
            .ok_or(EventXmlError::Missing { part: "Provider" })?
            .to_owned();
        let time = child(system, "TimeCreated")
            .and_then(|created| created.attribute("SystemTime"))
            .and_then(UtcMicros::parse_utc)
            .ok_or(EventXmlError::Missing {
                part: "TimeCreated",
            })?;
        let small = |name: &'static str| -> Result<u8, EventXmlError> {
            match child(system, name) {
                None => Ok(0),
                Some(element) => text(element)
                    .trim()
                    .parse()
                    .map_err(|_| EventXmlError::Missing { part: name }),
            }
        };
        let payload = Payload::read(root);
        Ok(Self {
            provider,
            event_id: u32::try_from(number_of("EventID")?)
                .map_err(|_| EventXmlError::Missing { part: "EventID" })?,
            version: small("Version")?,
            level: small("Level")?,
            time,
            channel: child(system, "Channel").map_or_else(String::new, text),
            record_id: number_of("EventRecordID")?,
            fields: payload.fields,
            binary: payload.binary,
            message,
        })
    }

    /// The value of the field `name`.
    #[must_use]
    pub fn field(&self, name: &str) -> Option<&str> {
        self.fields
            .iter()
            .find(|field| field.name.as_deref() == Some(name))
            .map(|field| field.value.as_str())
    }
}

/// What an event carries besides its `System` part.
struct Payload {
    fields: Vec<EventField>,
    binary: Option<Vec<u8>>,
}

impl Payload {
    /// The fields under `EventData`, or under the one element inside `UserData`, and the bytes
    /// of a `<Binary>` element.
    fn read(root: Node<'_, '_>) -> Self {
        let mut payload = Self {
            fields: Vec::new(),
            binary: None,
        };
        let container = child(root, "EventData").or_else(|| {
            child(root, "UserData").and_then(|data| data.children().find(Node::is_element))
        });
        let Some(container) = container else {
            return payload;
        };
        let elements = container.children().filter(Node::is_element);
        for element in elements {
            let name = element.tag_name().name();
            if name == "Binary" {
                payload.binary = hex_bytes::from_hex(text(element).trim());
            } else {
                let name = if name == "Data" {
                    element.attribute("Name").map(str::to_owned)
                } else {
                    Some(name.to_owned())
                };
                payload.fields.push(EventField {
                    name,
                    value: text(element),
                });
            }
        }
        payload
    }
}

/// The first child element of `node` with the local name `name`.
fn child<'a, 'input>(node: Node<'a, 'input>, name: &str) -> Option<Node<'a, 'input>> {
    node.children()
        .find(|child| child.is_element() && child.tag_name().name() == name)
}

/// The text directly inside `node`, CDATA included, joined.
fn text(node: Node<'_, '_>) -> String {
    node.children()
        .filter(Node::is_text)
        .filter_map(|child| child.text())
        .collect()
}

#[cfg(test)]
mod tests {
    use super::{EventMessage, EventRecord, EventXmlError};

    /// A WHEA-Logger event in the shape `EvtRender` writes, with a made-up computer name and
    /// record number, and its `RawData` cut short.
    const EVENT: &str = "<Event xmlns='http://schemas.microsoft.com/win/2004/08/events/event'>\
        <System><Provider Name='Microsoft-Windows-WHEA-Logger' \
        Guid='{c26c4f3c-3f66-4e99-8f8a-39405cfed220}'/><EventID>19</EventID><Version>0</Version>\
        <Level>3</Level><Task>0</Task><TimeCreated SystemTime='2026-12-08T05:13:35.6427780Z'/>\
        <EventRecordID>1234</EventRecordID><Channel>System</Channel>\
        <Computer>example-pc</Computer><Security UserID='S-1-5-19'/></System><EventData>\
        <Data Name='ErrorSource'>1</Data><Data Name='MciStat'>0x9000004000010005</Data>\
        <Data Name='RawData'>43504552</Data></EventData></Event>";

    #[test]
    fn system_parts_and_named_fields_are_kept() {
        let event = EventRecord::from_xml(EVENT, EventMessage::Text("A message.".to_owned()))
            .expect("valid");
        assert_eq!(event.provider, "Microsoft-Windows-WHEA-Logger", "provider");
        assert_eq!(event.event_id, 19, "id");
        assert_eq!(event.level, 3, "level");
        assert_eq!(event.record_id, 1234, "record");
        assert_eq!(event.channel, "System", "channel");
        assert_eq!(event.time.micros(), 1_796_706_815_642_778, "time");
        assert_eq!(
            event.field("MciStat"),
            Some("0x9000004000010005"),
            "a field"
        );
        assert_eq!(
            event.field("RawData"),
            Some("43504552"),
            "binary data as hex"
        );
        assert_eq!(
            event.field("Computer"),
            None,
            "the computer name isn't kept"
        );
    }

    #[test]
    fn legacy_unnamed_data_and_binary_are_kept() {
        let xml = "<Event><System><Provider Name='EventLog'/><EventID Qualifiers='32768'>6008\
            </EventID><TimeCreated SystemTime='2026-12-09T08:31:00.0000000Z'/>\
            <EventRecordID>7</EventRecordID></System><EventData><Data>12:30:00 AM</Data>\
            <Binary>EA07</Binary></EventData></Event>";
        let event = EventRecord::from_xml(xml, EventMessage::Unavailable("gone".to_owned()))
            .expect("valid");
        assert_eq!(event.event_id, 6008, "qualifiers are ignored");
        assert_eq!(event.fields[0].name, None, "unnamed");
        assert_eq!(event.fields[0].value, "12:30:00 AM", "value");
        assert_eq!(event.binary, Some(vec![0xea, 0x07]), "binary");
    }

    #[test]
    fn user_data_fields_are_read_by_element_name() {
        let xml = "<Event><System><Provider Name='P'/><EventID>1</EventID>\
            <TimeCreated SystemTime='2026-12-09T08:31:00Z'/><EventRecordID>7</EventRecordID>\
            </System><UserData><Inner xmlns='urn:x'><Code>5</Code></Inner></UserData></Event>";
        let event =
            EventRecord::from_xml(xml, EventMessage::Unavailable(String::new())).expect("valid");
        assert_eq!(event.field("Code"), Some("5"), "UserData child");
    }

    #[test]
    fn an_event_without_its_system_parts_is_an_error() {
        let missing_time = "<Event><System><Provider Name='P'/><EventID>1</EventID>\
            <EventRecordID>7</EventRecordID></System></Event>";
        assert_eq!(
            EventRecord::from_xml(missing_time, EventMessage::Unavailable(String::new())),
            Err(EventXmlError::Missing {
                part: "TimeCreated"
            }),
            "no time"
        );
        for text in [
            "",
            "<Event>",
            "<Event></System>",
            "<Event a=1/>",
            "<Event>&bogus;</Event>",
            "<Event/><Event/>",
            "<!DOCTYPE Event [<!ENTITY x 'y'>]><Event/>",
        ] {
            assert!(
                matches!(
                    EventRecord::from_xml(text, EventMessage::Unavailable(String::new())),
                    Err(EventXmlError::Xml(_))
                ),
                "{text:?} is not well-formed event XML"
            );
        }
    }

    #[test]
    fn entities_character_references_and_cdata_are_resolved() {
        let xml = "<?xml version='1.0'?><!-- c --><Event><System>\
            <Provider Name='A &amp; B'/><EventID>1</EventID>\
            <TimeCreated SystemTime='2026-12-09T08:31:00Z'/><EventRecordID>7</EventRecordID>\
            </System><EventData><Data Name='x'>&lt;1&#x41;&#66;&gt;</Data>\
            <Data Name='y'><![CDATA[<raw>]]></Data></EventData></Event>";
        let event =
            EventRecord::from_xml(xml, EventMessage::Unavailable(String::new())).expect("valid");
        assert_eq!(event.provider, "A & B", "an entity in an attribute");
        assert_eq!(event.field("x"), Some("<1AB>"), "entities in text");
        assert_eq!(event.field("y"), Some("<raw>"), "CDATA");
    }

    #[test]
    fn deep_nesting_reads_without_overflowing_the_stack() {
        let text = format!(
            "<Event><System><Provider Name='P'/><EventID>1</EventID>\
             <TimeCreated SystemTime='2026-12-09T08:31:00Z'/><EventRecordID>7</EventRecordID>\
             </System><EventData><Data Name='deep'>{}{}</Data></EventData></Event>",
            "<a>".repeat(100_000),
            "</a>".repeat(100_000)
        );
        let event = EventRecord::from_xml(&text, EventMessage::Unavailable(String::new()))
            .expect("100,000 levels parse without recursion");
        assert_eq!(event.field("deep"), Some(""), "no text directly inside");
    }
}
