//! `VAL`: input validation.

codes! {
    VAL0001 {
        title: "Invalid input",
        message: "Invalid fields: {names}",
        fix: "Fix each field listed in `fields`: each one has its own code and message.",
        explanation: r#"
The request reached a handler, but its body or query string does not satisfy the `Input`
it declares. The answer is `422` and the handler is not called. `fields` holds every field
that did not pass, each with its own code, so that all of them can be fixed at once:

- `VAL0004`: a required field is missing;
- `VAL0005`: a value has the wrong type;
- `VAL0006`: a value breaks a rule (`min`, `max`, `length`, `email`, `refuse`…);
- `VAL0007`: a field is not declared by the `Input`.

Each field also says which rule failed, as data, so that an app can show its own text in
another language instead of the English `message`:

    "fields": {"password": {"code": "VAL0006", "rule": "length",
        "params": {"min": 8, "max": 128, "unit": "characters"},
        "message": "must have from 8 to 128 characters"}}

`rule` and `params` are as stable as the codes: a rule or a param is added, never renamed.
`VAL0006` lists them all. `params` is always there, empty when the rule has none; a value of
the request is never in it. The generated client takes the app's messages with
`configure({ messages })`: a field is keyed by `rule`, any other error by `code`, and its
`params` hold the arguments of its message.

The same rules run in the browser, generated from the same `Input`, so a form usually shows
these messages before sending anything, with the same `rule` and `params`.
"#,
    }
    VAL0002 {
        title: "Invalid JSON body",
        message: "The request body is not a JSON object: {cause}",
        fix: "Send a JSON object, such as `{\"quantity\": 2}`, with `Content-Type: application/json`.",
        explanation: r#"
The route reads a JSON body (`Body<T>`), which must be one JSON object whose keys are the
fields of the `Input`. Either the bytes received are not valid JSON, and the cause gives the
line and column where reading stopped, or they are valid JSON of another kind (a list, a
string…). The answer is `400`.
"#,
    }
    VAL0003 {
        title: "Unsupported content type",
        message: "The request body must be {expected}, not `{content_type}`",
        fix: "Send the body as {expected}, with that `Content-Type` header.",
        explanation: r#"
A route reads its body (`Body<T>`) as JSON, or as `multipart/form-data` when its `Input` has
`File` fields, and the request declares another content type. The answer is `415`. The
generated client always sends the format the route expects.
"#,
    }
    VAL0004 {
        title: "Missing field",
        message: "is required",
        fix: "Send the field. If it is optional by nature, declare it as `Option<T>` or give it a `default` in the `Input`.",
        explanation: r#"
A field of the `Input` is absent from the body or the query string, or is `null`, and the
`Input` neither marks it optional (`Option<T>`) nor gives it a default. It appears in
`fields` of a `VAL0001` error. Its rule is `required`, with no params.
"#,
    }
    VAL0005 {
        title: "Wrong type",
        message: "must be {expected}, not {found}",
        fix: "Send a value of the type the message names, such as a number without quotes for an integer.",
        explanation: r#"
A field of the `Input` is present, but its value cannot be read as the declared type: text
for an integer, an object for a string, a number too large for its type. In a query string
every value is text, and numbers and booleans are read from it. It appears in `fields` of a
`VAL0001` error.

Its rule is `type`, with the params `expected` and `found`, kinds that do not change with the
wording of the message: `text`, `integer`, `number`, `boolean`, `list`, `object`, `null`, and
for a value of another type `date`, `date_time`, `time`, `id`, `enum`, `point`, `polygon`,
`file`, or `value` for a field that cannot be cleared. In a list, `item` is the position of the
wrong item from 1 and `expected` and `found` are about it; in an object, `key` is its key.
`found` says the kind of what was received, never the value.
"#,
    }
    VAL0006 {
        title: "Rule not met",
        message: "{rule}",
        fix: "Send a value that satisfies the rule the message states, or change the rule on the `Input` if it is wrong.",
        explanation: r#"
A field has the right type, but breaks a rule declared on the `Input`: `min`, `max`,
`length`, `email`, `url`, `one_of`, `refuse` or `at_least_one`. The message states the rule and
its bound (`must be at most 100`), or is the message the rule declares: `refuse(ends_with("@gmail.com"),
message = "must be a work address")` gives `must be a work address`: the message continues
the field's name. It appears in `fields` of a `VAL0001` error.

`#[input(at_least_one(url, content))]`, on the `Input`, requires one of several optional
fields: when none is given (absent, `null`, `""` or an empty list; whitespace counts as a
value), each of them that has no other error says `is required unless `content` is given`,
naming the others.

The field says which rule failed in `rule`, with its `params`, which an app shows in its own
words. The names are stable (added, never renamed), and the generated client has the same:

    min                 {min}: a number
    max                 {max}: a number
    length              {min?, max?, unit}: numbers, and `characters` or `items`
    email, url          {}
    one_of              {values}: the allowed texts
    at_least_one        {fields}: the wire names of the group of fields, one of which
                        must be given; on each of them
    refuse              {by, values}: `equals`, `starts_with`, `ends_with` or `contains`,
                        and the texts; `message` is the app's own text, which is its key
    references          {parent}: the model of the row the id must be of (`DB0028`)
    check               {check}: the SQL of the column's `check` (`DB0030`)
    conflicts_with      {other}: `page` with `cursor`
    wrong_page_mode     {}: a `page` on a list with a cursor, or a `cursor` on a numbered one
    invalid_cursor      {}

Other rules come under other codes of a field: `required` (`VAL0004`), `type` (`VAL0005`),
`unknown_field` (`VAL0007`), `invalid_geometry` (`VAL0009`), `unique` (`DB0027`), and, from the
generated client before a file is sent, `file_size`, `file_type` and `file_count` (`FILE0001`
to `FILE0003`).
"#,
    }
    VAL0007 {
        title: "Unknown field",
        message: "is not a field of this input{suggestion}",
        fix: "Remove the field, or fix its name: the message suggests the closest declared one. If the input comes from a third party that adds fields, mark it `#[input(allow_unknown_fields)]`.",
        explanation: r#"
The body or the query string has a field that the `Input` does not declare. It is rejected
rather than ignored, so that a typo (`quantiy`) never passes silently while the real field
takes its default. The message suggests the closest declared name when there is one. It
appears in `fields` of a `VAL0001` error. Its rule is `unknown_field`, with the param
`closest` when there is a close name.

An `Input` that describes a payload sent by someone else, such as a webhook, accepts
unknown fields with `#[input(allow_unknown_fields)]`: they are ignored.
"#,
    }
    VAL0008 {
        title: "Text is not a JSON object",
        message: "The text is not a JSON object: {cause}",
        fix: "Give `from_json_text` one JSON object whose keys are the fields of the `Input`, such as `{\"quantity\": 2}`.",
        explanation: r#"
`Input::from_json_text(text)` reads JSON text kept by the app, such as a webhook's payload
or a value stored as text, as an `Input`. Either the text is not valid JSON, and the cause
gives the line and column where reading stopped, or it is valid JSON of another kind (a
list, a string…). The answer is `422`. Fields that do not pass are a `VAL0001`, as for a
request's body.
"#,
    }
    VAL0009 {
        title: "Not a valid place or area",
        message: "{reason}",
        fix: "Send GeoJSON the way a map library writes it: a `Point` is `{\"type\": \"Point\", \"coordinates\": [longitude, latitude]}` (longitude first, in degrees: -180 to 180, then -90 to 90); a `Polygon` or `MultiPolygon` has closed rings of at least four positions, the last one the first.",
        explanation: r#"
A field of type `Point` or `Polygon` holds a place or an area on Earth in WGS84, read from
GeoJSON: a request's body, `Point::from_geojson(text)`, or `Polygon::from_geojson(text)`. The
value is an object of the right kind, but it is not a valid place or area: a latitude beyond
90 degrees or a longitude beyond 180, a position of fewer than two numbers, a ring that is
not closed or has fewer than four positions, or a polygon without a ring. `Point::lat_lon`
and `Polygon::new` refuse the same values. Over HTTP it appears in `fields` of a `VAL0001`
error, with the message saying what is wrong; elsewhere it is a `422`. Its rule is
`invalid_geometry`, with the param `reason`: the same English text as the message, which is not
translatable yet.

GeoJSON writes a position as `[longitude, latitude]`, the other way round from how places are
spoken: a point of Paris is `[2.35, 48.85]`. Only WGS84 is read: coordinates of another
system (Lambert 93, Web Mercator) are converted before they reach Balise. Balise checks the
shape of the geometry, not that it is simple: a polygon that crosses itself is stored as it is.
"#,
    }
    VAL0010 {
        title: "Text is not JSON",
        message: "The text is not valid JSON: {cause}",
        fix: "Give `JsonValue::parse` JSON text: an object, a list, a string, a number, `true`, `false` or `null`, with its quotes and brackets closed. To read an object as an `Input`, use `from_json_text`.",
        explanation: r#"
`JsonValue::parse(text)` reads JSON text kept by the app, such as a raw answer stored as text,
as a `JsonValue`. Any JSON value is accepted as the root: an object, a list, a scalar. The
text is not valid JSON, and the cause gives the line and column where reading stopped. The
answer is `422`.

An answer of another service is read by `.json::<JsonValue>()`, whose failure is `UPS0004`.
"#,
    }
}
