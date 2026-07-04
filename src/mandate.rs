use chrono::{DateTime, Utc};
use serde::{Deserialize, Serialize};

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum Access {
    Read,
    Write,
}

/// A mandate is the only source of write authority in manda. It is granted
/// out-of-band by the principal — by appending a line to `mandates.jsonl` —
/// and can never be created, extended, or renewed through the MCP surface.
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct Mandate {
    pub id: String,
    /// Scope the mandate covers: an exact scope name, or a prefix wildcard
    /// such as `project/*`.
    pub scope: String,
    pub access: Vec<Access>,
    /// Whether the holder may cause effects outside the memory store.
    /// The v0 gateway records this but has no external effects to gate.
    #[serde(default)]
    pub external_side_effects: bool,
    pub granted_at: DateTime<Utc>,
    /// Required. A mandate without an expiry is not a mandate.
    pub expires_at: DateTime<Utc>,
    #[serde(default)]
    pub revoked_at: Option<DateTime<Utc>>,
}

impl Mandate {
    pub fn is_active(&self, now: DateTime<Utc>) -> bool {
        self.revoked_at.is_none() && now < self.expires_at
    }

    pub fn covers(&self, scope: &str) -> bool {
        if let Some(prefix) = self.scope.strip_suffix("/*") {
            scope == prefix || scope.starts_with(&format!("{prefix}/"))
        } else {
            self.scope == scope
        }
    }
}

pub fn find_active(
    mandates: &[Mandate],
    scope: &str,
    access: Access,
    now: DateTime<Utc>,
) -> Option<Mandate> {
    mandates
        .iter()
        .find(|m| m.is_active(now) && m.covers(scope) && m.access.contains(&access))
        .cloned()
}

#[cfg(test)]
mod tests {
    use super::*;
    use chrono::Duration;

    fn mandate(scope: &str, expires_in: i64, revoked: bool) -> Mandate {
        let now = Utc::now();
        Mandate {
            id: "m-test".into(),
            scope: scope.into(),
            access: vec![Access::Write],
            external_side_effects: false,
            granted_at: now,
            expires_at: now + Duration::seconds(expires_in),
            revoked_at: revoked.then_some(now),
        }
    }

    #[test]
    fn expired_mandate_is_inactive() {
        let m = mandate("notes", -1, false);
        assert!(!m.is_active(Utc::now()));
    }

    #[test]
    fn revoked_mandate_is_inactive() {
        let m = mandate("notes", 3600, true);
        assert!(!m.is_active(Utc::now()));
    }

    #[test]
    fn wildcard_covers_children_but_not_siblings() {
        let m = mandate("project/*", 3600, false);
        assert!(m.covers("project"));
        assert!(m.covers("project/alpha"));
        assert!(!m.covers("projects"));
        assert!(!m.covers("other"));
    }

    #[test]
    fn exact_scope_does_not_cover_children() {
        let m = mandate("notes", 3600, false);
        assert!(m.covers("notes"));
        assert!(!m.covers("notes/private"));
    }

    #[test]
    fn no_matching_mandate_yields_none() {
        let ms = vec![mandate("notes", 3600, false)];
        assert!(find_active(&ms, "other", Access::Write, Utc::now()).is_none());
        assert!(find_active(&ms, "notes", Access::Read, Utc::now()).is_none());
        assert!(find_active(&ms, "notes", Access::Write, Utc::now()).is_some());
    }
}
