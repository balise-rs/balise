//! The datasets of the dev database, written with the factories (`Order::fake()`). Dev and
//! test builds only: `main.rs` declares this module for them. `balise seed <name>` empties
//! the dev database and loads one; `balise dev` loads `dev` in a new database.

mod dev;
