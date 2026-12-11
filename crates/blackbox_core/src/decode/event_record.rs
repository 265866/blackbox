use crate::decode::hex_bytes;
use crate::decode::json::{Json, JsonObject};
use crate::decode::xml_element::{XmlElement, XmlError};
use crate::utc_micros::{UtcMicros, UtcOffset};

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
#[derive(Debug, Clone, Copy, PartialEq, Eq, thiserror::Error)]
pub enum EventXmlError {
    /// The text isn't XML this reads.
    #[error(transparent)]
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
        let root = XmlElement::parse(xml)?;
        let system = root
            .child("System")
            .ok_or(EventXmlError::Missing { part: "System" })?;
        let text_of = |name: &'static str| -> Result<String, EventXmlError> {
            system
                .child(name)
                .map(XmlElement::text)
                .ok_or(EventXmlError::Missing { part: name })
        };
        let number_of = |name: &'static str| -> Result<u64, EventXmlError> {
            text_of(name)?
                .trim()
                .parse()
                .map_err(|_| EventXmlError::Missing { part: name })
        };
        let provider = system
            .child("Provider")
            .and_then(|provider| {
                provider
                    .attribute("Name")
                    .or_else(|| provider.attribute("EventSourceName"))
            })
            .ok_or(EventXmlError::Missing { part: "Provider" })?
            .to_owned();
        let time = system
            .child("TimeCreated")
            .and_then(|created| created.attribute("SystemTime"))
            .and_then(UtcMicros::parse_utc)
            .ok_or(EventXmlError::Missing {
                part: "TimeCreated",
            })?;
        let small = |name: &'static str| -> Result<u8, EventXmlError> {
            match system.child(name) {
                None => Ok(0),
                Some(element) => element
                    .text()
                    .trim()
                    .parse()
                    .map_err(|_| EventXmlError::Missing { part: name }),
            }
        };
        let payload = Payload::read(&root);
        Ok(Self {
            provider,
            event_id: u32::try_from(number_of("EventID")?)
                .map_err(|_| EventXmlError::Missing { part: "EventID" })?,
            version: small("Version")?,
            level: small("Level")?,
            time,
            channel: system
                .child("Channel")
                .map_or_else(String::new, XmlElement::text),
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

    /// The event as JSON: everything kept, and the message.
    #[must_use]
    pub fn to_json(&self) -> Json {
        let message = match &self.message {
            EventMessage::Text(text) => JsonObject::new().with("text", Json::text(text)),
            EventMessage::Unavailable(reason) => {
                JsonObject::new().with("unavailable", Json::text(reason))
            }
        };
        JsonObject::new()
            .with("provider", Json::text(&self.provider))
            .with("event_id", Json::number(u64::from(self.event_id)))
            .with("version", Json::number(u64::from(self.version)))
            .with("level", Json::number(u64::from(self.level)))
            .with(
                "time_utc",
                Json::text(&self.time.local(UtcOffset::UTC).to_string()),
            )
            .with("time_utc_micros", Json::signed(self.time.micros()))
            .with("channel", Json::text(&self.channel))
            .with("record_id", Json::number(self.record_id))
            .with(
                "fields",
                Json::array(&self.fields, |field| {
                    JsonObject::new()
                        .with("name", Json::optional(field.name.as_deref(), Json::text))
                        .with("value", Json::text(&field.value))
                        .build()
                }),
            )
            .with(
                "binary",
                Json::optional(self.binary.as_deref(), |bytes| {
                    Json::text(&hex_bytes::hex_bytes(bytes))
                }),
            )
            .with("message", message.build())
            .build()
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
    fn read(root: &XmlElement) -> Self {
        let mut payload = Self {
            fields: Vec::new(),
            binary: None,
        };
        let container = root.child("EventData").or_else(|| {
            root.child("UserData")
                .and_then(|data| data.elements().next())
        });
        let Some(container) = container else {
            return payload;
        };
        for element in container.elements() {
            if element.name == "Binary" {
                payload.binary = hex_bytes::from_hex(element.text().trim());
            } else {
                let name = if element.name == "Data" {
                    element.attribute("Name").map(str::to_owned)
                } else {
                    Some(element.name.clone())
                };
                payload.fields.push(EventField {
                    name,
                    value: element.text(),
                });
            }
        }
        payload
    }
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
        assert_eq!(event.field("Computer"), None, "the computer isn't a field");
        assert!(
            !event.to_json().to_string().contains("example-pc"),
            "the computer name is dropped"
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
        assert!(
            EventRecord::from_xml("<Event>", EventMessage::Unavailable(String::new())).is_err(),
            "not XML"
        );
    }
}
