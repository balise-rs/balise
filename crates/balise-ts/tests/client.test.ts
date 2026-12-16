// The generated client of `tests/client/`, run by Node against a fake `fetch` and
// `EventSource`: what it sends and subscribes to, and what it makes of the answers and
// frames. Run by `cargo test -p balise-ts`.

import assert from "node:assert/strict";
import { mock, test } from "node:test";

import { configure, orders, shops, subscribe, validate } from "./client/index.ts";
import type { ChannelStatus, OrderView } from "./client/index.ts";

interface Sent {
  url: string;
  method: string;
  body: unknown;
}

/** Answers each call with `status` and `body`, and keeps what was sent. */
function answer(status: number, body?: unknown): Sent[] {
  const sent: Sent[] = [];
  configure({
    origin: "http://app.test",
    fetch: (async (url: string, init: RequestInit) => {
      sent.push({ url, method: String(init.method), body: init.body });
      const text = body === undefined ? null : JSON.stringify(body);
      return new Response(text, { status, headers: { "content-type": "application/json" } });
    }) as typeof fetch,
  });
  return sent;
}

test("a page is read with the client's names", async () => {
  const sent = answer(200, {
    items: [{ id: "order_1", quantity: 2, unit_price_cents: 450, note: null, contact: "a@b.fr", status: "pending", created_at: "2026-10-24T10:00:00Z" }],
    next_cursor: "abc",
    prev_cursor: null,
    has_more: true,
    total: null,
    total_estimated: false,
  });
  const res = await orders.list({ query: { status: "pending", perPage: 10 } });
  assert.equal(sent[0].url, "http://app.test/api/orders?status=pending&per_page=10");
  assert.ok(res.ok);
  assert.equal(res.data.items[0].unitPriceCents, 450);
  assert.equal(res.data.items[0].createdAt, "2026-10-24T10:00:00Z");
  assert.equal(res.data.nextCursor, "abc");
  assert.equal(res.data.hasMore, true);
  assert.equal(res.data.totalEstimated, false);
  assert.equal(orders.list.page?.mode, "cursor");
});

test("a body is sent with the API's names, nested ones included", async () => {
  const sent = answer(201, { display_name: "Corner", address: { street: "1 rue", zip_code: null }, tags: [], rating: null });
  const res = await shops.create({
    body: { displayName: "Corner", size: "small", address: { street: "1 rue", zipCode: "75001" }, lines: [{ sku: "a", quantity: 1 }] },
  });
  assert.deepEqual(JSON.parse(String(sent[0].body)), {
    display_name: "Corner",
    size: "small",
    address: { street: "1 rue", zip_code: "75001" },
    lines: [{ sku: "a", quantity: 1 }],
  });
  assert.ok(res.ok);
  assert.equal(res.status, 201);
  assert.equal(res.data.displayName, "Corner");
  assert.equal(res.data.address.zipCode, null);
});

test("the keys of a map are left as they are, the structs its values hold are converted", async () => {
  const sent = answer(201, { display_name: "Corner", address: { street: "1 rue", zip_code: null }, tags: [], rating: null, prices: { USD_ex: 1.08 } });
  const res = await shops.create({
    body: {
      displayName: "Corner",
      size: "small",
      address: { street: "1 rue" },
      lines: [],
      stock: { my_key: { sku: "a", quantity: 1 } },
    },
  });
  assert.deepEqual(JSON.parse(String(sent[0].body)).stock, { my_key: { sku: "a", quantity: 1 } });
  assert.ok(res.ok);
  assert.deepEqual(res.data.prices, { USD_ex: 1.08 });
});

test("path parameters fill the path, and nothing comes back from a 204", async () => {
  const sent = answer(204);
  const res = await orders.delete({ params: { id: "order_7" as never } });
  assert.equal(sent[0].url, "http://app.test/api/orders/order_7");
  assert.equal(sent[0].method, "DELETE");
  assert.deepEqual(res, { ok: true, status: 204, data: undefined });
});

test("an error names its fields as the client does", async () => {
  answer(422, {
    error: {
      code: "VAL0001",
      message: "Invalid fields: address.zip_code, lines.0.sku",
      fields: {
        "address.zip_code": { code: "VAL0006", message: "must have at most 20 characters" },
        "lines.0.sku": { code: "VAL0004", message: "is required" },
      },
      request_id: "req_1",
    },
  });
  const res = await shops.create({
    body: { displayName: "Corner", size: "small", address: { street: "1" }, lines: [] },
  });
  assert.ok(!res.ok);
  assert.equal(res.error.code, "VAL0001");
  assert.equal(res.error.requestId, "req_1");
  assert.deepEqual(Object.keys(res.error.fields), ["address.zipCode", "lines.0.sku"]);
});

test("files go as multipart, and those the route refuses are never sent", async () => {
  const png = (size: number) => new File([new Uint8Array(size)], "logo.png", { type: "image/png" });
  const pdf = () => new File(["%PDF"], "a.pdf", { type: "application/pdf" });
  const sent = answer(204);

  const ok = await shops.uploadLogo({ params: { shopId: 3 }, body: { caption: "New", logo: png(10), documents: [pdf(), pdf()] } });
  assert.ok(ok.ok);
  const form = sent[0].body as FormData;
  assert.equal(form.get("caption"), "New");
  assert.equal(form.getAll("documents").length, 2);
  assert.equal((form.get("logo") as File).name, "logo.png");

  const large = await shops.uploadLogo({ params: { shopId: 3 }, body: { logo: png(3 * 1024 * 1024), documents: [pdf()] } });
  assert.ok(!large.ok);
  assert.equal(large.error.code, "FILE0001");
  assert.equal(large.error.message, "`logo` is larger than its limit of 2 MB");
  const text = new File(["x"], "a.txt", { type: "text/plain" });
  const wrong = await shops.uploadLogo({ params: { shopId: 3 }, body: { logo: text, documents: [pdf()] } });
  assert.ok(!wrong.ok && wrong.error.code === "FILE0002");
  const many = await shops.uploadLogo({ params: { shopId: 3 }, body: { logo: png(1), documents: [pdf(), pdf(), pdf(), pdf()] } });
  assert.ok(!many.ok && many.error.code === "FILE0003");
  assert.equal(sent.length, 1);
});

test("a stored file is never fetched: its URL goes to the browser", () => {
  const sent = answer(200);
  assert.equal(shops.logo.url({ params: { shopId: 3 } }), "http://app.test/api/shops/3/logo");
  assert.equal(sent.length, 0);
});

test("an API that cannot be reached is HTTP0015", async () => {
  configure({
    fetch: (async () => {
      throw new TypeError("fetch failed");
    }) as typeof fetch,
  });
  const res = await orders.get({ params: { id: "order_1" as never } });
  assert.ok(!res.ok);
  assert.equal(res.error.code, "HTTP0015");
  assert.equal(res.error.status, 0);
});

test("the rules are the API's, with its codes, rules, params and messages", () => {
  const rule = (code: string, rule: string, params: Record<string, unknown>, message: string) => ({ code, rule, params, message });
  assert.deepEqual(validate("CreateOrder", { unitPriceCents: 0, contact: "not an address", quantity: 3 }), {
    unitPriceCents: rule("VAL0006", "min", { min: 1 }, "must be at least 1"),
    contact: rule("VAL0006", "email", {}, "must be an email address"),
  });
  assert.deepEqual(validate("CreateOrder", { quantity: 101 }), {
    quantity: rule("VAL0006", "max", { max: 100 }, "must be at most 100"),
    unitPriceCents: rule("VAL0004", "required", {}, "is required"),
    contact: rule("VAL0004", "required", {}, "is required"),
  });
  assert.deepEqual(
    validate("CreateShop", {
      displayName: "é",
      size: "medium",
      website: "ftp://x",
      address: { street: "1", zipCode: "x".repeat(21) },
      lines: [{ sku: "", quantity: 0 }],
    }),
    {
      displayName: rule("VAL0006", "length", { min: 2, max: 80, unit: "characters" }, "must have from 2 to 80 characters"),
      website: rule("VAL0006", "url", {}, "must be an http or https URL"),
      size: rule("VAL0006", "one_of", { values: ["small", "large"] }, "must be one of `small`, `large`"),
      "address.zipCode": rule("VAL0006", "length", { max: 20, unit: "characters" }, "must have at most 20 characters"),
      "lines.0.sku": rule("VAL0006", "length", { min: 1, unit: "characters" }, "must have at least 1 characters"),
      "lines.0.quantity": rule("VAL0006", "min", { min: 1 }, "must be at least 1"),
    },
  );
  // A refused text carries its own message, whatever its ASCII case; an accent is not folded.
  const work = rule("VAL0006", "refuse", { by: "ends_with", values: ["@gmail.com", "@Yahoo.fr"] }, 'must be a "work" address');
  assert.deepEqual(validate("CreateOrder", { unitPriceCents: 1, contact: "Ana@GMAIL.com" }), { contact: work });
  assert.deepEqual(validate("CreateOrder", { unitPriceCents: 1, contact: "ana@yahoo.FR" }), { contact: work });
  assert.deepEqual(validate("CreateOrder", { unitPriceCents: 1, contact: "ana@acme.fr" }), {});
  assert.deepEqual(validate("UpdateOrder", {}), { updatedAt: rule("VAL0004", "required", {}, "is required") });
  assert.deepEqual(validate("UpdateOrder", { updatedAt: "2026-10-24T10:00:00Z" }), {});
});

test("a group of fields one of which is required gives the API's errors, on each field", () => {
  const rule = (code: string, rule: string, params: Record<string, unknown>, message: string) => ({ code, rule, params, message });
  const pair = { fields: ["listing_url", "content"] };
  const both = {
    listingUrl: rule("VAL0006", "at_least_one", pair, "is required unless `content` is given"),
    content: rule("VAL0006", "at_least_one", pair, "is required unless `listing_url` is given"),
  };
  // Neither given: absent, null, "" and an empty list are not; the third field is in another group.
  const third = { fields: ["content", "notes"] };
  const all = {
    ...both,
    content: rule("VAL0006", "at_least_one", pair, "is required unless `listing_url` is given"),
    notes: rule("VAL0006", "at_least_one", third, "is required unless `content` is given"),
  };
  assert.deepEqual(validate("ImportListing", {}), all);
  assert.deepEqual(validate("ImportListing", { listingUrl: null, content: "", notes: [] }), all);
  // One given, whitespace being a value: the group is met, the other group is not.
  assert.deepEqual(validate("ImportListing", { content: " " }), {});
  assert.deepEqual(validate("ImportListing", { listingUrl: "https://a.example.com" }), {
    content: rule("VAL0006", "at_least_one", third, "is required unless `notes` is given"),
    notes: rule("VAL0006", "at_least_one", third, "is required unless `content` is given"),
  });
  // A field with its own error keeps it; the other one says what is missing.
  assert.deepEqual(validate("ImportListing", { listingUrl: "ftp://x", notes: ["a"] }), {
    listingUrl: rule("VAL0006", "url", {}, "must be an http or https URL"),
  });
  assert.deepEqual(validate("ImportListing", { listingUrl: "", notes: ["a"] }), {
    listingUrl: rule("VAL0006", "url", {}, "must be an http or https URL"),
    content: rule("VAL0006", "at_least_one", pair, "is required unless `listing_url` is given"),
  });
});

/** The French of an app that keeps its words in one table, keyed by rule for a field and by code otherwise. */
const fr: Record<string, (params: any) => string> = {
  required: () => "est obligatoire",
  min: ({ min }) => `doit être au moins ${min}`,
  length: ({ min, max, unit }) => `doit contenir de ${min} à ${max} ${unit === "items" ? "éléments" : "caractères"}`,
  file_size: ({ limit }) => `dépasse ${limit}`,
  HTTP0015: () => "L'API ne répond pas",
  HTTP0017: () => "Appel annulé",
  ORD0002: ({ max }) => `Une commande a au plus ${max} lignes`,
};

test("messages show the app's own text where the client builds an error, and undefined keeps the English", async () => {
  configure({ messages: (error) => fr[error.rule || error.code]?.(error.params) });
  try {
    // The client's own check.
    const checked = validate("CreateShop", { displayName: "é", size: "small", website: "ftp://x" });
    assert.equal(checked.displayName.message, "doit contenir de 2 à 80 caractères");
    assert.equal(checked.website.message, "must be an http or https URL");
    assert.equal(checked.displayName.rule, "length");
    assert.equal(validate("UpdateOrder", {}).updatedAt.message, "est obligatoire");

    // The API's answer: fields by rule, the error by code, the English kept where nothing is given.
    answer(409, {
      error: {
        code: "ORD0002",
        message: "An order has at most 20 lines",
        params: { max: "20" },
        fields: { unit_price_cents: { code: "VAL0006", rule: "min", params: { min: 1 }, message: "must be at least 1" } },
        request_id: "req_1",
      },
    });
    const res = await orders.create({ body: { unitPriceCents: 1, contact: "a@b.fr" } });
    assert.ok(!res.ok);
    assert.equal(res.error.message, "Une commande a au plus 20 lignes");
    assert.deepEqual(res.error.params, { max: "20" });
    assert.equal(res.error.fields.unitPriceCents.message, "doit être au moins 1");
    assert.equal(res.error.fields.unitPriceCents.rule, "min");

    // The errors of the client itself.
    configure({ fetch: (async () => { throw new TypeError("fetch failed"); }) as typeof fetch });
    const down = await orders.get({ params: { id: "order_1" as never } });
    assert.ok(!down.ok);
    assert.equal(down.error.message, "L'API ne répond pas");
    assert.equal(down.error.params.path, "/api/orders/order_1");

    // A file refused before it is sent.
    answer(204);
    const big = new File([new Uint8Array(3 * 1024 * 1024)], "logo.png", { type: "image/png" });
    const refused = await shops.uploadLogo({ params: { shopId: 3 }, body: { logo: big, documents: [] } });
    assert.ok(!refused.ok);
    assert.equal(refused.error.message, "dépasse 2 MB");
    assert.equal(refused.error.fields.logo.message, "dépasse 2 MB");
    assert.deepEqual(refused.error.params, { field: "logo", limit: "2 MB" });
  } finally {
    configure({ messages: undefined });
  }
});

test("a language switch applies to the next error, and the English comes back without a hook", () => {
  const english = validate("UpdateOrder", {}).updatedAt.message;
  assert.equal(english, "is required");
  configure({ messages: () => "obligatoire" });
  assert.equal(validate("UpdateOrder", {}).updatedAt.message, "obligatoire");
  configure({ messages: () => "required!" });
  assert.equal(validate("UpdateOrder", {}).updatedAt.message, "required!");
  configure({ messages: undefined });
  assert.equal(validate("UpdateOrder", {}).updatedAt.message, english);
});

test("an answer from an API older than rule and params is read as no rule and no params", async () => {
  answer(422, {
    error: {
      code: "VAL0001",
      message: "Invalid fields: unit_price_cents",
      fields: { unit_price_cents: { code: "VAL0006", message: "must be at least 1" } },
      request_id: "req_1",
    },
  });
  const seen: unknown[] = [];
  configure({ messages: (error) => (seen.push(error), undefined) });
  try {
    const res = await orders.create({ body: { unitPriceCents: 0, contact: "a@b.fr" } });
    assert.ok(!res.ok);
    assert.deepEqual(res.error.fields.unitPriceCents, { code: "VAL0006", rule: "", params: {}, message: "must be at least 1" });
    assert.deepEqual(res.error.params, {});
    assert.equal(res.error.fields.unitPriceCents.message, "must be at least 1");
    assert.equal(seen.length, 2);
  } finally {
    configure({ messages: undefined });
  }
});

test("an aborted call gives HTTP0017 and never rejects, at any moment", async () => {
  const hang = ((_: string, init: RequestInit) =>
    new Promise((_resolve, reject) => {
      init.signal?.addEventListener("abort", () => reject(init.signal?.reason));
    })) as typeof fetch;
  configure({ origin: "http://app.test", fetch: hang });

  // During the request.
  const controller = new AbortController();
  const pending = orders.list({}, { signal: controller.signal });
  controller.abort(new Error("typed further"));
  const during = await pending;
  assert.equal(during.ok, false);
  assert.equal(!during.ok && during.error.code, "HTTP0017");
  assert.equal(!during.ok && during.error.status, 0);

  // Before the call: nothing is sent.
  let sent = 0;
  configure({ origin: "http://app.test", fetch: ((...args: Parameters<typeof fetch>) => (sent++, hang(...args))) as typeof fetch });
  const before = new AbortController();
  before.abort();
  const early = await orders.list({}, { signal: before.signal });
  assert.equal(!early.ok && early.error.code, "HTTP0017");
  assert.equal(sent, 0);

  // While the answer is read.
  const reading = new AbortController();
  configure({
    origin: "http://app.test",
    fetch: (async () => ({
      ok: true,
      status: 200,
      type: "basic",
      json: () => new Promise((_resolve, reject) => reading.signal.addEventListener("abort", () => reject(reading.signal.reason))),
    })) as unknown as typeof fetch,
  });
  const late = orders.list({}, { signal: reading.signal });
  setTimeout(() => reading.abort(), 0);
  const read = await late;
  assert.equal(!read.ok && read.error.code, "HTTP0017");

  // A failure that is not an abort stays HTTP0015.
  configure({ origin: "http://app.test", fetch: (async () => { throw new TypeError("down"); }) as typeof fetch });
  const failed = await orders.list({});
  assert.equal(!failed.ok && failed.error.code, "HTTP0015");
});

/** An `EventSource` the tests drive: what the server would send, or the connection lost. */
class Source {
  static opened: Source[] = [];
  onmessage: ((message: { data: string }) => void) | null = null;
  onerror: (() => void) | null = null;
  closed = false;
  url: string;
  constructor(url: string) {
    this.url = url;
    Source.opened.push(this);
  }
  close(): void {
    this.closed = true;
  }
  send(frame: unknown): void {
    this.onmessage?.({ data: JSON.stringify(frame) });
  }
  /** The connections still open. */
  static live(): Source[] {
    return Source.opened.filter((source) => !source.closed);
  }
}

/** The client's changes of subscriptions are applied once the current task is done. */
const settled = () => Promise.resolve();

const channels = (...paths: string[]) =>
  `http://app.test/api/_channels?${paths.map((p) => `c=${encodeURIComponent(p)}`).join("&")}`;

/** What one subscriber is told. */
function listener() {
  const told = { events: [] as OrderView[], statuses: [] as string[] };
  const handlers = {
    onEvent: (event: OrderView) => told.events.push(event),
    onStatus: (status: ChannelStatus, error: { code: string } | null) =>
      told.statuses.push(error === null ? status : `${status} ${error.code}`),
  };
  return { told, handlers };
}

const wireOrder = { id: "order_1", quantity: 2, unit_price_cents: 450, note: null, contact: "a@b.fr", status: "pending", created_at: "2026-10-24T10:00:00Z" };

test("the subscriptions of a page share one connection, opened again when they change", async (t) => {
  mock.timers.enable({ apis: ["setTimeout"] });
  t.after(() => mock.timers.reset());
  configure({ origin: "http://app.test", EventSource: Source as unknown as typeof EventSource });
  Source.opened = [];
  const a = listener();
  const b = listener();
  const stopA = subscribe(orders.live, { params: { shopId: 3 } }, a.handlers);
  const stopB = subscribe(orders.live, { params: { shopId: 3 } }, b.handlers);
  await settled();
  assert.deepEqual(Source.opened.map((s) => s.url), [channels("/shops/3/orders/live")]);
  const [first] = Source.opened;
  first.send({ channel: "/shops/3/orders/live", subscribed: true });
  first.send({ channel: "/shops/3/orders/live", event: wireOrder });
  assert.deepEqual(a.told.statuses, ["connecting", "open"]);
  assert.deepEqual(b.told.statuses, ["connecting", "open"]);
  assert.equal(a.told.events[0].unitPriceCents, 450);
  assert.equal(b.told.events.length, 1);

  // Another shop: one connection again, with both.
  const c = listener();
  const stopC = subscribe(orders.live, { params: { shopId: 4 } }, c.handlers);
  await settled();
  // The new connection opens beside the old one, which closes once the new is subscribed.
  assert.ok(!first.closed);
  assert.deepEqual(Source.live().map((s) => s.url), [
    channels("/shops/3/orders/live"),
    channels("/shops/3/orders/live", "/shops/4/orders/live"),
  ]);
  const second = Source.opened[1];
  second.send({ channel: "/shops/3/orders/live", subscribed: true });
  assert.ok(!first.closed, "shop 4 is not subscribed yet");
  second.send({ channel: "/shops/4/orders/live", subscribed: true });
  // The old one is listened to a moment more, for what it had already sent.
  assert.ok(!first.closed);
  mock.timers.tick(2000);
  assert.ok(first.closed);
  assert.deepEqual(Source.live(), [second]);
  // Unsubscribed, then subscribed again in the same task, as React does: nothing changes.
  stopC();
  const stopC2 = subscribe(orders.live, { params: { shopId: 4 } }, c.handlers);
  await settled();
  assert.equal(Source.opened.length, 2);

  stopA();
  await settled();
  assert.equal(Source.opened.length, 2, "shop 3 still has a subscriber");
  stopB();
  stopC2();
  await settled();
  assert.deepEqual(Source.live(), []);
});

test("a refused subscription is not asked again; the others are", async (t) => {
  mock.timers.enable({ apis: ["setTimeout"] });
  t.after(() => mock.timers.reset());
  configure({ origin: "http://app.test", EventSource: Source as unknown as typeof EventSource });
  Source.opened = [];
  const refused = listener();
  const allowed = listener();
  const stopRefused = subscribe(orders.live, { params: { shopId: 0 } }, refused.handlers);
  const stopAllowed = subscribe(orders.live, { params: { shopId: 1 } }, allowed.handlers);
  await settled();
  const [source] = Source.opened;
  source.send({ channel: "/shops/0/orders/live", status: 403, error: { code: "SHP0001", message: "This shop is closed to you" } });
  source.send({ channel: "/shops/1/orders/live", subscribed: true });
  assert.deepEqual(refused.told.statuses, ["connecting", "refused SHP0001"]);

  // Another subscriber of the refused shop is told so, and nothing is asked.
  const again = listener();
  const stopAgain = subscribe(orders.live, { params: { shopId: 0 } }, again.handlers);
  assert.deepEqual(again.told.statuses, ["refused SHP0001"]);
  const other = listener();
  const stopOther = subscribe(orders.live, { params: { shopId: 2 } }, other.handlers);
  await settled();
  assert.deepEqual(Source.live().map((s) => s.url), [
    channels("/shops/0/orders/live", "/shops/1/orders/live"),
    channels("/shops/1/orders/live", "/shops/2/orders/live"),
  ]);
  // A channel refused by the new connection counts as answered too.
  Source.opened[1].send({ channel: "/shops/1/orders/live", subscribed: true });
  Source.opened[1].send({ channel: "/shops/2/orders/live", status: 403, error: { code: "SHP0001", message: "This shop is closed to you" } });
  mock.timers.tick(2000);
  assert.deepEqual(Source.live(), [Source.opened[1]]);
  assert.deepEqual(other.told.statuses, ["connecting", "refused SHP0001"]);

  for (const stop of [stopRefused, stopAllowed, stopAgain, stopOther]) stop();
  await settled();
  assert.deepEqual(Source.live(), []);
});

test("a connection lost is opened again, later each time, and its subscriptions told", async () => {
  configure({ origin: "http://app.test", EventSource: Source as unknown as typeof EventSource });
  Source.opened = [];
  mock.timers.enable({ apis: ["setTimeout"] });
  // The longest of the waits it draws.
  mock.method(Math, "random", () => 1);
  try {
    const one = listener();
    const stop = subscribe(orders.live, { params: { shopId: 5 } }, one.handlers);
    await settled();
    Source.opened[0].send({ channel: "/shops/5/orders/live", subscribed: true });

    // The server closes it: too slow to read its events.
    Source.opened[0].send({ closed: { code: "RT0001", message: "Too slow" } });
    assert.ok(Source.opened[0].closed);
    assert.deepEqual(one.told.statuses, ["connecting", "open", "closed RT0001"]);
    mock.timers.tick(999);
    assert.equal(Source.opened.length, 1);
    mock.timers.tick(1);
    assert.equal(Source.opened.length, 2);

    // No answer: the wait doubles, until a subscription is allowed.
    Source.opened[1].onerror?.();
    assert.deepEqual(one.told.statuses.at(-1), "closed HTTP0015");
    mock.timers.tick(1999);
    assert.equal(Source.opened.length, 2);
    mock.timers.tick(1);
    assert.equal(Source.opened.length, 3);
    Source.opened[2].send({ channel: "/shops/5/orders/live", subscribed: true });
    assert.deepEqual(one.told.statuses.at(-1), "open");

    // Unsubscribed while it waits: it is not opened again.
    Source.opened[2].onerror?.();
    stop();
    await settled();
    mock.timers.tick(30_000);
    assert.equal(Source.opened.length, 3);
  } finally {
    mock.timers.reset();
    mock.restoreAll();
  }
});

/** The events of the shop 3 a subscriber has been told, by their quantity. */
const wire = (quantity: number) => ({ ...wireOrder, quantity });
const eventOf = (n: number, seq: number, epoch = "e1") => ({ channel: "/shops/3/orders/live", event: wire(n), epoch, seq });

test("a channel kept across a change misses no event and gets none twice", async (t) => {
  mock.timers.enable({ apis: ["setTimeout"] });
  t.after(() => mock.timers.reset());
  configure({ origin: "http://app.test", EventSource: Source as unknown as typeof EventSource });
  Source.opened = [];
  const kept = listener();
  const stopKept = subscribe(orders.live, { params: { shopId: 3 } }, kept.handlers);
  await settled();
  const [old] = Source.opened;
  old.send({ channel: "/shops/3/orders/live", subscribed: true });
  old.send(eventOf(1, 10));

  // A channel is added: the new connection opens, the old one stays until it is subscribed.
  const added = listener();
  const stopAdded = subscribe(orders.live, { params: { shopId: 4 } }, added.handlers);
  await settled();
  const fresh = Source.opened[1];
  assert.ok(!old.closed);
  // Events the old connection has alone, then both have, then the new one alone.
  old.send(eventOf(2, 11));
  old.send(eventOf(3, 12));
  fresh.send({ channel: "/shops/3/orders/live", subscribed: true });
  fresh.send(eventOf(3, 12));
  old.send(eventOf(4, 13));
  fresh.send(eventOf(4, 13));
  fresh.send({ channel: "/shops/4/orders/live", subscribed: true });
  // The old connection is drained: what it sent is told once, and then it is closed.
  assert.ok(!old.closed);
  old.send(eventOf(5, 14));
  fresh.send(eventOf(5, 14));
  fresh.send(eventOf(6, 15));
  mock.timers.tick(2000);
  assert.ok(old.closed);
  old.send(eventOf(9, 99));
  assert.deepEqual(kept.told.events.map((e) => e.quantity), [1, 2, 3, 4, 5, 6]);
  assert.deepEqual(kept.told.statuses, ["connecting", "open"]);
  assert.deepEqual(added.told.statuses, ["connecting", "open"]);

  // A change replaced before the new connection is subscribed: it is closed, the old kept.
  const third = listener();
  const stopThird = subscribe(orders.live, { params: { shopId: 5 } }, third.handlers);
  await settled();
  const pending = Source.opened[2];
  stopThird();
  await settled();
  assert.ok(pending.closed);
  assert.deepEqual(Source.live(), [fresh]);
  fresh.send(eventOf(7, 16));
  assert.equal(kept.told.events.length, 7);

  stopKept();
  stopAdded();
  await settled();
  assert.deepEqual(Source.live(), []);
});

test("an event of a new epoch is told whatever its number, and one without a number always", async () => {
  configure({ origin: "http://app.test", EventSource: Source as unknown as typeof EventSource });
  Source.opened = [];
  const one = listener();
  const stop = subscribe(orders.live, { params: { shopId: 3 } }, one.handlers);
  await settled();
  const [source] = Source.opened;
  source.send({ channel: "/shops/3/orders/live", subscribed: true });
  source.send(eventOf(1, 500));
  source.send(eventOf(1, 500));
  source.send(eventOf(2, 501));
  // The server restarted: its numbers start again, and none of them is taken for seen.
  source.send(eventOf(3, 1, "e2"));
  source.send(eventOf(4, 2, "e2"));
  source.send(eventOf(4, 2, "e2"));
  source.send({ channel: "/shops/3/orders/live", event: wire(5) });
  source.send({ channel: "/shops/3/orders/live", event: wire(6) });
  assert.deepEqual(one.told.events.map((e) => e.quantity), [1, 2, 3, 4, 5, 6]);
  stop();
  await settled();
});

test("a connection lost while another opens closes both and opens again later", async () => {
  configure({ origin: "http://app.test", EventSource: Source as unknown as typeof EventSource });
  Source.opened = [];
  mock.timers.enable({ apis: ["setTimeout"] });
  mock.method(Math, "random", () => 1);
  try {
    const one = listener();
    const stopOne = subscribe(orders.live, { params: { shopId: 3 } }, one.handlers);
    await settled();
    Source.opened[0].send({ channel: "/shops/3/orders/live", subscribed: true });
    const two = listener();
    const stopTwo = subscribe(orders.live, { params: { shopId: 4 } }, two.handlers);
    await settled();
    assert.equal(Source.live().length, 2);
    Source.opened[0].onerror?.();
    assert.deepEqual(Source.live(), []);
    assert.equal(one.told.statuses.at(-1), "closed HTTP0015");
    mock.timers.tick(1000);
    assert.deepEqual(Source.live().map((s) => s.url), [channels("/shops/3/orders/live", "/shops/4/orders/live")]);
    stopOne();
    stopTwo();
    await settled();
  } finally {
    mock.timers.reset();
    mock.restoreAll();
  }
});

test("an event the new connection brings first is told once, and the older one the other brings after it too", async () => {
  configure({ origin: "http://app.test", EventSource: Source as unknown as typeof EventSource });
  Source.opened = [];
  const kept = listener();
  const stopKept = subscribe(orders.live, { params: { shopId: 3 } }, kept.handlers);
  await settled();
  const [old] = Source.opened;
  old.send({ channel: "/shops/3/orders/live", subscribed: true });
  const stopOther = subscribe(orders.live, { params: { shopId: 4 } }, listener().handlers);
  await settled();
  const fresh = Source.opened[1];
  // 11 was published before the new connection subscribed, 12 after: only the old has 11.
  fresh.send({ channel: "/shops/3/orders/live", subscribed: true });
  fresh.send(eventOf(12, 12));
  old.send(eventOf(11, 11));
  old.send(eventOf(12, 12));
  assert.deepEqual(kept.told.events.map((e) => e.quantity), [12, 11]);
  stopKept();
  stopOther();
  await settled();
});

test("a connection replaced is listened to for a moment: what it sent arrives, then it is closed", async (t) => {
  configure({ origin: "http://app.test", EventSource: Source as unknown as typeof EventSource });
  Source.opened = [];
  mock.timers.enable({ apis: ["setTimeout"] });
  t.after(() => mock.timers.reset());
  const kept = listener();
  const stopKept = subscribe(orders.live, { params: { shopId: 3 } }, kept.handlers);
  await settled();
  const [old] = Source.opened;
  old.send({ channel: "/shops/3/orders/live", subscribed: true });
  const stopOther = subscribe(orders.live, { params: { shopId: 4 } }, listener().handlers);
  await settled();
  const fresh = Source.opened[1];
  fresh.send({ channel: "/shops/3/orders/live", subscribed: true });
  fresh.send({ channel: "/shops/4/orders/live", subscribed: true });
  fresh.send(eventOf(2, 2));
  // Sent on the old connection before the change, read only now.
  mock.timers.tick(1999);
  old.send(eventOf(1, 1));
  // Its answers are of no use any more.
  old.send({ channel: "/shops/3/orders/live", status: 403, error: { code: "SHP0001", message: "no" } });
  assert.deepEqual(kept.told.events.map((e) => e.quantity), [2, 1]);
  assert.equal(kept.told.statuses.at(-1), "open");
  mock.timers.tick(1);
  assert.ok(old.closed);
  assert.deepEqual(Source.live(), [fresh]);
  stopKept();
  stopOther();
  await settled();
});

test("a loss on the connection replaced reconnects nothing, and a change ends the drain at once", async (t) => {
  configure({ origin: "http://app.test", EventSource: Source as unknown as typeof EventSource });
  Source.opened = [];
  mock.timers.enable({ apis: ["setTimeout"] });
  t.after(() => mock.timers.reset());
  const kept = listener();
  const stopKept = subscribe(orders.live, { params: { shopId: 3 } }, kept.handlers);
  await settled();
  const [old] = Source.opened;
  old.send({ channel: "/shops/3/orders/live", subscribed: true });
  const stopOther = subscribe(orders.live, { params: { shopId: 4 } }, listener().handlers);
  await settled();
  const fresh = Source.opened[1];
  fresh.send({ channel: "/shops/3/orders/live", subscribed: true });
  fresh.send({ channel: "/shops/4/orders/live", subscribed: true });
  old.onerror?.();
  assert.ok(old.closed);
  assert.deepEqual(Source.live(), [fresh]);
  assert.equal(kept.told.statuses.at(-1), "open");
  mock.timers.tick(60_000);
  assert.equal(Source.opened.length, 2, "nothing is opened again");

  // Replaced again, then a change before the drain ends: it is closed at once.
  const stopThird = subscribe(orders.live, { params: { shopId: 5 } }, listener().handlers);
  await settled();
  const third = Source.opened[2];
  third.send({ channel: "/shops/3/orders/live", subscribed: true });
  third.send({ channel: "/shops/4/orders/live", subscribed: true });
  third.send({ channel: "/shops/5/orders/live", subscribed: true });
  assert.ok(!fresh.closed);
  stopThird();
  await settled();
  assert.ok(fresh.closed);
  stopKept();
  stopOther();
  await settled();
});
