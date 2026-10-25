//! What `balise check` finds in the front end: TypeScript's errors, when it depends on
//! TypeScript, and the calls to the API written by hand (`WEB0001`).

use std::path::Path;
use std::process::{Command, Stdio};
use std::time::SystemTime;

use balise_core::error_codes::{DEV0017, WEB0001, WEB0003};
use balise_ts::{Call, Declaration};

use super::diagnostic::{Diagnostic, Line, Severity};
use crate::frontend;

/// TypeScript's errors in the front end, after its packages are installed when they changed;
/// or, when it could not run, why. Without `pnpm` on this machine, it does not run.
pub fn typescript(
    root: &Path,
    declarations: &[Declaration],
    pnpm: bool,
) -> (Vec<Diagnostic>, Option<String>) {
    let dir = root.join("frontend");
    if !depends_on_typescript(&dir) {
        return (Vec::new(), None);
    }
    let not_run = |cause: &str| Some(format!("TypeScript was not run on the front end: {cause}"));
    let pnpm_run = |args: &[&str]| {
        Command::new("pnpm")
            .args(args)
            .current_dir(&dir)
            .stdin(Stdio::null())
            .output()
    };
    if !pnpm {
        return (
            Vec::new(),
            not_run(
                "pnpm is not installed on this machine: install Node, then pnpm (https://pnpm.io/installation)",
            ),
        );
    }
    if !installed(&dir) {
        let output = match pnpm_run(&["install"]) {
            Ok(output) => output,
            Err(error) => {
                return (
                    Vec::new(),
                    not_run(&format!("pnpm did not start ({error})")),
                );
            }
        };
        if !output.status.success() {
            let mut status = crate::dev::app::describe(output.status);
            let said = String::from_utf8_lossy(&output.stderr);
            let said = String::from_utf8_lossy(&output.stdout).to_string() + &said;
            if let Some(line) = said
                .lines()
                .map(str::trim)
                .find(|line| line.contains("ERR"))
            {
                status.push_str(&format!(": {line}"));
            }
            let mut diagnostic =
                Diagnostic::coded(Severity::Error, DEV0017, &[("status", &status)], &[]);
            diagnostic.file = Some("frontend/package.json".into());
            diagnostic.line = 1;
            diagnostic.column = 1;
            return (vec![diagnostic], None);
        }
    }
    let output = match pnpm_run(&["exec", "tsc", "--noEmit", "--pretty", "false"]) {
        Ok(output) => output,
        Err(error) => {
            return (
                Vec::new(),
                not_run(&format!("pnpm did not start ({error})")),
            );
        }
    };
    let out = String::from_utf8_lossy(&output.stdout);
    let mut found = parse(root, &out);
    for diagnostic in &mut found {
        explain_field(diagnostic, declarations);
    }
    if found.is_empty() && !output.status.success() {
        let stderr = String::from_utf8_lossy(&output.stderr);
        let said: Vec<&str> = stderr
            .lines()
            .chain(out.lines())
            .map(str::trim)
            .filter(|line| !line.is_empty())
            .take(3)
            .collect();
        let status = crate::dev::app::describe(output.status);
        return (
            Vec::new(),
            not_run(&format!("`tsc` failed, {status}: {}", said.join(" "))),
        );
    }
    (found, None)
}

/// Whether `frontend/package.json` depends on TypeScript.
fn depends_on_typescript(dir: &Path) -> bool {
    let Ok(text) = std::fs::read(dir.join("package.json")) else {
        return false;
    };
    let Ok(package) = balise_core::json::parse(&text) else {
        return false;
    };
    ["dependencies", "devDependencies"].iter().any(|list| {
        crate::value::get(&package, list)
            .is_some_and(|d| crate::value::get(d, "typescript").is_some())
    })
}

/// Whether the packages were installed since `package.json` and the lockfile last changed.
fn installed(dir: &Path) -> bool {
    let modified = |name: &str| -> Option<SystemTime> {
        std::fs::metadata(dir.join(name)).ok()?.modified().ok()
    };
    let packages = modified("package.json").max(modified("pnpm-lock.yaml"));
    modified("node_modules/.modules.yaml").is_some_and(|installed| Some(installed) >= packages)
}

/// The errors `tsc --pretty false` writes: `src/a.ts(3,21): error TS2339: …`, the lines
/// that follow indented being part of the message.
fn parse(root: &Path, out: &str) -> Vec<Diagnostic> {
    let mut found: Vec<Diagnostic> = Vec::new();
    for line in out.lines() {
        if line.starts_with(char::is_whitespace) {
            if let Some(last) = found.last_mut()
                && !line.trim().is_empty()
            {
                last.message.push('\n');
                last.message.push_str(line.trim_end());
            }
            continue;
        }
        let (place, rest) = match line.split_once("): ") {
            Some((place, rest)) if place.contains('(') => (Some(place), rest),
            _ => (None, line),
        };
        let Some((severity, rest)) = rest
            .strip_prefix("error ")
            .map(|rest| (Severity::Error, rest))
            .or_else(|| {
                rest.strip_prefix("warning ")
                    .map(|r| (Severity::Warning, r))
            })
        else {
            continue;
        };
        let Some((code, message)) = rest.split_once(": ") else {
            continue;
        };
        if !is_typescript_code(code) {
            continue;
        }
        let mut diagnostic = Diagnostic {
            severity,
            code: code.to_string(),
            message: message.to_string(),
            file: None,
            line: 0,
            column: 0,
            function: None,
            snippet: Vec::new(),
            label: None,
            fix: None,
            more: Some(format!("balise explain {code}")),
        };
        if let Some((file, at)) = place.and_then(|place| place.rsplit_once('(')) {
            let mut numbers = at.split(',').map(|n| n.parse::<usize>().unwrap_or(1));
            let file = format!("frontend/{}", file.replace('\\', "/"));
            diagnostic.line = numbers.next().unwrap_or(1);
            diagnostic.column = numbers.next().unwrap_or(1);
            diagnostic.snippet = snippet(root, &file, diagnostic.line, diagnostic.column, None);
            diagnostic.file = Some(file);
        }
        found.push(diagnostic);
    }
    found
}

/// `TS2339`.
pub fn is_typescript_code(code: &str) -> bool {
    code.strip_prefix("TS")
        .is_some_and(|n| (4..=5).contains(&n.len()) && n.chars().all(|c| c.is_ascii_digit()))
}

/// The line at `line` of `file`, underlined from `column` for `length` characters, or the
/// word there.
fn snippet(
    root: &Path,
    file: &str,
    line: usize,
    column: usize,
    length: Option<usize>,
) -> Vec<Line> {
    let Ok(text) = std::fs::read_to_string(root.join(file)) else {
        return Vec::new();
    };
    let Some(text) = text.lines().nth(line.saturating_sub(1)) else {
        return Vec::new();
    };
    let rest: String = text.chars().skip(column.saturating_sub(1)).collect();
    let word = rest
        .chars()
        .take_while(|c| c.is_alphanumeric() || *c == '_' || *c == '$')
        .count()
        .max(1);
    let length = length.unwrap_or(word).min(rest.chars().count().max(1));
    vec![Line {
        number: line,
        text: text.to_string(),
        start: column,
        end: column + length,
    }]
}

/// A field the client's types do not have, in TypeScript's words: what the type has, and
/// where its Rust type is, since the client follows it.
fn explain_field(diagnostic: &mut Diagnostic, declarations: &[Declaration]) {
    if !matches!(diagnostic.code.as_str(), "TS2339" | "TS2551" | "TS2353") {
        return;
    }
    let quoted: Vec<&str> = diagnostic.message.split('\'').skip(1).step_by(2).collect();
    let (Some(field), Some(ty)) = (quoted.first(), quoted.get(1)) else {
        return;
    };
    let Some(declared) = declarations.iter().find(|d| d.name == *ty) else {
        return;
    };
    diagnostic.fix = Some(format!(
        "`{ty}` has {}: the client follows the Rust type at {}. Use one of these fields; if the page needs `{field}`, add it to the Rust type, and `balise check` generates the client again.",
        match declared.fields.is_empty() {
            true => "no fields".to_string(),
            false => declared
                .fields
                .iter()
                .map(|f| format!("`{f}`"))
                .collect::<Vec<_>>()
                .join(", "),
        },
        declared.location,
    ));
}

/// `WEB0001`: each call to the API written by hand in the front end, with the route of the
/// client it reaches when one does; `WEB0003` for one allowed without a reason.
pub fn raw_calls(root: &Path, base: &str, calls: &[Call], hooks: bool) -> Vec<Diagnostic> {
    let mut found = Vec::new();
    for hand in frontend::hand_calls(root, base) {
        let raw = &hand.call;
        let mut diagnostic = match hand.allowed.as_deref() {
            Some("") => Diagnostic::coded(Severity::Error, WEB0003, &[], &[]),
            Some(_) => continue,
            None => {
                let route = frontend::route_of(calls, &raw.url, raw.method.as_deref());
                let how = match route {
                    Some(call) => how(call, hooks),
                    None => "each route is a function of its resource, `orders.list`; `balise introspect` lists them".to_string(),
                };
                Diagnostic::coded(
                    Severity::Error,
                    WEB0001,
                    &[("call", &raw.call), ("url", &raw.url.replace("{}", "${…}"))],
                    &[("how", &how)],
                )
            }
        };
        diagnostic.snippet = snippet(root, &hand.file, raw.line, raw.column, Some(raw.length));
        diagnostic.file = Some(hand.file);
        diagnostic.line = raw.line;
        diagnostic.column = raw.column;
        found.push(diagnostic);
    }
    found
}

/// How the route is called through the client: with the hooks of React when the client
/// has them.
fn how(call: &Call, hooks: bool) -> String {
    let route = format!("{}.{}", call.group, call.function);
    let params: Vec<String> = call
        .path
        .split('/')
        .filter_map(|s| s.strip_prefix('{')?.strip_suffix('}'))
        .map(balise_ts::camel)
        .collect();
    let mut args = Vec::new();
    if !params.is_empty() {
        args.push(format!("params: {{ {} }}", params.join(", ")));
    }
    let read = matches!(call.method.as_str(), "GET" | "HEAD");
    if matches!(call.method.as_str(), "POST" | "PUT" | "PATCH") {
        args.push("body".into());
    }
    let args = match args.is_empty() {
        true => String::new(),
        false => format!("{{ {} }}", args.join(", ")),
    };
    let direct = format!("`await {route}({args})`");
    match (hooks, read) {
        (false, _) => direct,
        (true, true) if args.is_empty() => {
            format!("`useQuery({route})` in a component, or {direct}")
        }
        (true, true) => format!("`useQuery({route}, {args})` in a component, or {direct}"),
        (true, false) => format!(
            "`useMutation({route})` in a component (`useForm({route})` for a form), or {direct}"
        ),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn typescript_errors_are_read() {
        let out = "src/a.ts(3,21): error TS2339: Property 'unitPrice' does not exist on type 'OrderView'.\n\
                   src/b.tsx(4,7): error TS2322: Type '{ a: number; }' is not assignable to type 'B'.\n  \
                   Object literal may only specify known properties.\n\
                   error TS5083: Cannot read file 'tsconfig.json'.\n\
                   Found 3 errors.\n";
        let found = parse(Path::new("/nowhere"), out);
        let shown: Vec<(&str, Option<&str>, usize, usize)> = found
            .iter()
            .map(|d| (d.code.as_str(), d.file.as_deref(), d.line, d.column))
            .collect();
        assert_eq!(
            shown,
            [
                ("TS2339", Some("frontend/src/a.ts"), 3, 21),
                ("TS2322", Some("frontend/src/b.tsx"), 4, 7),
                ("TS5083", None, 0, 0),
            ]
        );
        assert!(
            found[1]
                .message
                .ends_with("\n  Object literal may only specify known properties.")
        );
        assert_eq!(found[0].more.as_deref(), Some("balise explain TS2339"));
    }

    #[test]
    fn a_field_the_client_lacks_points_to_the_rust_type() {
        let declarations = [Declaration {
            name: "OrderView".into(),
            fields: vec!["id".into(), "unitPriceCents".into()],
            location: "src/orders/mod.rs:40".into(),
        }];
        let mut diagnostic = parse(
            Path::new("/nowhere"),
            "src/a.ts(3,21): error TS2339: Property 'unitPrice' does not exist on type 'OrderView'.\n",
        )
        .remove(0);
        explain_field(&mut diagnostic, &declarations);
        let fix = diagnostic.fix.unwrap();
        assert!(fix.starts_with("`OrderView` has `id`, `unitPriceCents`: the client follows the Rust type at src/orders/mod.rs:40."), "{fix}");
        assert!(fix.contains("needs `unitPrice`"));
    }

    #[test]
    fn the_fix_calls_the_route_as_the_client_does() {
        let call = |method: &str, path: &str, function: &str| Call {
            group: "orders".into(),
            function: function.into(),
            method: method.into(),
            path: path.into(),
        };
        assert_eq!(
            how(&call("GET", "/api/orders/{order_id}", "get"), true),
            "`useQuery(orders.get, { params: { orderId } })` in a component, or `await orders.get({ params: { orderId } })`"
        );
        assert_eq!(
            how(&call("GET", "/api/orders", "list"), true),
            "`useQuery(orders.list)` in a component, or `await orders.list()`"
        );
        assert_eq!(
            how(&call("POST", "/api/orders", "create"), false),
            "`await orders.create({ body })`"
        );
        assert!(
            how(&call("DELETE", "/api/orders/{id}", "remove"), true)
                .starts_with("`useMutation(orders.remove)`")
        );
    }
}
