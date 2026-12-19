//! What `balise check` finds in the front end: TypeScript's errors, when it depends on
//! TypeScript, the calls to the API written by hand (`WEB0001`), and the protections of its
//! dependencies lowered (`DEP0004`).

use std::path::Path;
use std::process::{Command, Output, Stdio};
use std::time::SystemTime;

use balise_core::error_codes::{DEP0004, DEV0034, DEV0035, DEV0036, ErrorCode, WEB0001, WEB0003};
use balise_ts::{Call, Declaration};

use super::diagnostic::{Diagnostic, Line, Severity};
use crate::dev::docker::Compose;
use crate::tools::Machine;
use crate::{frontend, pnpm};

/// Where TypeScript runs: in the dev container when it runs, whose pnpm installed the
/// packages; in a temporary one of its image, which installs them first; or with the pnpm of
/// this machine; or nowhere, without one.
pub enum Runner {
    Here,
    /// On this machine, with the packages installed and the same system as the container's;
    /// where it does not start, in a temporary container.
    HereOrTemporary(Box<Compose>),
    Container(Box<Compose>),
    Temporary(Box<Compose>),
    Nowhere,
}

/// The exit status of a temporary container whose install failed, its output after.
const NOT_INSTALLED: i32 = 97;

impl Runner {
    /// Where TypeScript runs for the project at `root`. Docker is asked only for a front
    /// end that depends on TypeScript.
    pub fn of(root: &Path, machine: &dyn Machine) -> Runner {
        if !depends_on_typescript(&root.join("frontend")) {
            return Runner::Nowhere;
        }
        if machine.installed("docker")
            && let Ok(compose) = Compose::new(root, machine, false)
        {
            if compose.running(machine).unwrap_or(false) {
                return Runner::Container(Box::new(compose));
            }
            if compose.built(machine) {
                // A Linux host runs what the container's Linux installed, in a tenth of the
                // time of a container (0.2 s, against 4 s). Elsewhere the packages are not
                // those of this machine.
                if machine.os().contains("Linux")
                    && machine.installed("pnpm")
                    && not_installed(&root.join("frontend")).is_none()
                {
                    return Runner::HereOrTemporary(Box::new(compose.assume_built()));
                }
                return Runner::Temporary(Box::new(compose.assume_built()));
            }
        }
        match machine.installed("pnpm") {
            true => Runner::Here,
            false => Runner::Nowhere,
        }
    }

    fn tsc(&self, dir: &Path) -> Option<std::io::Result<Output>> {
        const ARGS: [&str; 5] = ["exec", "tsc", "--noEmit", "--pretty", "false"];
        match self {
            Runner::HereOrTemporary(compose) => {
                let here = Runner::Here.tsc(dir);
                match here {
                    Some(Ok(_)) => here,
                    _ => Some(in_temporary(compose)),
                }
            }
            Runner::Here => Some(
                Command::new("pnpm")
                    .args(ARGS)
                    .current_dir(dir)
                    .stdin(Stdio::null())
                    .output(),
            ),
            Runner::Container(compose) => {
                let script = r#"cd frontend && exec pnpm "$@""#;
                Some(
                    compose
                        .run_in(true, script, &ARGS)
                        .map(|(_, output)| output)
                        .map_err(|failure| std::io::Error::other(failure.message)),
                )
            }
            Runner::Temporary(compose) => Some(in_temporary(compose)),
            Runner::Nowhere => None,
        }
    }
}

/// The shell version of `frontend::adopt_store`, run in `frontend/` before the install: the
/// CLI cannot be called here (it is the container's, and this script has to work with any
/// `balise-cli` the image has). It rewrites the `storeDir` entry of `node_modules/.modules.yaml`
/// when it names another path's `node_modules/.pnpm-store`, and keeps the file's mtime.
const ADOPT_STORE: &str = r#"if [ -f node_modules/.modules.yaml ]; then ref=$(mktemp) && cp -p node_modules/.modules.yaml "$ref" && sed -i -E 's|("?storeDir"?: *"?)/[^"]*/node_modules/\.pnpm-store/|\1'"$PWD"'/node_modules/.pnpm-store/|' node_modules/.modules.yaml && touch -r "$ref" node_modules/.modules.yaml; rm -f "$ref"; fi"#;

/// `tsc` in a temporary container, the packages installed first, in the container as `balise
/// dev` installs them; up to date, it takes a second.
fn in_temporary(compose: &Compose) -> std::io::Result<Output> {
    const ARGS: [&str; 5] = ["exec", "tsc", "--noEmit", "--pretty", "false"];
    let script = format!(
        r#"cd frontend && {ADOPT_STORE}; if ! said=$(pnpm install --frozen-lockfile 2>&1); then printf '%s\n' "$said"; exit 97; fi; exec pnpm "$@""#
    );
    compose
        .run_in(false, &script, &ARGS)
        .map(|(_, output)| output)
        .map_err(|failure| std::io::Error::other(failure.message))
}

/// TypeScript's errors in the front end, with the packages `balise dev` installed; or,
/// when it could not run, why, as a warning with its own code (`DEV0034` to `DEV0036`).
/// `balise check` never installs them on this machine.
pub fn typescript(
    root: &Path,
    declarations: &[Declaration],
    calls: &[Call],
    runner: &Runner,
) -> Vec<Diagnostic> {
    let dir = root.join("frontend");
    if !depends_on_typescript(&dir) {
        return Vec::new();
    }
    let skipped = |code: &ErrorCode, cause: &str| {
        let mut diagnostic = Diagnostic::coded(Severity::Warning, code, &[("cause", cause)], &[]);
        diagnostic.file = Some("frontend/package.json".into());
        diagnostic.line = 1;
        diagnostic.column = 1;
        vec![diagnostic]
    };
    if !matches!(runner, Runner::Temporary(_))
        && let Some(cause) = not_installed(&dir)
    {
        return skipped(DEV0034, &cause.to_string());
    }
    let output = match runner.tsc(&dir) {
        Some(Ok(output)) => output,
        Some(Err(error)) => {
            return skipped(DEV0035, &format!("pnpm did not start ({error})"));
        }
        None => {
            return skipped(
                DEV0035,
                "pnpm is not installed on this machine, and the image of the dev container is not built",
            );
        }
    };
    let out = String::from_utf8_lossy(&output.stdout);
    if output.status.code() == Some(NOT_INSTALLED) {
        let said: Vec<&str> = out
            .lines()
            .map(str::trim)
            .filter(|line| !line.is_empty())
            .take(3)
            .collect();
        let said = said.join(" ");
        // A refusal of the project's policies has its own code.
        if let Some(refusal) = pnpm::refusal(&out) {
            let mut diagnostic = Diagnostic::coded(
                Severity::Warning,
                refusal.code,
                &[("packages", &refusal.packages)],
                &[],
            );
            diagnostic.file = Some("frontend/package.json".into());
            diagnostic.line = 1;
            diagnostic.column = 1;
            return vec![diagnostic];
        }
        return skipped(
            DEV0036,
            &format!(
                "its packages did not install: {said}; `pnpm install` in `frontend/` says why"
            ),
        );
    }
    let mut found = parse(root, &out);
    for diagnostic in &mut found {
        explain_field(diagnostic, declarations);
        explain_route(root, diagnostic, calls);
        explain_path(root, diagnostic);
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
        return skipped(
            DEV0036,
            &format!("`tsc` failed, {status}: {}", said.join(" ")),
        );
    }
    found
}

/// `DEP0004`: each setting of `frontend/pnpm-workspace.yaml` that lowers a protection of the
/// dependencies, for a front end pnpm installs.
pub fn protections(root: &Path) -> Vec<Diagnostic> {
    if !root.join("frontend/package.json").is_file() {
        return Vec::new();
    }
    let text = std::fs::read_to_string(root.join(pnpm::WORKSPACE)).ok();
    pnpm::lowered(text.as_deref())
        .into_iter()
        .map(|lowered| {
            let mut diagnostic = Diagnostic::coded(
                Severity::Warning,
                DEP0004,
                &[("what", &lowered.what)],
                &[("restore", &lowered.restore)],
            );
            if let Some(text) = &text
                && let Some(line) = text.lines().nth(lowered.line - 1)
            {
                diagnostic.snippet = vec![Line {
                    number: lowered.line,
                    text: line.to_string(),
                    start: line.len() - line.trim_start().len() + 1,
                    end: line.trim_end().len() + 1,
                }];
            }
            diagnostic.file = Some(pnpm::WORKSPACE.into());
            diagnostic.line = lowered.line;
            diagnostic.column = 1;
            diagnostic
        })
        .collect()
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

/// Why the packages of a front end are not installed as its files say.
struct NotInstalled {
    why: &'static str,
    /// The packages `package.json` names that `node_modules` lacks, if any.
    missing: Vec<String>,
}

impl std::fmt::Display for NotInstalled {
    fn fmt(&self, f: &mut std::fmt::Formatter) -> std::fmt::Result {
        f.write_str(self.why)?;
        if !self.missing.is_empty() {
            let shown: Vec<String> = self
                .missing
                .iter()
                .take(SHOWN)
                .map(|p| format!("`{p}`"))
                .collect();
            write!(f, " (not linked in `node_modules`: {}", shown.join(", "))?;
            if self.missing.len() > SHOWN {
                write!(f, " and {} more", self.missing.len() - SHOWN)?;
            }
            f.write_str(")")?;
        }
        Ok(())
    }
}

/// The packages named at most in a message: the rest are counted.
const SHOWN: usize = 5;

/// Why the packages of `dir` are not installed as its files say, or `None` when they are:
/// installed since `package.json` and the lockfile last changed, and each package they name
/// linked in `node_modules`.
fn not_installed(dir: &Path) -> Option<NotInstalled> {
    let modified = |name: &str| -> Option<SystemTime> {
        std::fs::metadata(dir.join(name)).ok()?.modified().ok()
    };
    let packages = modified("package.json").max(modified("pnpm-lock.yaml"));
    let missing = frontend::missing_packages(dir);
    let why = match modified("node_modules/.modules.yaml") {
        None => "its packages are not installed yet",
        Some(installed) if Some(installed) < packages => {
            "its packages are not installed since `package.json` or the lockfile changed"
        }
        Some(_) if !missing.is_empty() => "its packages are installed but not all linked",
        Some(_) => return None,
    };
    Some(NotInstalled { why, missing })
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
            edit: None,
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

/// A path `form.field` or `form.setValue` refuses (`TS2345`): what a path is, in a list too,
/// and the paths of the level, when TypeScript says them.
fn explain_path(root: &Path, diagnostic: &mut Diagnostic) {
    if diagnostic.fix.is_some() || diagnostic.code != "TS2345" {
        return;
    }
    let Some(file) = &diagnostic.file else {
        return;
    };
    let Ok(text) = std::fs::read_to_string(root.join(file)) else {
        return;
    };
    let Some(line) = text.lines().nth(diagnostic.line.saturating_sub(1)) else {
        return;
    };
    let before: String = line
        .chars()
        .take(diagnostic.column.saturating_sub(1))
        .collect();
    let before = before.trim_end();
    if !(before.ends_with(".field(") || before.ends_with(".setValue(")) {
        return;
    }
    // `to parameter of type '"contact" | "lines" | "note"'`, unless TypeScript cut it short.
    let accepted = diagnostic
        .message
        .split_once("to parameter of type '")
        .and_then(|(_, rest)| rest.strip_suffix("'.").or_else(|| rest.strip_suffix('\'')))
        .filter(|names| !names.contains("..."))
        .map(|names| {
            let names: Vec<String> = names
                .split(" | ")
                .map(|name| format!("`{}`", name.trim_matches('"')))
                .collect();
            format!(" The paths at the first level are {}.", names.join(", "))
        })
        .unwrap_or_default();
    diagnostic.fix = Some(format!(
        "`field` and `setValue` take a path of the body: a field (`contact`), a field of an object (`address.zipCode`), or a field of an item of a list (`lines.${{index}}.product`). Write the path as a template literal: one put together with `+`, or typed `string`, is no path. A whole list is set with `setValue(\"lines\", [...])`.{accepted}"
    ));
}

/// A member the client's object of a resource does not have (`orders.shopOrders`): the
/// route of that name in another resource, or the routes the resource has.
fn explain_route(root: &Path, diagnostic: &mut Diagnostic, calls: &[Call]) {
    if diagnostic.fix.is_some() || !matches!(diagnostic.code.as_str(), "TS2339" | "TS2551") {
        return;
    }
    let Some(member) = diagnostic.message.split('\'').nth(1) else {
        return;
    };
    let Some(file) = &diagnostic.file else {
        return;
    };
    let Ok(text) = std::fs::read_to_string(root.join(file)) else {
        return;
    };
    let Some(line) = text.lines().nth(diagnostic.line.saturating_sub(1)) else {
        return;
    };
    // The word before the dot that comes before the member.
    let before: Vec<char> = line
        .chars()
        .take(diagnostic.column.saturating_sub(1))
        .collect();
    let Some(before) = before.strip_suffix(&['.']) else {
        return;
    };
    let group: String = before
        .iter()
        .rev()
        .take_while(|c| c.is_alphanumeric() || **c == '_' || **c == '$')
        .collect::<Vec<_>>()
        .into_iter()
        .rev()
        .collect();
    if !calls.iter().any(|call| call.group == group) {
        return;
    }
    let function = balise_ts::camel(member);
    let elsewhere: Vec<&Call> = calls
        .iter()
        .filter(|call| call.function == function && call.group != group)
        .collect();
    diagnostic.fix = Some(if elsewhere.is_empty() {
        let own: Vec<String> = calls
            .iter()
            .filter(|call| call.group == group)
            .map(|call| format!("`{}`", call.function))
            .collect();
        format!(
            "`{group}` has no route `{member}`; its routes are {}. `balise introspect --resource {group}` lists them with their parameters.",
            own.join(", "),
        )
    } else {
        let routes: Vec<String> = elsewhere
            .iter()
            .map(|call| {
                format!(
                    "`{}` (`{}`, from {})",
                    call.client(),
                    call.handler,
                    call.file()
                )
            })
            .collect();
        format!(
            "`{group}` has no route `{member}`; the client names a route after the folder of its Rust file, and a route of that name is {}. Call it so, or move the route to `src/{group}/`.",
            routes.join(" or "),
        )
    });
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
                    None if raw.call == "new EventSource" => "each channel is an object of its resource, subscribed to with `useChannel(orders.live, { params })` or `subscribe`; `balise introspect` lists them".to_string(),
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
    if call.channel {
        let args = match args.pop() {
            Some(params) => format!("{{ {params} }}"),
            None => "{}".into(),
        };
        let subscribe = format!("`subscribe({route}, {args}, {{ onEvent }})`");
        return match (hooks, args.as_str()) {
            (false, _) => subscribe,
            (true, "{}") => format!("`useChannel({route})` in a component, or {subscribe}"),
            (true, args) => format!("`useChannel({route}, {args})` in a component, or {subscribe}"),
        };
    }
    if call.file {
        let args = match args.pop() {
            Some(params) => format!("{{ {params} }}"),
            None => String::new(),
        };
        return format!(
            "the browser loads it from `{route}.url({args})`: `<img src={{{route}.url({args})}} />`"
        );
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
    fn a_package_not_linked_is_named() {
        let dir = std::env::temp_dir().join(format!("balise-linked-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(dir.join("node_modules/react")).unwrap();
        std::fs::create_dir_all(dir.join("node_modules/@types/node")).unwrap();
        std::fs::write(dir.join("node_modules/react/package.json"), "{}").unwrap();
        std::fs::write(dir.join("node_modules/@types/node/package.json"), "{}").unwrap();
        std::fs::write(
            dir.join("package.json"),
            r#"{"dependencies":{"react":"1","zod":"1"},"devDependencies":{"typescript":"5","@types/node":"1"}}"#,
        )
        .unwrap();
        assert_eq!(
            frontend::missing_packages(&dir),
            ["typescript".to_string(), "zod".to_string()]
        );
        // Installed after the files changed, yet a package is not linked: still named.
        std::fs::write(dir.join("node_modules/.modules.yaml"), "").unwrap();
        let cause = not_installed(&dir).unwrap().to_string();
        assert!(
            cause.contains("not all linked") && cause.contains("`typescript`, `zod`"),
            "{cause}"
        );
        for name in ["typescript", "zod"] {
            std::fs::create_dir_all(dir.join("node_modules").join(name)).unwrap();
            std::fs::write(
                dir.join("node_modules").join(name).join("package.json"),
                "{}",
            )
            .unwrap();
        }
        assert!(not_installed(&dir).is_none());
        std::fs::remove_dir_all(&dir).ok();
    }

    #[test]
    fn a_front_end_without_typescript_says_nothing() {
        let dir = std::env::temp_dir().join(format!("balise-nots-{}", std::process::id()));
        std::fs::create_dir_all(dir.join("frontend")).unwrap();
        std::fs::write(
            dir.join("frontend/package.json"),
            r#"{"dependencies":{"a":"1"}}"#,
        )
        .unwrap();
        assert!(typescript(&dir, &[], &[], &Runner::Nowhere).is_empty());
        std::fs::write(
            dir.join("frontend/package.json"),
            r#"{"devDependencies":{"typescript":"5"}}"#,
        )
        .unwrap();
        let found = typescript(&dir, &[], &[], &Runner::Here);
        assert_eq!(found.len(), 1);
        assert_eq!(found[0].code, "DEV0034");
        assert!(
            found[0].message.contains("`typescript`"),
            "{}",
            found[0].message
        );
        std::fs::remove_dir_all(&dir).ok();
    }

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
    fn a_route_of_another_resource_is_named() {
        let root = std::env::temp_dir().join(format!("balise-route-{}", std::process::id()));
        std::fs::create_dir_all(root.join("frontend/src")).unwrap();
        std::fs::write(
            root.join("frontend/src/a.ts"),
            "const x = orders.shopOrders();\nconst y = shops.nothing;\nconst z = other.shop_orders;\n",
        )
        .unwrap();
        let call = |group: &str, function: &str, handler: &str, location: &str| Call {
            group: group.into(),
            function: function.into(),
            handler: handler.into(),
            location: location.into(),
            method: "GET".into(),
            path: "/api".into(),
            channel: false,
            file: false,
        };
        let calls = [
            call("orders", "list", "orders::list", "src/orders/mod.rs:3"),
            call(
                "shops",
                "shopOrders",
                "shops::shop_orders",
                "src/shops/mod.rs:9",
            ),
            call("other", "list", "other::list", "src/other/mod.rs:1"),
        ];
        let fix = |out: &str| {
            let mut d = parse(&root, out).remove(0);
            explain_route(&root, &mut d, &calls);
            d.fix
        };
        let fix1 = fix("src/a.ts(1,18): error TS2339: Property 'shopOrders' does not exist on type '{ list: () => void; }'.\n").unwrap();
        assert!(
            fix1.contains("`shops.shopOrders` (`shops::shop_orders`, from src/shops/mod.rs)"),
            "{fix1}"
        );
        let fix2 =
            fix("src/a.ts(2,17): error TS2339: Property 'nothing' does not exist on type '{}'.\n")
                .unwrap();
        assert!(
            fix2.contains("its routes are `shopOrders`")
                && fix2.contains("introspect --resource shops"),
            "{fix2}"
        );
        let fix3 = fix(
            "src/a.ts(3,17): error TS2339: Property 'shop_orders' does not exist on type '{}'.\n",
        )
        .unwrap();
        assert!(fix3.contains("shops.shopOrders"), "{fix3}");
        // Not a resource of the client: nothing to say.
        assert!(
            fix("src/a.ts(1,1): error TS2339: Property 'shopOrders' does not exist on type 'X'.\n")
                .is_none()
        );
        std::fs::remove_dir_all(&root).ok();
    }

    #[test]
    fn a_path_the_form_refuses_says_what_a_path_is() {
        let root = std::env::temp_dir().join(format!("balise-path-{}", std::process::id()));
        std::fs::create_dir_all(root.join("frontend/src")).unwrap();
        std::fs::write(
            root.join("frontend/src/a.tsx"),
            "<input {...form.field(\"lines.\" + i)} />\nfoo(\"x\");\n",
        )
        .unwrap();
        let fix = |out: &str| {
            let mut d = parse(&root, out).remove(0);
            explain_path(&root, &mut d);
            d.fix
        };
        let said = fix("src/a.tsx(1,23): error TS2345: Argument of type 'string' is not assignable to parameter of type '\"contact\" | \"lines\" | \"note\"'.\n").unwrap();
        assert!(
            said.contains("`lines.${index}.product`")
                && said.contains("template literal")
                && said.contains("`contact`, `lines`, `note`"),
            "{said}"
        );
        // A union TypeScript cut short is not repeated.
        let cut = fix("src/a.tsx(1,23): error TS2345: Argument of type 'string' is not assignable to parameter of type '\"a\" | \"b\" | ... 4 more ... | \"f\"'.\n").unwrap();
        assert!(!cut.contains("first level"), "{cut}");
        // Another call, or another code: nothing to say.
        assert!(fix("src/a.tsx(2,5): error TS2345: Argument of type 'string' is not assignable to parameter of type 'number'.\n").is_none());
        assert!(
            fix(
                "src/a.tsx(1,23): error TS2322: Type 'string' is not assignable to type 'number'.\n"
            )
            .is_none()
        );
        std::fs::remove_dir_all(&root).ok();
    }

    #[test]
    fn the_fix_calls_the_route_as_the_client_does() {
        let call = |method: &str, path: &str, function: &str| Call {
            group: "orders".into(),
            function: function.into(),
            handler: String::new(),
            location: String::new(),
            method: method.into(),
            path: path.into(),
            channel: method == "CHANNEL",
            file: function == "logo",
        };
        assert_eq!(
            how(&call("GET", "/api/orders/{order_id}/logo", "logo"), true),
            "the browser loads it from `orders.logo.url({ params: { orderId } })`: `<img src={orders.logo.url({ params: { orderId } })} />`"
        );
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
        assert_eq!(
            how(
                &call("CHANNEL", "/api/shops/{shop_id}/orders", "live"),
                true
            ),
            "`useChannel(orders.live, { params: { shopId } })` in a component, or `subscribe(orders.live, { params: { shopId } }, { onEvent })`"
        );
        assert_eq!(
            how(&call("CHANNEL", "/api/live", "live"), false),
            "`subscribe(orders.live, {}, { onEvent })`"
        );
    }

    /// A machine with Docker and its image built, no container running, and pnpm as it says.
    struct Host {
        os: &'static str,
        pnpm: bool,
        running: bool,
    }

    impl Machine for Host {
        fn installed(&self, program: &str) -> bool {
            program == "docker" || (program == "pnpm" && self.pnpm)
        }
        fn docker_running(&self) -> bool {
            true
        }
        fn os(&self) -> String {
            self.os.into()
        }
        fn run(&self, _: &str, _: &[&str], _: &Path) -> Result<(), String> {
            Ok(())
        }
        fn output(
            &self,
            _: &str,
            args: &[&str],
            _: &Path,
            _: &[(String, String)],
        ) -> Result<String, String> {
            Ok(match args {
                ["compose", "ps", ..] if self.running => "id\n".into(),
                ["compose", "ps", ..] => String::new(),
                ["compose", "config", ..] => "image\n".into(),
                _ => "sha256:1\n".into(),
            })
        }
    }

    /// A project with a front end that depends on TypeScript, its packages installed or not.
    fn typed(name: &str, installed: bool) -> std::path::PathBuf {
        let root = std::env::temp_dir().join("balise-front-runner").join(name);
        let _ = std::fs::remove_dir_all(&root);
        let front = root.join("frontend");
        std::fs::create_dir_all(front.join("node_modules")).unwrap();
        std::fs::write(
            front.join("package.json"),
            r#"{"devDependencies":{"typescript":"7.0.2"}}"#,
        )
        .unwrap();
        if installed {
            std::fs::write(front.join("node_modules/.modules.yaml"), "").unwrap();
            std::fs::create_dir_all(front.join("node_modules/typescript")).unwrap();
            std::fs::write(front.join("node_modules/typescript/package.json"), "{}").unwrap();
        }
        root
    }

    #[test]
    fn a_linux_host_with_the_packages_runs_typescript_itself() {
        let host = Host {
            os: "Ubuntu 24.04 Linux",
            pnpm: true,
            running: false,
        };
        let runner = Runner::of(&typed("linux", true), &host);
        assert!(matches!(runner, Runner::HereOrTemporary(_)));
    }

    #[test]
    fn the_container_runs_typescript_elsewhere_or_without_what_the_host_needs() {
        let linux = |pnpm| Host {
            os: "Linux",
            pnpm,
            running: false,
        };
        let mac = Host {
            os: "macOS",
            pnpm: true,
            running: false,
        };
        let installed = typed("mac", true);
        assert!(matches!(Runner::of(&installed, &mac), Runner::Temporary(_)));
        assert!(matches!(
            Runner::of(&installed, &linux(false)),
            Runner::Temporary(_)
        ));
        // Packages not installed yet: the temporary container installs them.
        assert!(matches!(
            Runner::of(&typed("bare", false), &linux(true)),
            Runner::Temporary(_)
        ));
        let running = Host {
            os: "Linux",
            pnpm: true,
            running: true,
        };
        assert!(matches!(
            Runner::of(&installed, &running),
            Runner::Container(_)
        ));
    }

    /// The script of the temporary container adopts a store recorded under another path,
    /// and keeps the file's modification time.
    #[test]
    fn the_temporary_container_adopts_the_store() {
        let dir = std::env::temp_dir().join(format!("balise-adopt-script-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(dir.join("node_modules")).unwrap();
        let file = dir.join("node_modules/.modules.yaml");
        std::fs::write(
            &file,
            "{\n  \"storeDir\": \"/host/p/frontend/node_modules/.pnpm-store/v11\",\n  \"x\": 1\n}\n",
        )
        .unwrap();
        let old = std::time::SystemTime::now() - std::time::Duration::from_secs(3600);
        std::fs::OpenOptions::new()
            .write(true)
            .open(&file)
            .unwrap()
            .set_modified(old)
            .unwrap();
        let status = Command::new("sh")
            .arg("-c")
            .arg(ADOPT_STORE)
            .current_dir(&dir)
            .status()
            .unwrap();
        assert!(status.success());
        let text = std::fs::read_to_string(&file).unwrap();
        assert!(
            text.contains(&format!(
                "\"{}/node_modules/.pnpm-store/v11\"",
                dir.display()
            )),
            "{text}"
        );
        assert!(text.contains("\"x\": 1"));
        assert_eq!(std::fs::metadata(&file).unwrap().modified().unwrap(), old);
        // The same script as the library's: a store already here is not touched.
        let before = text.clone();
        Command::new("sh")
            .arg("-c")
            .arg(ADOPT_STORE)
            .current_dir(&dir)
            .status()
            .unwrap();
        assert_eq!(std::fs::read_to_string(&file).unwrap(), before);
        std::fs::remove_dir_all(&dir).ok();
    }
}
