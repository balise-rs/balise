// Added by `balise dev` to each page of the front end it serves, never built into it: what
// the page throws goes to the dev server's logs, and each call to the API says the page
// that made it. Rendered by `balise page`, the page also sends, once it has settled, its
// text, its links, the values of its fields, its console errors, its calls to the API and
// the channels it listens to. With actions to run (`--fill`, `--click`), it runs them in
// order once it has settled, each followed by a new wait, and reports the calls they made;
// what remains to run, and what was seen, survives the page's navigations in `sessionStorage`.
(() => {
  const base = __BALISE_API_BASE__;
  const send = window.fetch.bind(window);
  const sent = new Set();

  // `balise page`'s rendering, which its cookie marks: `<token>.<milliseconds to settle>`, and
  // `.<session>` when the session is kept.
  const mark = document.cookie
    .split("; ")
    .find((cookie) => cookie.startsWith("balise_page="))
    ?.slice("balise_page=".length)
    .split(".");
  const render =
    mark && (mark.length === 2 || mark.length === 3)
      ? { token: mark[0], budget: Number(mark[1]), session: mark[2] ?? null }
      : null;
  // What an earlier document of the same rendering saw, when an action navigated.
  const STORE = "balise_run";
  let stored = null;
  if (render) {
    try {
      const kept = JSON.parse(sessionStorage.getItem(STORE) ?? "null");
      if (kept?.token === render.token) stored = kept;
    } catch {}
  }
  const errors = stored?.errors ?? [];
  const calls = stored?.calls ?? [];
  // The channels the page asked for, each with what the API answered: `open`, or refused.
  const channels = new Map();
  let pending = 0;
  let changed = Date.now();

  const report = (message, stack) => {
    if (render && errors.length < 50) errors.push({ message, stack });
    const key = `${message}\n${stack}`;
    if (sent.has(key) || sent.size >= 50) return;
    sent.add(key);
    const page = location.pathname + location.search;
    send("/__balise/browser", {
      method: "POST",
      headers: { "content-type": "application/json" },
      body: JSON.stringify({ page, message, stack }),
      keepalive: true,
    }).catch(() => {});
  };

  window.addEventListener("error", (event) => {
    const error = event.error;
    const at = event.filename ? `    at ${event.filename}:${event.lineno}:${event.colno}` : "";
    report(error instanceof Error ? error.message : event.message, error?.stack ?? at);
  });

  window.addEventListener("unhandledrejection", (event) => {
    const reason = event.reason;
    const message = reason instanceof Error ? reason.message : String(reason);
    report(`unhandled rejection: ${message}`, reason instanceof Error ? (reason.stack ?? "") : "");
  });

  if (render) {
    const error = console.error.bind(console);
    console.error = (...args) => {
      const thrown = args.find((arg) => arg instanceof Error);
      const message = args
        .map((arg) => (arg instanceof Error ? arg.message : typeof arg === "string" ? arg : safe(arg)))
        .join(" ");
      if (errors.length < 50) errors.push({ message, stack: thrown?.stack ?? new Error().stack ?? "" });
      error(...args);
    };
  }

  window.fetch = (input, init) => {
    const request = input instanceof Request ? input : null;
    const url = new URL(request ? request.url : String(input), location.href);
    const api = url.origin === location.origin && (url.pathname === base || url.pathname.startsWith(`${base}/`));
    if (!api) return watched(send(input, init));
    const headers = new Headers(init?.headers ?? request?.headers);
    headers.set("x-balise-page", location.pathname);
    if (render?.session) headers.set("x-balise-session", render.session);
    const answer = send(input, { ...init, headers });
    if (!render) return answer;
    const call = {
      method: (init?.method ?? request?.method ?? "GET").toUpperCase(),
      path: url.pathname + url.search,
      status: null,
    };
    if (calls.length < 200) calls.push(call);
    return watched(
      answer.then(
        async (response) => {
          call.status = response.status;
          if (!response.ok) {
            const body = await response.clone().json().catch(() => null);
            if (body?.error?.code) call.code = body.error.code;
            if (body?.error?.request_id) call.request_id = body.error.request_id;
          }
          return response;
        },
        (failure) => {
          // Cancelled by the page, as React does in dev for the effects it runs twice.
          if (failure?.name === "AbortError") call.cancelled = true;
          else call.status = 0;
          throw failure;
        },
      ),
    );
  };

  // A call in progress, counted until it ends: the page has settled once none is.
  function watched(answer) {
    if (!render) return answer;
    pending += 1;
    changed = Date.now();
    const done = () => {
      pending -= 1;
      changed = Date.now();
    };
    answer.then(done, done);
    return answer;
  }

  // The connection of the page's channels, `…/_channels?c=…`: each frame says one channel's state.
  if (render && window.EventSource) {
    const Source = window.EventSource;
    window.EventSource = class extends Source {
      constructor(url, init) {
        super(url, init);
        const address = new URL(String(url), location.href);
        if (!address.pathname.endsWith("/_channels")) return;
        for (const channel of address.searchParams.getAll("c")) {
          if (!channels.has(channel)) channels.set(channel, "connecting");
        }
        this.addEventListener("message", (message) => {
          let frame;
          try {
            frame = JSON.parse(String(message.data));
          } catch {
            return;
          }
          if (typeof frame?.channel !== "string") return;
          if (frame.subscribed) channels.set(frame.channel, "open");
          else if (frame.error) channels.set(frame.channel, `refused ${frame.status} ${frame.error.code ?? ""}`.trim());
          else if ("event" in frame) {
            const state = channels.get(frame.channel) ?? "open";
            const events = Number(state.match(/(\d+) event/)?.[1] ?? 0) + 1;
            channels.set(frame.channel, `open, ${events} event${events === 1 ? "" : "s"}`);
          }
        });
      }
    };
  }

  // ---- Visibility, accessible names, and page text ----

  const HIDDEN_ATTR = "[hidden],[inert],[aria-hidden='true']";
  const SKIP_TEXT = new Set(["SCRIPT", "STYLE", "NOSCRIPT", "TEMPLATE", "DATALIST"]);
  const SKIP_CONTROL = new Set(["INPUT", "SELECT", "TEXTAREA"]);
  const SKIP_PAGE_TEXT = new Set([
    ...SKIP_TEXT,
    ...SKIP_CONTROL,
    "HEAD",
    "TITLE",
    "OPTION",
    "OPTGROUP",
    "IFRAME",
    "OBJECT",
    "AUDIO",
    "VIDEO",
    "CANVAS",
  ]);
  const SKIP_SVG = new Set(["defs", "desc", "metadata", "title", "style", "script"]);
  const BLOCK_TAGS = new Set([
    "ADDRESS", "ARTICLE", "ASIDE", "BLOCKQUOTE", "DD", "DETAILS", "DIALOG", "DIV", "DL", "DT",
    "FIELDSET", "FIGCAPTION", "FIGURE", "FOOTER", "FORM", "H1", "H2", "H3", "H4", "H5", "H6",
    "HEADER", "HGROUP", "HR", "LI", "MAIN", "NAV", "OL", "P", "PRE", "SECTION", "SUMMARY",
    "TABLE", "TR", "UL",
  ]);
  const collapse = (text) => String(text ?? "").trim().replace(/\s+/g, " ");
  const hasLayout = () => document.documentElement.getBoundingClientRect().width > 0;
  const isHiddenByDetails = (el) =>
    el.parentElement?.tagName === "DETAILS" && !el.parentElement.open && el.tagName !== "SUMMARY";
  const isInvisible = (style) => style.visibility === "hidden" || style.visibility === "collapse";
  const isHiddenNode = (el, style) =>
    el.hasAttribute("hidden") ||
    el.hasAttribute("inert") ||
    el.getAttribute("aria-hidden") === "true" ||
    style.display === "none" ||
    style.contentVisibility === "hidden" ||
    isHiddenByDetails(el);

  // Whether an element is hidden from people (not painted, or excluded from the accessibility tree).
  function isHidden(el) {
    if (el.closest(HIDDEN_ATTR)) return true;
    const style = getComputedStyle(el);
    if (style.display === "none" || isInvisible(style) || style.contentVisibility === "hidden") return true;
    if (hasLayout()) return style.display !== "contents" && el.getClientRects().length === 0;
    let vis = style.visibility;
    for (let up = el; up; up = up.parentElement) {
      if (isHiddenByDetails(up)) return true;
      const s = up === el ? style : getComputedStyle(up);
      if (s.display === "none" || s.contentVisibility === "hidden") return true;
      if (!vis && s.visibility) vis = s.visibility;
    }
    return vis === "hidden" || vis === "collapse";
  }

  // Whether a single element sits completely off-screen: above or left of the document origin
  // (where scrolling cannot reach), or `position: fixed` completely outside the viewport.
  // `.sr-only` (1×1 with `margin: -1px` at the top-left edge) stays on-screen.
  function isOffscreenNode(el, style, rtl) {
    const rect = el.getBoundingClientRect();
    if (style.position === "fixed") {
      const offLeft = rect.width > 1 ? rect.right <= 0 : rect.right < 0;
      const offTop = rect.height > 1 ? rect.bottom <= 0 : rect.bottom < 0;
      const offRight = window.innerWidth > 0 && rect.left >= window.innerWidth;
      const offBottom = window.innerHeight > 0 && rect.top >= window.innerHeight;
      return offLeft || offTop || offRight || offBottom;
    }
    const bottom = rect.bottom + (window.scrollY || 0);
    const right = rect.right + (window.scrollX || 0);
    const offTop = rect.height > 1 ? bottom <= 0 : bottom < 0;
    const offLeft = !rtl && (rect.width > 1 ? right <= 0 : right < 0);
    return offTop || offLeft;
  }

  function isOffscreen(el) {
    const rtl = getComputedStyle(document.documentElement).direction === "rtl";
    for (let up = el; up && up !== document.body && up !== document.documentElement; up = up.parentElement) {
      const style = getComputedStyle(up);
      if (up === el || style.position === "fixed") {
        if (isOffscreenNode(up, style, rtl)) return true;
      }
      if (style.position === "fixed") break;
    }
    return false;
  }

  const shown = (el) => !isHidden(el) && !isOffscreen(el);

  function isBlock(el, style) {
    const display = style.display;
    if (!display) return BLOCK_TAGS.has(el.tagName);
    return (
      display !== "inline" &&
      display !== "contents" &&
      display !== "table-cell" &&
      !display.startsWith("inline-") &&
      !display.startsWith("ruby")
    );
  }

  function labelledBy(el, skipControl, visited) {
    const ids = el.getAttribute("aria-labelledby");
    if (!ids) return "";
    const names = [];
    for (const id of ids.trim().split(/\s+/)) {
      const ref = id && document.getElementById(id);
      if (!ref) continue;
      const text = accessibleText(ref, { skipControl: ref === el ? null : skipControl, fromRef: true, visited });
      if (text) names.push(text);
    }
    return collapse(names.join(" "));
  }

  // The text a screen reader hears for a subtree, leaving out hidden content and embedded controls.
  function accessibleText(root, { skipControl = null, fromRef = false, visited = new Set() } = {}) {
    if (!root || visited.has(root)) return "";
    const seen = new Set(visited);
    seen.add(root);
    const parts = [];
    const push = (chunk) => {
      if (chunk) parts.push(chunk);
    };

    function walk(node, isRoot, parentInvisible) {
      if (node.nodeType === 3) {
        if (!parentInvisible) push(node.nodeValue);
        return;
      }
      if (node.nodeType !== 1) return;
      if (node === skipControl) return;
      if (!isRoot && seen.has(node)) return;
      const tag = node.tagName;
      if (SKIP_TEXT.has(tag)) return;
      if (node.namespaceURI === "http://www.w3.org/2000/svg" && SKIP_SVG.has(tag)) return;
      if (!isRoot && SKIP_CONTROL.has(tag)) return;

      const style = getComputedStyle(node);
      if (!(isRoot && fromRef) && isHiddenNode(node, style)) return;

      const invisible = isRoot && fromRef ? false : style.visibility ? isInvisible(style) : parentInvisible;
      if (tag === "BR") {
        if (!invisible) push(" ");
        return;
      }
      if (tag === "IMG") {
        if (!invisible) {
          const alt = node.getAttribute("alt");
          if (alt) push(` ${alt} `);
        }
        return;
      }

      if (!isRoot) {
        if (!fromRef) {
          const by = labelledBy(node, skipControl, seen);
          if (by) {
            push(` ${by} `);
            return;
          }
        }
        const aria = collapse(node.getAttribute("aria-label"));
        if (aria) {
          push(` ${aria} `);
          return;
        }
      }

      const block = !isRoot && isBlock(node, style);
      if (block) push(" ");
      for (const child of node.childNodes) walk(child, false, invisible);
      if (block) push(" ");
    }

    walk(root, true, false);
    return collapse(parts.join(""));
  }

  // The accessible name of a field, link or control: `aria-labelledby`, then `aria-label`, then
  // associated `<label>` (for form fields) or subtree text without hidden content.
  function accessibleName(el) {
    const by = labelledBy(el, el, new Set());
    if (by) return by;
    const aria = collapse(el.getAttribute("aria-label"));
    if (aria) return aria;
    const tag = el.tagName;
    if (tag === "INPUT" || tag === "SELECT" || tag === "TEXTAREA") {
      const type = (el.getAttribute("type") || tag).toLowerCase();
      if (el.labels?.length) {
        const names = [];
        for (const label of el.labels) {
          if (isHidden(label)) continue;
          const text = accessibleText(label, { skipControl: el });
          if (text) names.push(text);
        }
        if (names.length) return collapse(names.join(" "));
      }
      if (tag === "INPUT") {
        if (type === "submit" || type === "button" || type === "reset") {
          const val = collapse(el.value);
          if (val) return val;
          if (type === "submit") return "Submit";
          if (type === "reset") return "Reset";
        }
        if (type === "image") return collapse(el.getAttribute("alt") || el.value);
      }
      return "";
    }
    return accessibleText(el) || collapse(el.getAttribute("title"));
  }

  // What a person sees or hears on the page: leaves out `aria-hidden`, hidden and off-screen
  // elements while keeping `.sr-only` text.
  function visibleText(root) {
    if (!root) return "";
    const layout = hasLayout();
    const rtl = getComputedStyle(document.documentElement).direction === "rtl";
    const lines = [];
    let line = "";
    const flush = () => {
      const trimmed = line.trim();
      if (trimmed) lines.push(trimmed);
      line = "";
    };
    const append = (text, ws) => {
      if (!text) return;
      if (ws === "pre" || ws === "pre-wrap" || ws === "break-spaces") {
        const split = text.split(/\r?\n/);
        for (let i = 0; i < split.length; i++) {
          if (i > 0) flush();
          line += split[i];
        }
        return;
      }
      if (ws === "pre-line") {
        const split = text.split(/\r?\n/);
        for (let i = 0; i < split.length; i++) {
          if (i > 0) flush();
          const chunk = split[i].replace(/[ \t]+/g, " ");
          line += line.endsWith(" ") && chunk.startsWith(" ") ? chunk.slice(1) : chunk;
        }
        return;
      }
      const chunk = text.replace(/\s+/g, " ");
      if (chunk === " " && (!line || line.endsWith(" ") || line.endsWith("\t"))) return;
      line += (line.endsWith(" ") || line.endsWith("\t")) && chunk.startsWith(" ") ? chunk.slice(1) : chunk;
    };

    function walk(node, isRoot, parentInvisible, parentWs) {
      if (node.nodeType === 3) {
        if (!parentInvisible) append(node.nodeValue, parentWs);
        return;
      }
      if (node.nodeType !== 1) return;
      const tag = node.tagName;
      const svg = node.namespaceURI === "http://www.w3.org/2000/svg";
      if (SKIP_PAGE_TEXT.has(tag) || (svg && SKIP_SVG.has(tag))) return;
      const style = getComputedStyle(node);
      if (isHiddenNode(node, style)) return;
      if (layout && !svg && style.display !== "contents" && node.getClientRects().length === 0) return;
      if (!isRoot && isOffscreenNode(node, style, rtl)) return;

      const invisible = style.visibility ? isInvisible(style) : parentInvisible;
      const ws = style.whiteSpace || parentWs;
      if (tag === "BR") {
        if (!invisible) flush();
        return;
      }
      const cell = style.display === "table-cell" || (!style.display && (tag === "TD" || tag === "TH"));
      if (cell && line.trim()) line = `${line.trimEnd()}\t`;
      const block = !isRoot && (isBlock(node, style) || (svg && tag === "text"));
      if (block) flush();
      for (const child of node.childNodes) walk(child, false, invisible, ws);
      if (block) flush();
    }

    walk(root, true, false, "");
    flush();
    return lines.join("\n");
  }

  // The links of the page, where they lead: a path for one of the site.
  function links() {
    const seen = new Set();
    const out = [];
    for (const link of document.querySelectorAll("a[href]")) {
      if (!shown(link)) continue;
      const url = new URL(link.getAttribute("href"), location.href);
      const href = url.origin === location.origin ? url.pathname + url.search + url.hash : url.href;
      const text = accessibleName(link);
      const key = `${text}\n${href}`;
      if (seen.has(key) || out.length >= 50) continue;
      seen.add(key);
      out.push({ text, href });
    }
    return out;
  }

  // What the page was rendered with, as the page itself reads it: the size of the window, the
  // colour scheme, the time zone and the safe area, so that a report never says what was asked
  // but what happened. `env()` is read through an element that no one sees.
  function environment() {
    const probe = document.createElement("div");
    probe.style.cssText =
      "position:fixed;visibility:hidden;pointer-events:none;padding:env(safe-area-inset-top,0px) env(safe-area-inset-right,0px) env(safe-area-inset-bottom,0px) env(safe-area-inset-left,0px)";
    document.documentElement.appendChild(probe);
    const padding = getComputedStyle(probe);
    const side = (name) => Math.round(parseFloat(padding.getPropertyValue(name)) || 0);
    const safe = {
      top: side("padding-top"),
      right: side("padding-right"),
      bottom: side("padding-bottom"),
      left: side("padding-left"),
    };
    probe.remove();
    return {
      width: window.innerWidth,
      height: window.innerHeight,
      scale: window.devicePixelRatio,
      dark: window.matchMedia("(prefers-color-scheme: dark)").matches,
      timezone: Intl.DateTimeFormat().resolvedOptions().timeZone,
      safe,
    };
  }

  // The computed properties of an element `--inspect` shows, unless `--style` names others.
  const STYLE = ["display", "position", "overflow", "padding", "margin", "color", "background-color", "font-size", "z-index"];
  const SHOWN = 5;
  const round = (n) => Math.round(n * 10) / 10;

  // How a page names an element a selector can match: `#id`, else `.class`, else its tag.
  function nameOf(el) {
    const tag = el.tagName.toLowerCase();
    if (el.id) return `${tag}#${el.id}`;
    const classes = [...el.classList].slice(0, 2);
    return classes.length ? `${tag}.${classes.join(".")}` : tag;
  }

  // The box and computed style of the elements each `--inspect` selector matches; with a
  // selector that matches nothing, what the page has to pick from.
  function elements() {
    if (!inspect.length) return {};
    const properties = [...new Set([...STYLE, ...styles])];
    let missed = false;
    const found = inspect.map((selector) => {
      let matches;
      try {
        matches = [...document.querySelectorAll(selector)];
      } catch (error) {
        missed = true;
        return { selector, count: 0, error: "is not a valid CSS selector" };
      }
      if (!matches.length) missed = true;
      const shown = matches.slice(0, SHOWN).map((el) => {
        const box = el.getBoundingClientRect();
        const computed = getComputedStyle(el);
        const style = [];
        for (const name of properties) {
          const value = computed.getPropertyValue(name);
          if (value !== "") style.push([name, value]);
        }
        return { name: nameOf(el), x: round(box.x), y: round(box.y), width: round(box.width), height: round(box.height), style };
      });
      return { selector, count: matches.length, shown };
    });
    const out = { elements: found };
    if (missed) {
      const names = new Set();
      for (const el of document.querySelectorAll("[id],[class]")) {
        names.add(el.id ? `#${el.id}` : `.${[...el.classList][0]}`);
        if (names.size >= 20) break;
      }
      out.inspect_candidates = [...names];
    }
    return out;
  }

  // The elements that exist to draw something (a map, a canvas, a video) and have no size: the
  // page renders, raises no error, and shows nothing. Only layout size counts, so a `scale(0)`
  // transition is not a collapse; what is hidden on purpose, or inside something collapsed
  // on purpose, is left out.
  const DRAWN = ".maplibregl-map, .mapboxgl-map, .leaflet-container, .ol-viewport, .gm-style, canvas, video";
  const sized = (el) => ({ name: nameOf(el), width: el.offsetWidth, height: el.offsetHeight });
  const none = (el) => el.offsetWidth === 0 || el.offsetHeight === 0;

  function collapsed() {
    const out = [];
    for (const el of document.querySelectorAll(DRAWN)) {
      if (out.length >= SHOWN * 4) break;
      if (!none(el) || el.getClientRects().length === 0 || isHidden(el)) continue;
      let skip = false;
      let parent = null;
      for (let up = el.parentElement; up; up = up.parentElement) {
        if (none(up) && getComputedStyle(up).overflow !== "visible") skip = true;
        if (up.matches(DRAWN) && none(up)) skip = true;
        if (!parent && up.getClientRects().length) parent = up;
      }
      if (skip) continue;
      const style = getComputedStyle(el);
      out.push({ ...sized(el), display: style.display, position: style.position, parent: parent && sized(parent) });
    }
    return { collapsed: out };
  }

  // The fields of the page's forms, with what they hold: a password is never sent.
  function fields() {
    const out = [];
    for (const field of fieldElements()) {
      if (out.length >= 50) break;
      const type = (field.getAttribute("type") || field.tagName).toLowerCase();
      const label = collapse(
        accessibleName(field) || field.name || field.getAttribute("placeholder") || field.getAttribute("title") || type,
      );
      let value;
      if (type === "password") value = field.value ? "(hidden)" : "";
      else if (type === "checkbox" || type === "radio") value = field.checked ? "checked" : "not checked";
      else if (type === "file") value = field.files?.length ? `${field.files.length} file(s)` : "";
      else if (field.tagName === "SELECT") value = field.selectedOptions?.[0]?.innerText?.trim() ?? field.value;
      else value = field.value;
      out.push({ label, value, disabled: field.disabled === true });
    }
    return out;
  }

  function safe(value) {
    try {
      return JSON.stringify(value);
    } catch {
      return String(value);
    }
  }

  // ---- Actions: what `--fill` and `--click` do ----

  const norm = (text) => collapse(text).toLowerCase();
  const fieldShown = (field, type) =>
    shown(field) ||
    ((type === "checkbox" || type === "radio") && !isHidden(field) && [...(field.labels ?? [])].some(shown));

  // The fields a person can type in or choose, as the report lists them.
  function fieldElements() {
    return [...document.querySelectorAll("input, select, textarea")].filter((field) => {
      const type = (field.getAttribute("type") || field.tagName).toLowerCase();
      return type !== "hidden" && type !== "submit" && type !== "button" && fieldShown(field, type);
    });
  }

  // The names a field answers to, by rule: its accessible name, then its `name`, placeholder, title.
  const fieldRules = [
    (field) => [accessibleName(field)],
    (field) => [field.name],
    (field) => [field.getAttribute("placeholder")],
    (field) => [field.getAttribute("title")],
  ];

  function fieldsNamed(text) {
    const want = norm(text);
    for (const rule of fieldRules) {
      const found = fieldElements().filter((field) => rule(field).some((name) => norm(name) === want));
      if (found.length) return found;
    }
    return [];
  }

  function describeField(field) {
    const label = norm(accessibleName(field));
    const name = field.name || "";
    return label && name && label !== name.toLowerCase()
      ? `${label} (${name})`
      : label || name || field.getAttribute("placeholder") || field.getAttribute("title") || field.tagName.toLowerCase();
  }

  const clickable = "button, a[href], [role=button], input[type=submit], input[type=button], summary";
  const textOf = (el) => norm(accessibleName(el));

  function controlsNamed(text) {
    const want = norm(text);
    const found = new Set();
    for (const el of document.querySelectorAll(clickable)) {
      if (shown(el) && textOf(el) === want) found.add(el);
    }
    // The name of a checkbox or a radio is its label's.
    if (!found.size) {
      for (const label of document.querySelectorAll("label")) {
        const control = label.control;
        if (
          control &&
          shown(label) &&
          !isHidden(control) &&
          ["checkbox", "radio"].includes(control.type) &&
          norm(accessibleName(control)) === want
        ) {
          found.add(control);
        }
      }
    }
    return [...found];
  }

  // Sets what the page's own framework reads: the native setter, then the events a person's
  // typing makes, since React ignores a value it did not see change.
  function write(field, value) {
    const proto =
      field.tagName === "TEXTAREA"
        ? HTMLTextAreaElement.prototype
        : field.tagName === "SELECT"
          ? HTMLSelectElement.prototype
          : HTMLInputElement.prototype;
    Object.getOwnPropertyDescriptor(proto, "value").set.call(field, value);
    field.dispatchEvent(new Event("input", { bubbles: true }));
    field.dispatchEvent(new Event("change", { bubbles: true }));
  }

  const refuse = (cause, detail, candidates) => ({ ok: false, cause, detail, candidates: (candidates ?? []).slice(0, 30) });

  // What `text` names: the only match of the whole of it, or, for `name#2`, the second match
  // of `name`, in document order. A name that holds `#2` is still found whole.
  function pick(text, find) {
    let found = find(text);
    let name = text;
    let nth = 0;
    const numbered = !found.length && /^(.*\S)#([1-9]\d*)$/.exec(text);
    if (numbered) {
      name = numbered[1];
      nth = Number(numbered[2]);
      found = find(name);
    }
    const el = nth ? found[nth - 1] : found.length === 1 ? found[0] : undefined;
    return { el, found, name, nth };
  }

  // The refusal of a name that has matches, none of them picked: each one as it is written
  // to be picked, what it is, and how many there are.
  function unpicked(text, { found, name, nth }) {
    const numbers = found.map((_, i) => `${norm(name)}#${i + 1}`);
    return {
      ...refuse(nth ? "none" : "several", text, numbers),
      total: found.length,
      about: found.slice(0, 30).map(about),
    };
  }

  // What tells one match from another: its tag, a field's `name`, and the last shown heading
  // before it, or the legend or caption of what holds it.
  function about(el) {
    const parts = [el.tagName.toLowerCase()];
    if (el.matches("input, select, textarea") && el.name) parts.push(`name ${el.name}`);
    let under = "";
    for (const title of document.querySelectorAll("h1, h2, h3, h4, h5, h6, [role=heading], legend, caption")) {
      if (title.contains(el) || !(title.compareDocumentPosition(el) & Node.DOCUMENT_POSITION_FOLLOWING)) continue;
      // A legend or a caption titles its own group only, not what comes after it.
      if (title.matches("legend, caption") && !title.parentElement.contains(el)) continue;
      if (shown(title)) under = accessibleName(title).slice(0, 60) || under;
    }
    if (under) parts.push(`under "${under}"`);
    return parts.join(", ");
  }

  function fill(spec) {
    const at = spec.indexOf("=");
    if (at < 1) return refuse("unusable", "a fill is `label=value`", []);
    const [label, value] = [spec.slice(0, at), spec.slice(at + 1)];
    const picked = pick(label, fieldsNamed);
    const field = picked.el;
    if (!field) {
      return picked.found.length ? unpicked(label, picked) : refuse("none", label, fieldElements().map(describeField));
    }
    const type = (field.getAttribute("type") || field.tagName).toLowerCase();
    if (field.disabled || field.readOnly) return refuse("unusable", `\`${label}\` is disabled`, []);
    if (type === "file") return refuse("unusable", `\`${label}\` is a file field, which --fill does not fill`, []);
    if (type === "checkbox" || type === "radio") {
      const want = { checked: true, "not checked": false }[norm(value)];
      if (want === undefined) return refuse("unusable", `\`${label}\` is a ${type}: its value is \`checked\` or \`not checked\``, []);
      if (field.checked !== want) field.click();
      return { ok: true, detail: describeField(field) };
    }
    if (field.tagName === "SELECT") {
      const option = [...field.options].find((o) => norm(o.text) === norm(value) || o.value === value);
      if (!option) {
        return refuse("unusable", `\`${label}\` has no option \`${value}\``, [...field.options].map((o) => o.text.trim()));
      }
      write(field, option.value);
      return { ok: true, detail: describeField(field) };
    }
    field.focus();
    write(field, value);
    return { ok: true, detail: describeField(field) };
  }

  function click(text) {
    const picked = pick(text, controlsNamed);
    const el = picked.el;
    if (!el) {
      if (picked.found.length) return unpicked(text, picked);
      return refuse("none", text, [...document.querySelectorAll(clickable)].filter(shown).map(textOf).filter(Boolean));
    }
    if (el.disabled || el.getAttribute("aria-disabled") === "true") return refuse("unusable", `\`${text}\` is disabled`, []);
    el.click();
    return { ok: true, detail: textOf(el) };
  }

  if (!render) return;
  window.addEventListener("load", () => {
    changed = Date.now();
  });
  // One budget for the whole rendering, its actions and its navigations included.
  const started = stored?.started ?? Date.now();
  // Sent before the CLI stops waiting: what a page that never settles showed meanwhile.
  const deadline = started + Math.max(render.budget - 1000, 500);
  let actions = stored?.actions ?? null;
  // The elements `--inspect` asks for, and the computed properties `--style` adds.
  let inspect = stored?.inspect ?? [];
  let styles = stored?.styles ?? [];
  let index = stored?.index ?? 0;
  const done = stored?.done ?? [];
  const visited = stored?.visited ?? [];
  let failed = null;
  let finished = false;

  const here = () => location.pathname + location.search;
  const save = () => {
    if (finished) return;
    try {
      sessionStorage.setItem(
        STORE,
        JSON.stringify({ token: render.token, started, actions, inspect, styles, index, done, visited, errors, calls }),
      );
    } catch {}
  };
  // A page that goes away answers no more: its calls in flight are the page's, cancelled.
  window.addEventListener("pagehide", () => {
    for (const call of calls) if (call.status === null && !call.cancelled) call.cancelled = true;
    save();
  });
  if (!visited.length) visited.push(here());

  const finish = (settled) => {
    finished = true;
    clearInterval(timer);
    try {
      sessionStorage.removeItem(STORE);
    } catch {}
    document.cookie = "balise_page=; Path=/; Max-Age=0";
    send("/__balise/page", {
      method: "POST",
      headers: { "content-type": "application/json" },
      body: JSON.stringify({
        token: render.token,
        page: here(),
        settled,
        text: visibleText(document.body),
        links: links(),
        fields: fields(),
        environment: environment(),
        ...elements(),
        ...collapsed(),
        errors,
        calls,
        channels: [...channels].map(([channel, state]) => ({ channel, state })),
        actions: done,
        visited,
        failed_action: failed,
      }),
      keepalive: true,
    }).catch(() => {});
  };

  // Runs the next action, once the page has settled; a refused one stops the run.
  const act = () => {
    const [kind, ...rest] = String(actions[index]).split(" ");
    const text = rest.join(" ");
    const result = kind === "fill" ? fill(text) : kind === "click" ? click(text) : refuse("unusable", `no action \`${kind}\``, []);
    if (!result.ok) {
      const { ok, ...refusal } = result;
      failed = { kind, text, ...refusal };
      finish(true);
      return;
    }
    index += 1;
    done.push({ kind, text, detail: result.detail });
    // A fill is followed by a short wait: only the page's own reaction to it.
    changed = kind === "fill" ? Date.now() - 400 : Date.now();
    setTimeout(() => {
      if (visited[visited.length - 1] !== here()) visited.push(here());
      save();
    }, 0);
    save();
  };

  const timer = setInterval(() => {
    const now = Date.now();
    if (actions === null) {
      if (now >= deadline) finish(false);
      return;
    }
    if (document.readyState === "complete" && pending === 0 && now - changed >= 500) {
      if (visited[visited.length - 1] !== here()) visited.push(here());
      if (index < actions.length) act();
      else finish(true);
    } else if (now >= deadline) finish(false);
  }, 100);

  if (actions === null) {
    send(`/__balise/page/actions?token=${render.token}`)
      .then((answer) => (answer.ok ? answer.json() : {}))
      .catch(() => ({}))
      .then((asked) => {
        // What the CLI asked: the actions to run, the elements to inspect, the properties to read.
        const plan = Array.isArray(asked) ? { actions: asked } : (asked ?? {});
        actions = Array.isArray(plan.actions) ? plan.actions : [];
        inspect = Array.isArray(plan.inspect) ? plan.inspect : [];
        styles = Array.isArray(plan.style) ? plan.style : [];
        save();
      });
  }
})();
