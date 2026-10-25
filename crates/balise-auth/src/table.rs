//! The table of sessions, `balise_sessions`: a model of Balise's, registered as the app's
//! models are, so that the migrations create it. The app never reads it.

use balise_core::shape::{Shape, Shaped, Stored};
use balise_orm::{FieldInfo, IndexInfo, ModelInfo, Ownership};

pub(crate) const TABLE: &str = "balise_sessions";

balise_orm::__register_model!(
    SESSIONS,
    ModelInfo {
        name: "BaliseSession",
        table: TABLE,
        prefix: "session",
        ownership: Ownership::Public,
        fields,
        indexes: &[
            IndexInfo {
                columns: &["token_hash"],
                unique: true,
            },
            IndexInfo {
                columns: &["user_id"],
                unique: false,
            },
        ],
        file: "balise-auth",
        line: 0,
    }
);

fn fields() -> Vec<FieldInfo> {
    let field = |name: &'static str, shape: Shape| FieldInfo {
        name,
        column: name,
        shape,
        rules: &[],
        default: None,
        on_delete: None,
        check: None,
        constraint: None,
        sql_type: None,
    };
    vec![
        field("id", Shape::Id { prefix: "session" }),
        // The SHA-256 of the cookie's token, in hexadecimal: the token itself is never kept.
        field("token_hash", Shape::Text),
        // The user's id, as the path of a route writes it.
        field("user_id", Shape::Text),
        field("created_at", Shape::DateTime),
        // Written at most once an hour: not at each request.
        field("last_seen_at", Shape::DateTime),
    ]
}

/// A new session's id.
pub(crate) struct RowId(u128);

impl RowId {
    pub(crate) fn new() -> RowId {
        RowId(uuid::Uuid::now_v7().as_u128())
    }
}

impl Shaped for RowId {
    fn shape() -> Shape {
        Shape::Id { prefix: "session" }
    }
    fn store(&self) -> Stored {
        Stored::Uuid(self.0)
    }
    fn load(value: Stored) -> Result<RowId, String> {
        match value {
            Stored::Uuid(id) => Ok(RowId(id)),
            other => Err(format!("{}, not an id", other.kind())),
        }
    }
}
