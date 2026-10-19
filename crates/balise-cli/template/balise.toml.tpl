# Balise configuration. Secrets never go here: they come from environment variables.
# Every setting and its default: `balise explain config`.
{{#if postgres}}
# The database engine. Its URL is a secret, from `DATABASE_URL`: `balise dev` sets it.
database = "postgres"
{{/if}}{{#if sqlite}}
# The database engine: a file in `storage/`, or where `DATABASE_URL=sqlite://…` says.
database = "sqlite"
{{/if}}
[env.dev]
log.level = "debug"
