//! The `mail` module: mails refused when sent, and those the mail server did not take.

codes! {
    MAIL0001 {
        title: "Not an email address",
        message: "`{address}` is not an email address: the mail is not sent",
        fix: "Send to an address checked before: give the field it comes from the rule `email`, `#[field(email)]`, and the API refuses it with a `422`.",
        explanation: r#"
`mailer.send()` checks the address of a mail with the rule `email` of inputs: one `@`, text
on both sides, a dot in the domain, no space. Whether the address exists is only known by
sending to it: the mail server says so later, `MAIL0003`.

An address that reaches `send` unchecked comes from the code: the field of the `Input` it
was read from lacks its rule, and the client could have been told before.
"#,
    }
    MAIL0002 {
        title: "A mail not sent yet",
        message: "The mail `{message_id}` to `{to}` was not sent: {cause}; tried again in {wait}",
        fix: "Nothing to fix when the mail server was out for a moment. When it lasts, check that `mail.smtp_url` reaches it, with its port and its credentials.",
        explanation: r#"
Mails are written to the outbox, `balise_outbox`, in the transaction of the request that
sends them, and a worker of the app sends them. When the mail server does not answer, or
answers that it cannot take the mail now, the mail is tried again later: after a minute,
then twice as long each time, up to six hours, `mail.max_attempts` times in all (10 by
default). It is sent at least once, with the same `Message-ID` each time.
"#,
    }
    MAIL0003 {
        title: "A mail given up",
        message: "The mail `{message_id}` to `{to}` was not sent after {attempts} attempt(s): {cause}",
        fix: "Read the cause: an address the mail server refuses is not tried again; a sender it refuses is `mail.from`. The mail stays in `balise_outbox`, with its error.",
        explanation: r#"
A mail the mail server refuses for good (an address that does not exist, a sender it does
not accept) is not tried again; nor is one still not sent after `mail.max_attempts`
attempts. It stays in the outbox, `balise_outbox`, with `failed_at` and its error, for what
went wrong to be read.
"#,
    }
    MAIL0004 {
        title: "Mail not set up for production",
        message: "Mails cannot be sent in production: {missing} not set",
        fix: "Set the mail server's URL in the variable `BALISE_MAIL_SMTP_URL` (or `SMTP_URL`), `smtps://user:password@smtp.example.com:465`, and the sender in `balise.toml`, `[mail] from = \"Shop <no-reply@example.com>\"`.",
        explanation: r#"
In dev and tests, mails are captured, never sent. In production, they go to a mail server
over SMTP: the app refuses to start without its URL, `mail.smtp_url`, a secret given by a
variable, and the sender of its mails, `mail.from`. `smtps://` is TLS from the start (port
465); `smtp://` upgrades with STARTTLS (port 587), and refuses a server that cannot,
unless the URL ends with `?tls=none`, for a relay on the same machine.
"#,
    }
}
