# Balise configuration. Secrets never go here: they come from environment variables.
# Every setting and its default: `balise explain config`.

[env.dev]
log.level = "debug"
{{#if postgres}}
[database]
# Its URL is a secret, from `DATABASE_URL`: `balise dev` sets it.
engine = "postgres"
{{/if}}{{#if sqlite}}
[database]
# A file in `storage/`, or where `DATABASE_URL=sqlite://…` says.
engine = "sqlite"
{{/if}}{{#if mail}}
[mail]
# The sender of the app's mails, required in production; the mail server's URL is a secret,
# from `SMTP_URL`. In dev, mails are captured: `balise mails`.
# from = "{{name}} <no-reply@example.com>"
{{/if}}