//! The settings of the optional modules `auth`, `mail` and `http`: their keys, how each is
//! read, and the values the running app reads back.
//!
//! They live here, apart from the modules, so that the CLI knows them as the app does
//! without building what the modules need (TLS, SMTP, password hashing). A module registers
//! nothing itself: it reads its settings through its own `settings` module, which re-exports
//! this crate's. A new module that registers settings declares them here.

pub mod auth;
pub mod http;
pub mod jobs;
pub mod mail;
