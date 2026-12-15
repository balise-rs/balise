//! `FILE`: uploads, from the multipart body to storage.

codes! {
    FILE0001 {
        title: "File too large",
        message: "`{field}` is larger than its limit of {limit}",
        fix: "Send a file of at most {limit}. If larger files are expected, raise `max_size` on the field in its `Input`.",
        explanation: r#"
Each `File` field declares its `max_size`. Balise counts the bytes while the file is
written to disk and stops as soon as the limit is passed: the rest is never read, and the
part already written is deleted. The answer is `413`.

The generated TypeScript client knows the limit and rejects a file that is too large
before sending it, so this error usually comes from another client. If the field is meant
to receive larger files, raise `max_size` in the `Input`: the route's body limit and
timeout follow it.

The error says `params`: `field` and `limit` (a size, `500 KB`), the arguments of its message. The
generated client refuses the file the same way, as a field error with the rule `file_size`.
"#,
    }
    FILE0002 {
        title: "Wrong file type",
        message: "`{field}` must be {expected}; its content is {found}",
        fix: "Send a file of one of the declared types. If this type should be accepted, add it to `types(…)` on the field in its `Input`.",
        explanation: r#"
Each `File` field declares the types it accepts. Balise checks the file's content, its
first bytes, not the name or the `Content-Type` the client sent, which anyone can set. A
text type (`text/csv`, `text/plain`, `application/json`) is checked as valid UTF-8 text.
The answer is `415`.

`File::content_type()` gives the type that matched, never the one the client claimed.

The error says `params`: `field`, `expected` and `found`, the arguments of its message. The
generated client refuses a file of another type the same way, as a field error with the rule
`file_type`.
"#,
    }
    FILE0003 {
        title: "Too many files",
        message: "`{field}` takes at most {max} file(s)",
        fix: "Send at most {max} file(s) in `{field}`. If more are expected, raise `max_count` on the field in its `Input`.",
        explanation: r#"
A `Vec<File>` field declares `max_count`, and a `File` or `Option<File>` field takes one
file. Balise stops reading at the first file over the count, so that the route's body
limit, computed from the declared sizes and counts, holds. The answer is `413`.

The error says `params`: `field` and `max`, the arguments of its message. The generated
client refuses the files the same way, as a field error with the rule `file_count`.
"#,
    }
    FILE0004 {
        title: "Malformed multipart body",
        message: "The request body is not valid multipart/form-data: {reason}",
        fix: "Send the body as `multipart/form-data`, as browsers and `FormData` do; never build it by hand.",
        explanation: r#"
A route whose `Input` has `File` fields reads its body as `multipart/form-data`: a boundary
declared in the `Content-Type` header, then one part per field, each with its own headers.
The body did not follow that format: the boundary is missing, a part has no name, the body
ends before its last boundary… The answer is `400`.

Browsers, `FormData` in JavaScript and the generated client always produce valid bodies.
"#,
    }
    FILE0005 {
        title: "Cannot write file",
        message: "Cannot write {what}: {cause}",
        fix: "Check that `storage.dir` exists or can be created, that the app's user can write to it, and that the disk is not full.",
        explanation: r#"
Uploaded files are written to `<storage.dir>/.uploads` while they arrive, then moved into
`storage.dir` by `File::store`. Writing failed: the folder cannot be created, the app's user
has no permission, or the disk is full. The answer is `500`.

In a container, `storage.dir` is usually a mounted volume: without one, stored files are
lost when the container is replaced.
"#,
    }
    FILE0006 {
        title: "Invalid storage folder",
        message: "`{folder}` is not a valid storage folder",
        fix: "Pass a relative folder name, such as `\"videos\"` or `\"shops/logos\"`: lowercase letters, digits, `-`, `_`, and `/` between names.",
        explanation: r#"
`File::store(folder)` moves the file into `storage.dir/<folder>`, under a name Balise
generates. The folder is part of the application's code, never of the request: it is a
relative path made of simple names, so that it cannot leave `storage.dir`.
"#,
    }
    FILE0007 {
        title: "Stored file missing",
        message: "The stored file `{path}` is not in `storage.dir` ({dir})",
        fix: "Mount the volume that holds `storage.dir`, or set `storage.dir` to where the files are; a row whose file was deleted by hand needs a new file or none.",
        explanation: r#"
A `StoredFile` column holds the path of a file within `storage.dir`. The row exists, but the
file does not: `storage.dir` points to another folder than the one the file was stored in,
the volume that holds it is not mounted in this container, or the file was deleted outside
the app. The answer is `500`: the data is inconsistent, not missing.

A model without a file has `Option<StoredFile>` set to `None`, and its route answers
`404` itself. `StoredFile::delete` removes the file; the row is updated after it.
"#,
    }
    FILE0008 {
        title: "Cannot read file",
        message: "Cannot read {what}: {cause}",
        fix: "Check that the app's user can read and write `storage.dir` and the files in it.",
        explanation: r#"
Reading or deleting a file of `storage.dir` failed for another reason than its absence: the
app's user has no permission on it, or the disk returned an error. The answer is `500`.

In a container, the volume of `storage.dir` must be writable by the user the app runs as,
`65532` in the image `balise build` makes.
"#,
    }
    FILE0009 {
        title: "Bytes are not an accepted type",
        message: "The bytes for `{folder}` are {found}; the accepted types are {expected}",
        fix: "Check what the bytes are: a service that answers an error page, or another kind of file, with a `200`, gives text where an image was expected, so check the URL and the service's answer. If this type should be accepted, add it to the `types` given to `StoredFile::from_bytes`.",
        explanation: r#"
`StoredFile::from_bytes(folder, bytes, types)` keeps bytes the app holds, such as a file
downloaded with `Http`, only if they are one of `types`. As for a `File` field, Balise checks
the content, its first bytes, not the `Content-Type` of the answer or the name of the file,
which anyone can set. A text type (`text/csv`, `text/plain`, `application/json`) is checked
as valid UTF-8 text. Nothing is written when the check fails. In a request the answer is
`500`: the bytes are the app's, not the user's.
"#,
    }
    FILE0010 {
        title: "Unknown file type",
        message: "`{type}` is not a type Balise recognizes",
        fix: "Give `StoredFile::from_bytes` types Balise recognizes by content, such as `image/jpeg`, `image/png`, `image/webp` or `application/pdf`; `balise explain FILE0002` lists how a type is checked.",
        explanation: r#"
`types` names the types that `StoredFile::from_bytes` accepts. Balise recognizes a file by
its content, so it only accepts the types it knows how to check: images, documents,
archives, audio, video and text (`text/plain`, `text/csv`, `text/markdown`,
`application/json`). A type outside that list, or one misspelled, is a mistake in the
code, so the answer is `500`.
"#,
    }
    FILE0011 {
        title: "File not removed yet",
        message: "`{path}` could not be removed from `storage.dir`: {cause}; {next}",
        fix: "Check that the app's user can write `storage.dir` and the folders in it: the file is removed at the next attempt, nothing else to do.",
        explanation: r#"
A file of a row deleted, or removed with `StoredFile::delete()`, is not removed before the
request commits: its path is written to the table `balise_file_trash` in the request's
transaction, and a worker removes the file once the transaction is committed. A rollback
keeps both the row and the file; a crash after the commit leaves the path in the trash, and
the next worker removes the file.

This warning means that the removal itself failed: the app's user has no permission on the
file or its folder, or the disk returned an error. The path stays in the trash and is tried
again, after a minute, then twice as long each time, up to six hours; after
`10` attempts it stays in the table with its error and `failed_at`, and nothing tries it
again. A file already gone is no error.

Without the `orm` module, the file is removed from memory once the request succeeds, and a
failure is logged here without a new attempt.
"#,
    }
}
