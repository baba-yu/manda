use chrono::{DateTime, Utc};
use serde::{Deserialize, Serialize};

/// A typed, append-only connection between two records. Mirrors
/// spec/edge.schema.json. Edges are never edited or deleted; a mistaken
/// edge is superseded (e.g. kind = "dismisses") rather than removed.
#[derive(Debug, Clone, Serialize, Deserialize)]
// The schema declares additionalProperties:false; reject unknown fields so a
// line that violates it is skipped and counted, not silently re-serialized
// with the extra data dropped.
#[serde(deny_unknown_fields)]
pub struct Edge {
    pub id: String,
    pub ts: DateTime<Utc>,
    pub author: Author,
    pub from: String,
    pub to: String,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub to_label: Option<String>,
    pub kind: String,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub note: Option<String>,
}

/// Who asserted the connection. Edges written through the MCP surface are
/// always agent-authored — hypotheses the principal can dismiss.
/// Principal-authored edges enter the file out-of-band, like mandates.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum Author {
    Principal,
    Agent,
}

impl Edge {
    pub fn touches(&self, record_id: &str) -> bool {
        self.from == record_id || self.to == record_id
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn edge_roundtrips_through_schema_shape() {
        let line = r#"{"id":"edge-1","ts":"2026-07-03T00:00:00Z","author":"agent","from":"com-a","to":"com-b","kind":"informed_by"}"#;
        let e: Edge = serde_json::from_str(line).unwrap();
        assert_eq!(e.author, Author::Agent);
        assert!(e.touches("com-a"));
        assert!(e.touches("com-b"));
        assert!(!e.touches("com-c"));
        // optional fields absent on the wire stay absent when re-serialized
        let out = serde_json::to_string(&e).unwrap();
        assert!(!out.contains("to_label"));
        assert!(!out.contains("note"));
    }

    #[test]
    fn edge_rejects_unknown_fields_per_schema() {
        // additionalProperties:false — a line with an extra field must fail
        // to deserialize (so read_lane skips and counts it) rather than
        // silently dropping the field.
        let line = r#"{"id":"edge-9","ts":"2026-07-03T00:00:00Z","author":"principal","from":"com-a","to":"com-b","kind":"supersedes","weight":0.9}"#;
        assert!(serde_json::from_str::<Edge>(line).is_err());
    }
}
