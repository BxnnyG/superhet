//! AIS extras over REST (ADR-0039, `docs/plugins-ais.md`): the "seen before" statistics of one
//! vessel, a local query over the decoder history.
//!
//! ```text
//! GET /api/v1/ais/history?mmsi=244670316   first/last heard, how often, under which names
//! ```

use axum::{
    Extension, Router,
    extract::{Query, State},
    http::StatusCode,
    response::Response,
    routing::get,
};
use serde::Deserialize;
use serde_json::json;
use superhet_db::{PgPool, ais};

use crate::access::Principal;
use crate::device_access::{Need, Subject};
use crate::devices::{DevicesState, failure, json};

/// Shared state of the AIS routes.
#[derive(Clone)]
pub struct AisState {
    devices: DevicesState,
    db: Option<PgPool>,
}

impl AisState {
    /// Create the state from the device routes' state (device policies) and the database.
    #[must_use]
    pub fn new(devices: DevicesState, db: Option<PgPool>) -> Self {
        Self { devices, db }
    }
}

/// Routes of the AIS extras, behind the access middleware.
pub fn router(state: AisState) -> Router {
    Router::new()
        .route("/api/v1/ais/history", get(history))
        .with_state(state)
}

#[derive(Deserialize)]
struct HistoryQuery {
    #[serde(default)]
    mmsi: String,
}

/// An MMSI is nine digits; a few station kinds (SAR aircraft, some AtoN) still are.
fn parse_mmsi(raw: &str) -> Option<u32> {
    let raw = raw.trim();
    if raw.is_empty() || raw.len() > 9 || !raw.bytes().all(|b| b.is_ascii_digit()) {
        return None;
    }
    raw.parse::<u32>().ok().filter(|m| *m > 0)
}

/// `GET /api/v1/ais/history?mmsi=` - when a vessel was first and last heard, how often and under
/// which names, from the decoder history of the devices the caller may see (a local query; the
/// history is kept for `SUPERHET_EVENT_RETENTION_DAYS`).
async fn history(
    State(state): State<AisState>,
    Extension(principal): Extension<Principal>,
    Query(q): Query<HistoryQuery>,
) -> Response {
    let result = async {
        let Some(mmsi) = parse_mmsi(&q.mmsi) else {
            return Err(Box::new(failure(
                StatusCode::BAD_REQUEST,
                "invalid",
                "mmsi must be up to nine digits",
            )));
        };
        let Some(pool) = state.db.as_ref() else {
            return Err(Box::new(failure(
                StatusCode::SERVICE_UNAVAILABLE,
                "unavailable",
                "no database",
            )));
        };
        let denied = state
            .devices
            .auth
            .device_policies()
            .denied(&Subject::from(&principal), Need::View)
            .await
            .map_err(|_| {
                Box::new(failure(
                    StatusCode::SERVICE_UNAVAILABLE,
                    "unavailable",
                    "device policy unavailable",
                ))
            })?;
        let seen = ais::vessel_history(pool, mmsi, &denied)
            .await
            .map_err(|e| {
                tracing::error!(err = %e, "ais database error");
                Box::new(failure(
                    StatusCode::INTERNAL_SERVER_ERROR,
                    "internal",
                    "database error",
                ))
            })?;
        let body = match seen {
            None => json!({"v": 1, "seen": false}),
            Some(h) => json!({
                "v": 1,
                "seen": true,
                "events": h.events,
                "days": h.days,
                "first_ms": h.first_ms,
                "last_ms": h.last_ms,
                "names": h.names.iter().map(|n| json!({
                    "name": n.name, "events": n.events, "last_ms": n.last_ms,
                })).collect::<Vec<_>>(),
            }),
        };
        Ok::<_, Box<Response>>(json(StatusCode::OK, body.to_string()))
    }
    .await;
    result.unwrap_or_else(|r| *r)
}

#[cfg(test)]
mod tests {
    use super::parse_mmsi;

    #[test]
    fn mmsi_is_digits_only() {
        assert_eq!(parse_mmsi("244670316"), Some(244_670_316));
        assert_eq!(parse_mmsi(" 2766 "), Some(2766));
        assert_eq!(parse_mmsi("0"), None);
        assert_eq!(parse_mmsi(""), None);
        assert_eq!(parse_mmsi("1234567890"), None);
        assert_eq!(parse_mmsi("24467031x"), None);
        assert_eq!(parse_mmsi("-24467031"), None);
    }
}
