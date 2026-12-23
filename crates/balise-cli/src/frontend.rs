//! What the CLI reads in the front end's source, whatever its framework: the calls to the
//! API written by hand (`balise check`), and the pages with the routes each one calls
//! (`balise introspect`). It reads the code as text, without comments; in `.vue` and
//! `.svelte` files, only their `<script>`.

use std::path::{Path, PathBuf};

/// The front end's source, in the project.
pub const SRC: &str = "frontend/src";

/// Its pages: each file of this folder, by resource.
pub const PAGES: &str = "frontend/src/pages";

/// The packages `frontend/package.json` (in `dir`) depends on that `node_modules` does not
/// have linked: a package is there when `node_modules/<name>/package.json` can be read,
/// through a symbolic link too.
pub fn missing_packages(dir: &Path) -> Vec<String> {
    let Ok(text) = std::fs::read(dir.join("package.json")) else {
        return Vec::new();
    };
    let Ok(package) = balise_core::json::parse(&text) else {
        return Vec::new();
    };
    let mut missing = Vec::new();
    for list in ["dependencies", "devDependencies"] {
        if let Some(balise_core::json::Value::Object(fields)) = crate::value::get(&package, list) {
            for (name, _) in fields {
                if !dir
                    .join("node_modules")
                    .join(name)
                    .join("package.json")
                    .is_file()
                    && !missing.contains(name)
                {
                    missing.push(name.clone());
                }
            }
        }
    }
    missing.sort();
    missing
}

/// What `adopt_store` found in `node_modules/.modules.yaml`.
#[derive(Debug, PartialEq, Eq)]
pub enum Adopted {
    /// Nothing to do: no file, no store recorded, or the store is where pnpm expects it.
    Same,
    /// The store was recorded under another path of the same project (an install on the
    /// host, then the container); the entry now names this one. Holds the old store.
    Moved(String),
    /// A store pnpm will not accept and that is not ours to rewrite: `(recorded, expected)`.
    Foreign(String, String),
}

/// pnpm records the store's absolute path in `node_modules/.modules.yaml` and reinstalls
/// when it differs: a `pnpm install` on the host, then `pnpm run dev` in the container (the
/// same folder, mounted elsewhere), rebuilds every package. The store lives inside
/// `node_modules`, so it moved with the folder: only that entry is rewritten, and the file
/// keeps its modification time, which is compared with `package.json` and the lockfile to
/// decide on an install.
pub fn adopt_store(dir: &Path) -> Adopted {
    let file = dir.join("node_modules/.modules.yaml");
    let (Ok(text), Ok(meta), Ok(root)) = (
        std::fs::read_to_string(&file),
        std::fs::metadata(&file),
        dir.canonicalize(),
    ) else {
        return Adopted::Same;
    };
    let Some(recorded) = text.lines().find_map(store_dir) else {
        return Adopted::Same;
    };
    let (parent, version) = match recorded.rsplit_once('/') {
        Some((parent, version)) => (parent.to_string(), version.to_string()),
        None => (String::new(), recorded.clone()),
    };
    let wanted = root.join("node_modules/.pnpm-store");
    let wanted = wanted.to_string_lossy();
    if parent == wanted {
        return Adopted::Same;
    }
    let new = format!("{wanted}/{version}");
    let ours = parent.starts_with('/') && parent.ends_with("/node_modules/.pnpm-store");
    if !ours {
        return Adopted::Foreign(recorded, new);
    }
    let rewritten: String = text
        .split_inclusive('\n')
        .map(|line| match store_dir(line) {
            Some(_) => line.replacen(&recorded, &new, 1),
            None => line.to_string(),
        })
        .collect();
    let written = std::fs::write(&file, rewritten).and_then(|()| {
        let handle = std::fs::OpenOptions::new().write(true).open(&file)?;
        handle.set_modified(meta.modified()?)
    });
    match written {
        Ok(()) => Adopted::Moved(recorded),
        Err(_) => Adopted::Foreign(recorded, new),
    }
}

/// The value of a `storeDir` entry, in YAML (`storeDir: /x`) or in the JSON style pnpm writes
/// (`"storeDir": "/x",`).
fn store_dir(line: &str) -> Option<String> {
    let line = line.trim();
    let value = line
        .strip_prefix("storeDir:")
        .or_else(|| line.strip_prefix("\"storeDir\":"))?;
    let value = value.trim().trim_end_matches(',').trim();
    let value = value
        .strip_prefix('"')
        .and_then(|v| v.strip_suffix('"'))
        .or_else(|| value.strip_prefix('\'').and_then(|v| v.strip_suffix('\'')))
        .unwrap_or(value);
    (!value.is_empty()).then(|| value.to_string())
}

const EXTENSIONS: &[&str] = &["ts", "tsx", "mts", "js", "jsx", "mjs", "vue", "svelte"];

/// Whether `path` is a file of tests: `credit.test.ts`, `Form.spec.tsx`.
pub fn is_test(path: &Path) -> bool {
    path.file_stem()
        .and_then(|stem| stem.to_str())
        .is_some_and(|stem| stem.ends_with(".test") || stem.ends_with(".spec"))
}

/// The files of the front end's source, sorted, without the generated client.
pub fn sources(root: &Path) -> Vec<PathBuf> {
    let mut files = Vec::new();
    collect(&root.join(SRC), &root.join(balise_ts::DIR), &mut files);
    files.sort();
    files
}

fn collect(dir: &Path, client: &Path, files: &mut Vec<PathBuf>) {
    let Ok(entries) = std::fs::read_dir(dir) else {
        return;
    };
    for entry in entries.filter_map(Result::ok) {
        let path = entry.path();
        if path.is_dir() {
            if path != client && entry.file_name() != "node_modules" {
                collect(&path, client, files);
            }
        } else if path
            .extension()
            .and_then(|ext| ext.to_str())
            .is_some_and(|ext| EXTENSIONS.contains(&ext))
        {
            files.push(path);
        }
    }
}

/// `frontend/src/pages/orders/OrderList.tsx`, from its path.
pub fn relative(root: &Path, path: &Path) -> String {
    path.strip_prefix(root)
        .unwrap_or(path)
        .to_string_lossy()
        .replace('\\', "/")
}

/// The code of a file, as long as it, its comments blanked: in `.vue` and `.svelte`
/// files, everything outside `<script>` too. Lines and columns stay where they were.
pub fn code(path: &Path, text: &str) -> String {
    let scripts = path
        .extension()
        .is_some_and(|ext| ext == "vue" || ext == "svelte");
    let text = match scripts {
        true => only_scripts(text),
        false => text.to_string(),
    };
    without_comments(&text)
}

/// Blanks what is outside `<script …>` and `</script>`, keeping line breaks.
fn only_scripts(text: &str) -> String {
    let mut out = String::with_capacity(text.len());
    let mut rest = text;
    while let Some(start) = rest.find("<script") {
        let Some(open) = rest[start..].find('>') else {
            break;
        };
        let body = start + open + 1;
        out.push_str(&blank(&rest[..body]));
        let end = rest[body..]
            .find("</script>")
            .map_or(rest.len(), |e| body + e);
        out.push_str(&rest[body..end]);
        rest = &rest[end..];
    }
    out.push_str(&blank(rest));
    out
}

fn blank(text: &str) -> String {
    text.chars()
        .map(|c| if c == '\n' { '\n' } else { ' ' })
        .collect()
}

/// Comments blanked; strings, templates and their expressions kept.
fn without_comments(text: &str) -> String {
    let chars: Vec<char> = text.chars().collect();
    let mut out = String::with_capacity(text.len());
    // What each open template is in: the depth of braces of its expressions.
    let mut templates: Vec<usize> = Vec::new();
    let mut braces = 0;
    let mut i = 0;
    while i < chars.len() {
        let c = chars[i];
        let next = chars.get(i + 1).copied();
        let in_template_text = templates.last().is_some_and(|depth| *depth == braces);
        if in_template_text {
            out.push(c);
            match c {
                '\\' => {
                    if let Some(next) = next {
                        out.push(next);
                        i += 1;
                    }
                }
                '`' => {
                    templates.pop();
                }
                '$' if next == Some('{') => {
                    out.push('{');
                    braces += 1;
                    i += 1;
                }
                _ => {}
            }
            i += 1;
            continue;
        }
        match (c, next) {
            ('/', Some('/')) => {
                while i < chars.len() && chars[i] != '\n' {
                    out.push(' ');
                    i += 1;
                }
                continue;
            }
            ('/', Some('*')) => {
                let mut j = i + 2;
                while j < chars.len() && !(chars[j] == '*' && chars.get(j + 1) == Some(&'/')) {
                    j += 1;
                }
                let end = (j + 2).min(chars.len());
                out.push_str(&blank(&chars[i..end].iter().collect::<String>()));
                i = end;
                continue;
            }
            ('"' | '\'', _) => {
                out.push(c);
                i += 1;
                while i < chars.len() && chars[i] != c && chars[i] != '\n' {
                    if chars[i] == '\\' && i + 1 < chars.len() {
                        out.push(chars[i]);
                        i += 1;
                    }
                    out.push(chars[i]);
                    i += 1;
                }
                if i < chars.len() {
                    out.push(chars[i]);
                    i += 1;
                }
                continue;
            }
            ('`', _) => templates.push(braces),
            ('{', _) => braces += 1,
            ('}', _) => braces = braces.saturating_sub(1),
            _ => {}
        }
        out.push(c);
        i += 1;
    }
    out
}

/// The string or template that starts at `at` in `code`, with each `${…}` of a template as
/// `{}`, and where it ends. `None` when there is none.
pub fn literal(code: &str, at: usize) -> Option<(String, usize)> {
    let rest = &code[at..];
    let quote = rest
        .chars()
        .next()
        .filter(|c| matches!(c, '"' | '\'' | '`'))?;
    let mut text = String::new();
    let mut chars = rest.char_indices().skip(1).peekable();
    while let Some((i, c)) = chars.next() {
        match c {
            '\\' => {
                chars.next();
            }
            c if c == quote => return Some((text, at + i + 1)),
            '\n' if quote != '`' => return None,
            '$' if quote == '`' && chars.peek().is_some_and(|(_, c)| *c == '{') => {
                let mut depth = 0;
                for (_, c) in chars.by_ref() {
                    match c {
                        '{' => depth += 1,
                        '}' => {
                            depth -= 1;
                            if depth == 0 {
                                break;
                            }
                        }
                        _ => {}
                    }
                }
                text.push_str("{}");
            }
            c => text.push(c),
        }
    }
    None
}

/// The line and column, from 1, of the byte `at`.
pub fn position(code: &str, at: usize) -> (usize, usize) {
    let before = &code[..at];
    let line = before.matches('\n').count() + 1;
    let column = before
        .rsplit('\n')
        .next()
        .unwrap_or_default()
        .chars()
        .count()
        + 1;
    (line, column)
}

fn is_ident(c: char) -> bool {
    c.is_alphanumeric() || c == '_' || c == '$'
}

/// The identifier that ends just before `at`, past spaces.
fn ident_before(code: &str, at: usize) -> &str {
    let before = code[..at].trim_end();
    let start = before
        .char_indices()
        .rev()
        .find(|(_, c)| !is_ident(*c))
        .map_or(0, |(i, c)| i + c.len_utf8());
    &before[start..]
}

/// The identifier that starts at `at`.
fn ident_at(code: &str, at: usize) -> &str {
    let rest = &code[at..];
    let end = rest.find(|c: char| !is_ident(c)).unwrap_or(rest.len());
    &rest[..end]
}

/// Where `word` is in `code` as a whole identifier, not a property (`a.word`).
fn words<'a>(code: &'a str, word: &'a str) -> impl Iterator<Item = usize> + 'a {
    code.match_indices(word).filter_map(move |(at, _)| {
        let before = code[..at].chars().next_back();
        let after = code[at + word.len()..].chars().next();
        let whole = !before.is_some_and(is_ident) && !after.is_some_and(is_ident);
        (whole && before != Some('.')).then_some(at)
    })
}

/// A call to the API written by hand: `fetch` with a URL under the API base.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct RawCall {
    /// `fetch`, `axios.post`, `new EventSource`.
    pub call: String,
    /// As written, each `${…}` as `{}`.
    pub url: String,
    /// When the call says it: `GET` for `fetch` without `method`.
    pub method: Option<String>,
    /// Where the call starts, from 1.
    pub line: usize,
    pub column: usize,
    pub length: usize,
}

const AXIOS_METHODS: &[&str] = &["get", "post", "put", "patch", "delete", "head"];

/// The calls of `fetch` and `axios`, and the `EventSource`s, in `code` whose URL, written in
/// the call, is the API's under `base`.
pub fn raw_calls(code: &str, base: &str) -> Vec<RawCall> {
    let mut found = Vec::new();
    let mut starts: Vec<(usize, String, usize, Option<String>)> = Vec::new();
    for at in words(code, "fetch").chain(
        // `window.fetch(`, `globalThis.fetch(`.
        code.match_indices(".fetch")
            .map(|(at, _)| at + 1)
            .filter(|at| !code[at + "fetch".len()..].starts_with(is_ident))
            .filter(|at| matches!(ident_before(code, at - 1), "window" | "globalThis" | "self")),
    ) {
        let after = at + "fetch".len();
        let start = match code[..at].strip_suffix('.') {
            Some(before) => before.len() - ident_before(code, at - 1).len(),
            None => at,
        };
        starts.push((start, code[start..after].to_string(), after, None));
    }
    for at in words(code, "axios") {
        let after = at + "axios".len();
        let method = code[after..]
            .strip_prefix('.')
            .map(|rest| ident_at(rest, 0))
            .filter(|method| AXIOS_METHODS.contains(method));
        let (end, method) = match method {
            Some(method) => (after + 1 + method.len(), Some(method.to_ascii_uppercase())),
            None => (after, None),
        };
        starts.push((at, code[at..end].to_string(), end, method));
    }
    // `new EventSource(url)`: a subscription, as `GET`.
    for at in words(code, "EventSource") {
        if ident_before(code, at) == "new" {
            let start = code[..at].trim_end().len() - "new".len();
            let after = at + "EventSource".len();
            starts.push((start, "new EventSource".into(), after, Some("GET".into())));
        }
    }
    starts.sort();
    for (start, call, after, method) in starts {
        let rest = code[after..].trim_start();
        if !rest.starts_with('(') {
            continue;
        }
        let arg = code.len() - rest[1..].trim_start().len();
        let Some((url, end)) = literal(code, arg) else {
            continue;
        };
        if !is_api(&url, base) {
            continue;
        }
        let method = method.or_else(|| match call.ends_with("fetch") {
            true => Some(said_method(&code[end..]).unwrap_or_else(|| "GET".into())),
            false => None,
        });
        let (line, column) = position(code, start);
        found.push(RawCall {
            length: end - start,
            call,
            url,
            method,
            line,
            column,
        });
    }
    found
}

/// What allows a call to the API by hand, on its line or the line above, with its reason.
pub const ALLOW: &str = "balise:allow WEB0001";

/// A call to the API by hand in a file of the front end, with the reason given to allow it,
/// empty when the allowance gives none.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct HandCall {
    pub file: String,
    pub call: RawCall,
    pub allowed: Option<String>,
}

/// The calls to the API by hand in the front end's source, under `base`.
pub fn hand_calls(root: &Path, base: &str) -> Vec<HandCall> {
    let mut found = Vec::new();
    for path in sources(root) {
        let Ok(text) = std::fs::read_to_string(&path) else {
            continue;
        };
        let file = relative(root, &path);
        let lines: Vec<&str> = text.lines().collect();
        for call in raw_calls(&code(&path, &text), base) {
            let allowed = allowance(&lines, call.line);
            found.push(HandCall {
                file: file.clone(),
                call,
                allowed,
            });
        }
    }
    found
}

/// The reason `balise:allow WEB0001` gives on line `line` (from 1) or the line above, in a
/// comment of any kind: `// …`, `/* … */`, `{/* … */}`.
fn allowance(lines: &[&str], line: usize) -> Option<String> {
    let above = line.checked_sub(2).and_then(|i| lines.get(i));
    [lines.get(line.wrapping_sub(1)), above]
        .into_iter()
        .flatten()
        .find_map(|text| {
            let (_, reason) = text.split_once(ALLOW)?;
            let reason = reason.trim().trim_end_matches('}').trim_end();
            let reason = reason.trim_end_matches("*/").trim();
            Some(reason.to_string())
        })
}

/// Whether `url` is under the API's `base`: `/api`, `/api/orders`, `/api?x`.
fn is_api(url: &str, base: &str) -> bool {
    !base.is_empty()
        && url
            .strip_prefix(base)
            .is_some_and(|rest| rest.is_empty() || rest.starts_with('/') || rest.starts_with('?'))
}

/// The `method` the options of a `fetch` give, in what follows its URL up to its closing
/// parenthesis.
fn said_method(rest: &str) -> Option<String> {
    let mut depth = 1;
    let end = rest
        .char_indices()
        .find(|(_, c)| {
            match c {
                '(' => depth += 1,
                ')' => depth -= 1,
                _ => {}
            }
            depth == 0
        })
        .map_or(rest.len(), |(i, _)| i);
    let args = &rest[..end];
    let at = words(args, "method").next()?;
    let value = args[at + "method".len()..].trim_start().strip_prefix(':')?;
    let value = value.trim_start();
    let (method, _) = literal(value, 0)?;
    Some(method.to_ascii_uppercase())
}

/// The route of `calls` a URL written by hand reaches: the same method when known, each
/// segment the same, or a parameter of the route. Fewer parameters win.
pub fn route_of<'a>(
    calls: &'a [balise_ts::Call],
    url: &str,
    method: Option<&str>,
) -> Option<&'a balise_ts::Call> {
    let path = url.split(['?', '#']).next().unwrap_or(url);
    let segments: Vec<&str> = path.trim_end_matches('/').split('/').collect();
    calls
        .iter()
        .filter(|call| method.is_none_or(|m| call.method == m))
        .filter_map(|call| {
            let route: Vec<&str> = call.path.trim_end_matches('/').split('/').collect();
            if route.len() != segments.len() {
                return None;
            }
            let mut params = 0;
            for (r, s) in route.iter().zip(&segments) {
                let param = r.starts_with('{') && r.ends_with('}');
                if param {
                    params += 1;
                } else if r != s {
                    return None;
                }
            }
            Some((params, call))
        })
        .min_by_key(|(params, _)| *params)
        .map(|(_, call)| call)
}

/// A page of the front end: its file, the URLs its router gives it, and the routes of the
/// API it calls, each with the hook it calls it with.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Page {
    pub file: String,
    pub urls: Vec<String>,
    pub calls: Vec<PageCall>,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct PageCall {
    /// `orders.list`.
    pub route: String,
    /// `useInfiniteQuery`, when a hook calls it.
    pub hook: Option<String>,
}

impl Page {
    /// The resource of the page: its folder in `pages/`, or the client's group of the first
    /// route it calls, among `resources`; `""` for none.
    pub fn resource<'a>(&self, resources: &[&'a str]) -> &'a str {
        let folder = self
            .file
            .strip_prefix(PAGES)
            .and_then(|rest| rest.strip_prefix('/'))
            .and_then(|rest| rest.split_once('/'))
            .map(|(folder, _)| folder);
        let group = |resource: &str| balise_ts::camel(resource);
        let by_folder = folder.and_then(|folder| {
            resources
                .iter()
                .find(|r| **r == folder || group(r) == folder)
        });
        let by_call = || {
            let first = self.calls.first()?;
            let (called, _) = first.route.split_once('.')?;
            resources.iter().find(|r| group(r) == called)
        };
        by_folder.or_else(by_call).copied().unwrap_or("")
    }
}

/// The pages of the front end: each file of `frontend/src/pages/`, with the URLs a router
/// of `frontend/src/` gives what it exports.
pub fn pages(root: &Path) -> Vec<Page> {
    let files: Vec<(String, String)> = sources(root)
        .into_iter()
        .filter_map(|path| {
            let text = std::fs::read_to_string(&path).ok()?;
            Some((relative(root, &path), code(&path, &text)))
        })
        .collect();
    let routed: Vec<(String, String)> = files.iter().flat_map(|(_, code)| routed(code)).collect();
    files
        .iter()
        .filter(|(file, _)| file.starts_with(&format!("{PAGES}/")) && !is_test(Path::new(file)))
        .map(|(file, code)| {
            let exported = exported(code);
            let mut urls: Vec<String> = routed
                .iter()
                .filter(|(component, _)| exported.contains(component))
                .map(|(_, url)| url.clone())
                .collect();
            urls.dedup();
            Page {
                file: file.clone(),
                urls,
                calls: page_calls(code),
            }
        })
        .collect()
}

/// The routes of the client a page calls: through the names it imports from the client.
fn page_calls(code: &str) -> Vec<PageCall> {
    let mut calls: Vec<(usize, PageCall)> = Vec::new();
    for (local, group) in client_imports(code) {
        for at in words(code, &local) {
            let after = at + local.len();
            let Some(rest) = code[after..].strip_prefix('.') else {
                continue;
            };
            let function = ident_at(rest, 0);
            if function.is_empty() {
                continue;
            }
            let route = format!("{group}.{function}");
            let hook = code[..at]
                .trim_end()
                .strip_suffix('(')
                .map(|before| ident_before(before, before.len()))
                .filter(|name| name.starts_with("use"))
                .map(str::to_string);
            match calls.iter_mut().find(|(_, c)| c.route == route) {
                Some((_, call)) => {
                    if call.hook.is_none() {
                        call.hook = hook;
                    }
                }
                None => calls.push((at, PageCall { route, hook })),
            }
        }
    }
    calls.sort_by_key(|(at, _)| *at);
    calls.into_iter().map(|(_, call)| call).collect()
}

/// The names a file imports from the generated client, each as `(local, exported)`:
/// `import { orders, shops as s } from "@/balise"`. Types and `validate` are not routes.
fn client_imports(code: &str) -> Vec<(String, String)> {
    let mut names = Vec::new();
    for (at, _) in code.match_indices("import") {
        let rest = code[at + "import".len()..].trim_start();
        if rest.starts_with("type") && !rest.starts_with("type,") {
            continue;
        }
        let Some(list) = rest.strip_prefix('{') else {
            continue;
        };
        let Some(close) = list.find('}') else {
            continue;
        };
        let from = list[close + 1..].trim_start();
        let Some(from) = from.strip_prefix("from") else {
            continue;
        };
        let Some((module, _)) = literal(from.trim_start(), 0) else {
            continue;
        };
        if !is_client(&module) {
            continue;
        }
        for name in list[..close].split(',') {
            let name = name.trim();
            if name.is_empty() || name.starts_with("type ") {
                continue;
            }
            let (exported, local) = match name.split_once(" as ") {
                Some((exported, local)) => (exported.trim(), local.trim()),
                None => (name, name),
            };
            let first_lower = exported.chars().next().is_some_and(char::is_lowercase);
            if first_lower && !matches!(exported, "validate" | "configure" | "subscribe") {
                names.push((local.to_string(), exported.to_string()));
            }
        }
    }
    names
}

/// Whether a module is the generated client: `@/balise`, `../balise`, `./balise/index.ts`,
/// `./balise/routes.ts`.
fn is_client(module: &str) -> bool {
    let module = module
        .strip_suffix(".ts")
        .or_else(|| module.strip_suffix(".js"))
        .unwrap_or(module);
    let module = module
        .strip_suffix("/index")
        .or_else(|| module.strip_suffix("/routes"))
        .unwrap_or(module);
    module == "@/balise" || module.ends_with("/balise")
}

/// What a file exports by name: `export function OrderList`, `export const OrderList`,
/// `export default function OrderList`, `export { OrderList }`.
fn exported(code: &str) -> Vec<String> {
    let mut names = Vec::new();
    for at in words(code, "export") {
        let mut rest = code[at + "export".len()..].trim_start();
        if let Some(list) = rest.strip_prefix('{') {
            let list = &list[..list.find('}').unwrap_or(list.len())];
            for name in list.split(',') {
                let name = name.split(" as ").last().unwrap_or(name).trim();
                if !name.is_empty() {
                    names.push(name.to_string());
                }
            }
            continue;
        }
        if rest.starts_with("type ") || rest.starts_with("interface ") {
            continue;
        }
        for word in ["default", "async", "function", "const", "let", "class"] {
            if let Some(after) = rest.strip_prefix(word)
                && after.starts_with(char::is_whitespace)
            {
                rest = after.trim_start();
            }
        }
        let rest = rest.trim_start_matches('*').trim_start();
        let name = ident_at(rest, 0);
        if !name.is_empty() {
            names.push(name.to_string());
        }
    }
    names
}

/// The URLs a router gives components: `<Route path="/orders" element={<OrderList />} />`,
/// `{ path: "/orders", element: <OrderList /> }`, `Component: OrderList`.
fn routed(code: &str) -> Vec<(String, String)> {
    let mut found = Vec::new();
    for at in words(code, "path") {
        let rest = code[at + "path".len()..].trim_start();
        let Some(rest) = rest.strip_prefix('=').or_else(|| rest.strip_prefix(':')) else {
            continue;
        };
        let rest = rest.trim_start();
        let rest = rest.strip_prefix('{').unwrap_or(rest).trim_start();
        let Some((url, end)) = literal(rest, 0) else {
            continue;
        };
        // What it shows, before the next route.
        let after = &rest[end..];
        let next = after.find("path").unwrap_or(after.len()).min(400);
        let after = &after[..next.min(after.len())];
        let component = ["element", "Component", "component"]
            .iter()
            .find_map(|key| {
                let at = words(after, key).next()?;
                let value = after[at + key.len()..].trim_start();
                let value = value
                    .strip_prefix('=')
                    .or_else(|| value.strip_prefix(':'))?
                    .trim_start();
                let value = value.strip_prefix('{').unwrap_or(value).trim_start();
                let value = value.strip_prefix('<').unwrap_or(value);
                let name = ident_at(value, 0);
                (!name.is_empty()).then(|| name.to_string())
            });
        if let Some(component) = component {
            found.push((component, url));
        }
    }
    found
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn comments_are_blanked_where_they_are() {
        let text = "a(\"//x\"); // b\n/* c\n d */ `${e /* f */}// g`";
        let code = without_comments(text);
        assert_eq!(code.len(), text.len());
        assert_eq!(code.lines().count(), text.lines().count());
        assert!(code.contains("\"//x\""));
        assert!(!code.contains(" b"));
        assert!(!code.contains('c'));
        assert!(!code.contains('f'));
        assert!(code.contains("// g`"));
    }

    #[test]
    fn only_the_script_of_a_component_is_read() {
        let text = "<template><a href=\"/api/x\">don't</a></template>\n<script setup lang=\"ts\">\nfetch(\"/api/orders\");\n</script>\n";
        let code = code(Path::new("A.vue"), text);
        assert!(!code.contains("don't"));
        assert_eq!(raw_calls(&code, "/api").len(), 1);
        assert_eq!(raw_calls(&code, "/api")[0].line, 3);
    }

    #[test]
    fn literals_keep_their_text_and_mark_expressions() {
        assert_eq!(
            literal("`/api/orders/${order.id}`;", 0),
            Some(("/api/orders/{}".into(), 25))
        );
        assert_eq!(literal("'/api' + x", 0), Some(("/api".into(), 6)));
        assert_eq!(literal("x", 0), None);
    }

    #[test]
    fn calls_to_the_api_written_by_hand_are_found() {
        let code = without_comments(
            "const a = await fetch(\"/api/orders\");\n\
             await window.fetch(`/api/orders/${id}`, { method: \"PATCH\", body });\n\
             axios.post('/api/orders', body);\n\
             const live = new EventSource(\"/api/_channels?c=/live\");\n\
             fetch(\"https://example.com/api/x\");\n\
             fetch(\"/apiary\");\n\
             fetch(url);\n\
             prefetch(\"/api/orders\");\n\
             // fetch(\"/api/orders\");\n",
        );
        let found = raw_calls(&code, "/api");
        let shown: Vec<(&str, &str, Option<&str>, usize)> = found
            .iter()
            .map(|c| (c.call.as_str(), c.url.as_str(), c.method.as_deref(), c.line))
            .collect();
        assert_eq!(
            shown,
            [
                ("fetch", "/api/orders", Some("GET"), 1),
                ("window.fetch", "/api/orders/{}", Some("PATCH"), 2),
                ("axios.post", "/api/orders", Some("POST"), 3),
                ("new EventSource", "/api/_channels?c=/live", Some("GET"), 4),
            ]
        );
        assert_eq!(found[1].column, 7);
    }

    #[test]
    fn a_call_is_allowed_with_its_reason() {
        let lines = [
            "// balise:allow WEB0001 the export streams a CSV",
            "fetch(\"/api/exports\");",
            "fetch(\"/api/a\"); /* balise:allow WEB0001 a reason */",
            "{/* balise:allow WEB0001 */}",
            "fetch(\"/api/b\");",
            "fetch(\"/api/c\");",
        ];
        assert_eq!(
            allowance(&lines, 2).as_deref(),
            Some("the export streams a CSV")
        );
        assert_eq!(allowance(&lines, 3).as_deref(), Some("a reason"));
        assert_eq!(allowance(&lines, 5).as_deref(), Some(""));
        assert_eq!(allowance(&lines, 6), None);
        assert_eq!(
            allowance(&lines, 1).as_deref(),
            Some("the export streams a CSV")
        );
    }

    #[test]
    fn a_url_finds_its_route() {
        let call = |method: &str, path: &str, function: &str| balise_ts::Call {
            group: "orders".into(),
            function: function.into(),
            handler: String::new(),
            location: String::new(),
            method: method.into(),
            path: path.into(),
            channel: false,
            file: false,
        };
        let calls = [
            call("GET", "/api/orders", "list"),
            call("GET", "/api/orders/{id}", "get"),
            call("GET", "/api/orders/mine", "mine"),
            call("PATCH", "/api/orders/{id}", "update"),
        ];
        let found = |url, method| route_of(&calls, url, method).map(|c| c.function.as_str());
        assert_eq!(found("/api/orders?status=paid", Some("GET")), Some("list"));
        assert_eq!(found("/api/orders/{}", Some("GET")), Some("get"));
        assert_eq!(found("/api/orders/mine", Some("GET")), Some("mine"));
        assert_eq!(found("/api/orders/{}", Some("PATCH")), Some("update"));
        assert_eq!(found("/api/orders/{}", Some("DELETE")), None);
        assert_eq!(found("/api/shops", None), None);
    }

    #[test]
    fn a_page_calls_the_routes_it_imports() {
        let code = without_comments(
            "import { Link } from \"react-router\";\n\
             import { orders, shops as s, validate } from \"@/balise\";\n\
             import type { OrderView } from \"@/balise\";\n\
             export function OrderList() {\n\
               const list = useInfiniteQuery(orders.list);\n\
               const create = useMutation(orders.create);\n\
               await s.get({ params: { id } });\n\
               orders.list;\n\
             }\n",
        );
        let calls = page_calls(&code);
        let shown: Vec<(&str, Option<&str>)> = calls
            .iter()
            .map(|c| (c.route.as_str(), c.hook.as_deref()))
            .collect();
        assert_eq!(
            shown,
            [
                ("orders.list", Some("useInfiniteQuery")),
                ("orders.create", Some("useMutation")),
                ("shops.get", None),
            ]
        );
        assert_eq!(exported(&code), ["OrderList"]);
    }

    #[test]
    fn routers_give_urls_to_components() {
        let code = without_comments(
            "<Route path=\"/orders\" element={<OrderList />} />\n\
             <Route path=\"/orders/:id\" element={<OrderDetail />} />\n\
             createBrowserRouter([{ path: \"/\", Component: Home }]);\n",
        );
        assert_eq!(
            routed(&code),
            [
                ("OrderList".to_string(), "/orders".to_string()),
                ("OrderDetail".to_string(), "/orders/:id".to_string()),
                ("Home".to_string(), "/".to_string()),
            ]
        );
    }

    #[test]
    fn a_page_belongs_to_its_folder_or_to_what_it_calls() {
        let page = |file: &str, route: &str| Page {
            file: file.into(),
            urls: Vec::new(),
            calls: vec![PageCall {
                route: route.into(),
                hook: None,
            }],
        };
        let resources = ["orders", "order_lines"];
        assert_eq!(
            page("frontend/src/pages/orders/List.tsx", "x.y").resource(&resources),
            "orders"
        );
        assert_eq!(
            page("frontend/src/pages/Lines.tsx", "orderLines.list").resource(&resources),
            "order_lines"
        );
        assert_eq!(
            page("frontend/src/pages/Home.tsx", "x.y").resource(&resources),
            ""
        );
    }

    fn project_with(modules: &str) -> (PathBuf, PathBuf) {
        static N: std::sync::atomic::AtomicUsize = std::sync::atomic::AtomicUsize::new(0);
        let n = N.fetch_add(1, std::sync::atomic::Ordering::Relaxed);
        let dir =
            std::env::temp_dir().join(format!("balise-adopt-tests/{n}-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(dir.join("node_modules")).unwrap();
        std::fs::write(dir.join("package.json"), "{}").unwrap();
        let file = dir.join("node_modules/.modules.yaml");
        std::fs::write(
            &file,
            modules.replace("@", &dir.canonicalize().unwrap().to_string_lossy()),
        )
        .unwrap();
        (dir, file)
    }

    #[test]
    fn a_json_style_store_is_rewritten() {
        let (dir, file) = project_with(
            "{\n  \"storeDir\": \"/host/x/node_modules/.pnpm-store/v11\",\n  \"other\": 1\n}\n",
        );
        let moved = adopt_store(&dir);
        assert_eq!(
            moved,
            Adopted::Moved("/host/x/node_modules/.pnpm-store/v11".into())
        );
        let root = dir.canonicalize().unwrap();
        assert_eq!(
            std::fs::read_to_string(&file).unwrap(),
            format!(
                "{{\n  \"storeDir\": \"{}/node_modules/.pnpm-store/v11\",\n  \"other\": 1\n}}\n",
                root.display()
            )
        );
        assert_eq!(adopt_store(&dir), Adopted::Same);
    }

    #[test]
    fn a_yaml_store_is_rewritten() {
        let (dir, file) = project_with(
            "layoutVersion: 5\nstoreDir: /host/x/node_modules/.pnpm-store/v10\nlast: 1\n",
        );
        assert!(matches!(adopt_store(&dir), Adopted::Moved(_)));
        let text = std::fs::read_to_string(&file).unwrap();
        let root = dir.canonicalize().unwrap();
        assert_eq!(
            text,
            format!(
                "layoutVersion: 5\nstoreDir: {}/node_modules/.pnpm-store/v10\nlast: 1\n",
                root.display()
            )
        );
    }

    #[test]
    fn the_same_path_is_left_alone() {
        let (dir, file) = project_with("storeDir: @/node_modules/.pnpm-store/v11\n");
        let before = std::fs::read_to_string(&file).unwrap();
        assert_eq!(adopt_store(&dir), Adopted::Same);
        assert_eq!(std::fs::read_to_string(&file).unwrap(), before);
    }

    #[test]
    fn a_custom_store_is_left_alone() {
        let (dir, file) = project_with("storeDir: /home/me/.local/share/pnpm/store/v11\n");
        let before = std::fs::read_to_string(&file).unwrap();
        assert!(
            matches!(adopt_store(&dir), Adopted::Foreign(r, _) if r == "/home/me/.local/share/pnpm/store/v11")
        );
        assert_eq!(std::fs::read_to_string(&file).unwrap(), before);
        let (dir, _) = project_with("storeDir: C:\\p\\node_modules\\.pnpm-store\\v11\n");
        assert!(matches!(adopt_store(&dir), Adopted::Foreign(..)));
    }

    #[test]
    fn a_missing_file_is_a_no_op() {
        let dir = std::env::temp_dir().join("balise-adopt-tests/none");
        std::fs::create_dir_all(&dir).unwrap();
        assert_eq!(adopt_store(&dir), Adopted::Same);
    }

    #[test]
    fn the_modification_time_is_kept() {
        let (dir, file) = project_with("storeDir: /host/x/node_modules/.pnpm-store/v11\n");
        let old = std::time::SystemTime::now() - std::time::Duration::from_secs(3600);
        std::fs::OpenOptions::new()
            .write(true)
            .open(&file)
            .unwrap()
            .set_modified(old)
            .unwrap();
        assert!(matches!(adopt_store(&dir), Adopted::Moved(_)));
        let kept = std::fs::metadata(&file).unwrap().modified().unwrap();
        let package = std::fs::metadata(dir.join("package.json"))
            .unwrap()
            .modified()
            .unwrap();
        assert_eq!(kept, old);
        assert!(
            kept < package,
            "the install is still older than package.json"
        );
    }
}
