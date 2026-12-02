[package]
name = "{{name}}"
version = "0.1.0"
edition = "2024"
publish = false

[dependencies]
balise = {{balise_dependency}}

# For `cargo test` only: `#[balise::test]`, the database of each test, the factories.
[dev-dependencies]
balise = {{balise_test_dependency}}

# Enabled by `balise dev`. A release build never has it.
[features]
dev = ["balise/dev"]

[lints.rust]
deprecated = "deny"

# Checked by `balise check`, which runs clippy; `clippy.toml` lists what is disallowed.
[lints.clippy]
await_holding_lock = "deny"
disallowed_types = "deny"
disallowed_macros = "deny"
disallowed_methods = "deny"
# Two indexes of a model share columns: `#[index(shop, created_at)]` and `#[index(created_at)]`.
duplicated_attributes = "allow"

# Fast edit-compile loop: dependencies optimized once, your code compiled quickly.
[profile.dev]
debug = "line-tables-only"

[profile.dev.package."*"]
opt-level = 2
debug = false
