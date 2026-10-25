// Added by `balise dev` to each page of the front end it serves, never built into it: what
// the page throws goes to the dev server's logs, and each call to the API says the page
// that made it.
(() => {
  const base = __BALISE_API_BASE__;
  const send = window.fetch.bind(window);
  const sent = new Set();

  const report = (message, stack) => {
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

  window.fetch = (input, init) => {
    const request = input instanceof Request ? input : null;
    const url = new URL(request ? request.url : String(input), location.href);
    const api = url.origin === location.origin && (url.pathname === base || url.pathname.startsWith(`${base}/`));
    if (!api) return send(input, init);
    const headers = new Headers(init?.headers ?? request?.headers);
    headers.set("x-balise-page", location.pathname);
    return send(input, { ...init, headers });
  };
})();
