//! Routing, extractors, errors, logs and configuration.

pub mod body;
pub mod config;
#[cfg(feature = "dev")]
pub mod describe;
pub mod document;
pub mod enums;
pub mod error;
pub mod error_codes;
pub mod event;
pub mod extract;
#[cfg(feature = "fake")]
pub mod fake;
pub mod file;
pub mod handler;
pub mod index;
pub mod input;
pub mod journal;
pub mod json;
pub mod limits;
pub mod log;
#[cfg(feature = "runtime")]
mod multipart;
pub mod output;
pub mod page;
pub mod panic;
pub mod registry;
pub mod response;
pub mod router;
pub mod shape;
pub mod state;
pub mod task;
pub mod text;
pub mod time;
#[cfg(feature = "fake")]
pub mod wire;
