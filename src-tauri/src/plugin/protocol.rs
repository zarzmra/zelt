//! JSON-over-stdio framing and message types (SPEC 4.2 – 4.4).

use serde::{Deserialize, Serialize};
use serde_json::Value;

pub const PROTOCOL_VERSION: &str = "1";

pub const METHOD_INITIALIZE: &str = "launcher.initialize";
pub const METHOD_QUERY: &str = "launcher.query";
pub const METHOD_EXECUTE: &str = "launcher.execute";
pub const METHOD_SHUTDOWN: &str = "launcher.shutdown";

pub const ERR_PARSE: i64 = -32700;
pub const ERR_INVALID_REQUEST: i64 = -32600;
pub const ERR_METHOD_NOT_FOUND: i64 = -32601;
pub const ERR_INVALID_PARAMS: i64 = -32602;
pub const ERR_INTERNAL: i64 = -32603;
pub const ERR_TIMEOUT: i64 = -32800;
pub const ERR_CAPABILITY_DENIED: i64 = -32801;
pub const ERR_NOT_INITIALIZED: i64 = -32802;

const MAX_ID_LEN: usize = 256;
const MAX_TITLE_CHARS: usize = 200;
const MAX_SUBTITLE_CHARS: usize = 300;

/// Host → plugin request envelope.
#[derive(Debug, Serialize)]
pub struct Request<'a> {
    pub seq: u64,
    pub method: &'a str,
    pub params: Value,
}

impl Request<'_> {
    /// Serializes the request as a single JSON line terminated by `\n`.
    pub fn to_line(&self) -> String {
        let mut line = serde_json::to_string(self).expect("request is always serializable");
        line.push('\n');
        line
    }
}

#[derive(Debug, Clone, PartialEq, Deserialize)]
pub struct RpcError {
    pub code: i64,
    #[serde(default)]
    pub message: String,
}

/// Anything a plugin may write to stdout.
#[derive(Debug, Clone, PartialEq)]
pub enum Incoming {
    Response {
        seq: u64,
        outcome: Result<Value, RpcError>,
    },
    /// Unsolicited event (`seq` is `null`), e.g. `launcher.item.update`.
    Event { name: String, payload: Value },
}

#[derive(Debug, Deserialize)]
struct RawIncoming {
    #[serde(default)]
    seq: Option<u64>,
    #[serde(default)]
    ok: Option<bool>,
    #[serde(default)]
    result: Option<Value>,
    #[serde(default)]
    error: Option<RpcError>,
    #[serde(default)]
    event: Option<String>,
    #[serde(default)]
    payload: Option<Value>,
}

impl Incoming {
    /// Parses one stdout line. Lines that are neither a well-formed response
    /// nor an event are protocol violations.
    pub fn parse(line: &str) -> Result<Self, String> {
        let raw: RawIncoming =
            serde_json::from_str(line).map_err(|e| format!("invalid JSON from plugin: {e}"))?;
        if let Some(name) = raw.event {
            return Ok(Incoming::Event {
                name,
                payload: raw.payload.unwrap_or(Value::Null),
            });
        }
        match (raw.seq, raw.ok) {
            (Some(seq), Some(true)) => Ok(Incoming::Response {
                seq,
                outcome: Ok(raw.result.unwrap_or(Value::Null)),
            }),
            (Some(seq), Some(false)) => Ok(Incoming::Response {
                seq,
                outcome: Err(raw.error.unwrap_or(RpcError {
                    code: ERR_INTERNAL,
                    message: "plugin reported failure without an error object".into(),
                })),
            }),
            _ => Err("message is neither a response (seq + ok) nor an event".into()),
        }
    }
}

/// Result item returned by a plugin (SPEC 4.4).
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct Item {
    pub id: String,
    pub title: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub subtitle: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub icon: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub preview: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub score: Option<f64>,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub keywords: Vec<String>,
    pub action: Action,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub valid: Option<bool>,
}

impl Item {
    pub fn is_valid(&self) -> bool {
        self.valid.unwrap_or(true)
    }

    /// Enforces the field limits from SPEC 4.4.
    pub fn validate(&self) -> Result<(), String> {
        if self.id.is_empty() || self.id.len() > MAX_ID_LEN {
            return Err(format!("id must be 1-{MAX_ID_LEN} bytes"));
        }
        if self.title.trim().is_empty() || self.title.chars().count() > MAX_TITLE_CHARS {
            return Err(format!("title must be 1-{MAX_TITLE_CHARS} characters"));
        }
        if self.subtitle.as_ref().is_some_and(|s| s.chars().count() > MAX_SUBTITLE_CHARS) {
            return Err(format!("subtitle exceeds {MAX_SUBTITLE_CHARS} characters"));
        }
        if self.score.is_some_and(|s| !s.is_finite()) {
            return Err("score must be a finite number".into());
        }
        Ok(())
    }
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(tag = "type", rename_all = "snake_case")]
pub enum Action {
    CopyText { value: String },
    OpenUrl { url: String },
    LaunchApp { bundle_id: String },
    RunCommand { command: Vec<String> },
    PasteText { value: String },
    PluginHandle,
    None,
}

impl Action {
    pub fn kind(&self) -> &'static str {
        match self {
            Action::CopyText { .. } => "copy_text",
            Action::OpenUrl { .. } => "open_url",
            Action::LaunchApp { .. } => "launch_app",
            Action::RunCommand { .. } => "run_command",
            Action::PasteText { .. } => "paste_text",
            Action::PluginHandle => "plugin_handle",
            Action::None => "none",
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    #[test]
    fn request_is_one_line() {
        let line = Request { seq: 7, method: METHOD_QUERY, params: json!({"query": "a\nb"}) }.to_line();
        assert!(line.ends_with('\n'));
        assert_eq!(line.matches('\n').count(), 1, "embedded newlines must be escaped");
        assert!(line.contains(r#""seq":7"#));
    }

    #[test]
    fn parses_success_error_and_event() {
        assert_eq!(
            Incoming::parse(r#"{"seq":1,"ok":true,"result":{"x":1}}"#).unwrap(),
            Incoming::Response { seq: 1, outcome: Ok(json!({"x": 1})) }
        );
        assert_eq!(
            Incoming::parse(r#"{"seq":2,"ok":false,"error":{"code":-32601,"message":"nope"}}"#).unwrap(),
            Incoming::Response {
                seq: 2,
                outcome: Err(RpcError { code: ERR_METHOD_NOT_FOUND, message: "nope".into() })
            }
        );
        assert_eq!(
            Incoming::parse(r#"{"event":"launcher.item.update","seq":null,"payload":{"item_id":"a"}}"#).unwrap(),
            Incoming::Event { name: "launcher.item.update".into(), payload: json!({"item_id": "a"}) }
        );
    }

    #[test]
    fn rejects_malformed_lines() {
        for bad in ["", "not json", "{}", r#"{"seq":1}"#, r#"{"ok":true}"#, "[1,2]"] {
            assert!(Incoming::parse(bad).is_err(), "{bad:?}");
        }
    }

    #[test]
    fn item_round_trip_and_validation() {
        let item: Item = serde_json::from_value(json!({
            "id": "calc:2+2",
            "title": "2 + 2 = 4",
            "action": {"type": "copy_text", "value": "4"}
        }))
        .unwrap();
        assert_eq!(item.action, Action::CopyText { value: "4".into() });
        assert!(item.validate().is_ok());
        assert!(item.is_valid());

        let mut too_long = item.clone();
        too_long.title = "x".repeat(MAX_TITLE_CHARS + 1);
        assert!(too_long.validate().is_err());

        let mut empty_id = item;
        empty_id.id.clear();
        assert!(empty_id.validate().is_err());
    }

    #[test]
    fn unknown_action_type_is_rejected() {
        let result: Result<Item, _> = serde_json::from_value(json!({
            "id": "a", "title": "t", "action": {"type": "format_disk"}
        }));
        assert!(result.is_err());
    }
}
