// Added by `balise dev` to each page of the front end it serves, never built into it: what
// the page throws goes to the dev server's logs, and each call to the API says the page
// that made it. Rendered by `balise page`, the page also sends, once it has settled, its
// text, its console errors and its calls to the API.
(() => {
  const base = __BALISE_API_BASE__;
  const send = window.fetch.bind(window);
  const sent = new Set();

  // `balise page`'s rendering, which its cookie marks: `<token>.<milliseconds to settle>`.
  const mark = document.cookie
    .split("; ")
    .find((cookie) => cookie.startsWith("balise_page="))
    ?.slice("balise_page=".length)
    .split(".");
  const render = mark && mark.length === 2 ? { token: mark[0], budget: Number(mark[1]) } : null;
  const errors = [];
  const calls = [];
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

  function safe(value) {
    try {
      return JSON.stringify(value);
    } catch {
      return String(value);
    }
  }

  if (!render) return;
  window.addEventListener("load", () => {
    changed = Date.now();
  });
  const started = Date.now();
  // Sent before the CLI stops waiting: what a page that never settles showed meanwhile.
  const deadline = started + Math.max(render.budget - 1000, 500);
  const finish = (settled) => {
    clearInterval(timer);
    document.cookie = "balise_page=; Path=/; Max-Age=0";
    send("/__balise/page", {
      method: "POST",
      headers: { "content-type": "application/json" },
      body: JSON.stringify({
        token: render.token,
        page: location.pathname + location.search,
        settled,
        text: document.body?.innerText ?? "",
        errors,
        calls,
      }),
      keepalive: true,
    }).catch(() => {});
  };
  const timer = setInterval(() => {
    const now = Date.now();
    if (document.readyState === "complete" && pending === 0 && now - changed >= 500) finish(true);
    else if (now >= deadline) finish(false);
  }, 100);
})();
