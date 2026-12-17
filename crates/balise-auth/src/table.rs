//! The tables of the module: sessions, failed sign-ins, devices and the tokens of links. Models of Balise's,
//! registered as the app's models are, so that the migrations create them. The app never
//! reads them.

use balise_core::shape::{Shape, Shaped, Stored};
use balise_orm::{FieldInfo, IndexInfo, ModelInfo, Ownership};

pub(crate) const TABLE: &str = "balise_sessions";
pub(crate) const FAILURES: &str = "balise_sign_in_failures";
pub(crate) const DEVICES: &str = "balise_devices";
pub(crate) const TOKENS: &str = "balise_auth_tokens";

balise_orm::__register_model!(
    SESSIONS,
    ModelInfo {
        name: "BaliseSession",
        table: TABLE,
        prefix: "session",
        ownership: Ownership::Public,
        fields: session_fields,
        indexes: &[
            IndexInfo {
                columns: &["token_hash"],
                unique: true,
                when: &[],
            },
            IndexInfo {
                columns: &["user_id"],
                unique: false,
                when: &[],
            },
        ],
        file: "balise-auth",
        line: 0,
        expected_rows: None,
    }
);

balise_orm::__register_model!(
    SIGN_IN_FAILURES,
    ModelInfo {
        name: "BaliseSignInFailure",
        table: FAILURES,
        prefix: "sign_in_failure",
        ownership: Ownership::Public,
        fields: failure_fields,
        indexes: &[
            IndexInfo {
                columns: &["identifier_hash", "at"],
                unique: false,
                when: &[],
            },
            IndexInfo {
                columns: &["at"],
                unique: false,
                when: &[],
            },
        ],
        file: "balise-auth",
        line: 0,
        expected_rows: None,
    }
);

balise_orm::__register_model!(
    DEVICES_MODEL,
    ModelInfo {
        name: "BaliseDevice",
        table: DEVICES,
        prefix: "device",
        ownership: Ownership::Public,
        fields: device_fields,
        indexes: &[
            IndexInfo {
                columns: &["token_hash"],
                unique: true,
                when: &[],
            },
            IndexInfo {
                columns: &["user_id"],
                unique: false,
                when: &[],
            },
        ],
        file: "balise-auth",
        line: 0,
        expected_rows: None,
    }
);

balise_orm::__register_model!(
    TOKENS_MODEL,
    ModelInfo {
        name: "BaliseAuthToken",
        table: TOKENS,
        prefix: "auth_token",
        ownership: Ownership::Public,
        fields: token_fields,
        indexes: &[
            IndexInfo {
                columns: &["token_hash"],
                unique: true,
                when: &[],
            },
            IndexInfo {
                columns: &["user_id", "purpose"],
                unique: false,
                when: &[],
            },
        ],
        file: "balise-auth",
        line: 0,
        expected_rows: None,
    }
);

fn field(name: &'static str, shape: Shape) -> FieldInfo {
    FieldInfo {
        name,
        column: name,
        shape,
        rules: &[],
        default: None,
        on_delete: None,
        check: None,
        constraint: None,
        sql_type: None,
    }
}

fn session_fields() -> Vec<FieldInfo> {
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

/// A sign-in refused: for an identifier, whether an account has it or not.
fn failure_fields() -> Vec<FieldInfo> {
    vec![
        field(
            "id",
            Shape::Id {
                prefix: "sign_in_failure",
            },
        ),
        // The SHA-256 of the identifier tried: not the identifier, which may be a password
        // typed in the wrong field.
        field("identifier_hash", Shape::Text),
        // The device it came from, when it signed in to this account before: it keeps a
        // count of its own.
        field("device_hash", Shape::Optional(Box::new(Shape::Text))),
        field("at", Shape::DateTime),
    ]
}

/// A browser that signed in to an account: its cookie's hash, and the account's id.
fn device_fields() -> Vec<FieldInfo> {
    vec![
        field("id", Shape::Id { prefix: "device" }),
        field("token_hash", Shape::Text),
        field("user_id", Shape::Text),
        field("created_at", Shape::DateTime),
    ]
}

/// The token of a link of a mail, for one user and one purpose: its hash, as for sessions.
fn token_fields() -> Vec<FieldInfo> {
    vec![
        field(
            "id",
            Shape::Id {
                prefix: "auth_token",
            },
        ),
        field("token_hash", Shape::Text),
        field("user_id", Shape::Text),
        // `confirm_email` or `reset_password`.
        field("purpose", Shape::Text),
        field("created_at", Shape::DateTime),
    ]
}

/// A new row's id, in the module's tables.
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
