use chrono::{DateTime, Utc};
use serde_json::Value;

/// The surfacing cap is contract (rule R3), not policy: a policy may
/// surface fewer records than this, never more. The gateway re-enforces
/// the cap after the policy runs.
pub const SURFACE_CAP: usize = 3;

pub struct ReadRequest<'a> {
    pub scope: Option<&'a str>,
    pub query: Option<&'a str>,
    /// Present for policies that reason about time (decay, deferral
    /// windows); the default recency policy does not need it.
    #[allow(dead_code)]
    pub now: DateTime<Utc>,
}

pub struct Reconnection {
    pub surfaced: Vec<Value>,
    pub suppressed_count: usize,
    pub deferred_count: usize,
    pub reason: String,
}

/// Decides what deserves attention now. READ is reconnection, not search:
/// the policy's job is judgment (surface / suppress / defer with a reason),
/// not ranking everything that matches.
pub trait ReconnectionPolicy: Send + Sync {
    fn reconnect(&self, matches: Vec<Value>, req: &ReadRequest) -> Reconnection;
}

/// Default policy: most recent first, up to the cap.
pub struct RecencyPolicy;

impl ReconnectionPolicy for RecencyPolicy {
    fn reconnect(&self, matches: Vec<Value>, req: &ReadRequest) -> Reconnection {
        let total = matches.len();
        let surfaced: Vec<Value> = matches.into_iter().take(SURFACE_CAP).collect();
        let suppressed_count = total - surfaced.len();
        let context = match (req.scope, req.query) {
            (Some(s), Some(q)) => format!(" in scope '{s}' matching '{q}'"),
            (Some(s), None) => format!(" in scope '{s}'"),
            (None, Some(q)) => format!(" matching '{q}'"),
            (None, None) => String::new(),
        };
        Reconnection {
            surfaced,
            suppressed_count,
            deferred_count: 0,
            reason: format!(
                "recency policy: surfacing{context} is capped at {SURFACE_CAP} records; \
                 refine scope or query to reach suppressed records"
            ),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    fn req(now: DateTime<Utc>) -> ReadRequest<'static> {
        ReadRequest { scope: None, query: None, now }
    }

    #[test]
    fn recency_caps_at_three_and_reports_suppression() {
        let matches: Vec<Value> = (0..5).map(|i| json!({ "i": i })).collect();
        let r = RecencyPolicy.reconnect(matches, &req(Utc::now()));
        assert_eq!(r.surfaced.len(), SURFACE_CAP);
        assert_eq!(r.suppressed_count, 2);
        assert_eq!(r.surfaced[0]["i"], 0); // input order is preserved
    }

    #[test]
    fn recency_surfaces_everything_under_the_cap() {
        let matches: Vec<Value> = (0..2).map(|i| json!({ "i": i })).collect();
        let r = RecencyPolicy.reconnect(matches, &req(Utc::now()));
        assert_eq!(r.surfaced.len(), 2);
        assert_eq!(r.suppressed_count, 0);
    }
}
