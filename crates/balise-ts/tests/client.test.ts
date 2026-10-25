// The generated client of `tests/client/`, run by Node against a fake `fetch`: what it
// sends, and what it makes of the answers. Run by `cargo test -p balise-ts`.

import assert from "node:assert/strict";
import { test } from "node:test";

import { configure, orders, shops, validate } from "./client/index.ts";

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
  });
  const res = await orders.list({ query: { status: "pending", perPage: 10 } });
  assert.equal(sent[0].url, "http://app.test/api/orders?status=pending&per_page=10");
  assert.ok(res.ok);
  assert.equal(res.data.items[0].unitPriceCents, 450);
  assert.equal(res.data.items[0].createdAt, "2026-10-24T10:00:00Z");
  assert.equal(res.data.nextCursor, "abc");
  assert.equal(res.data.hasMore, true);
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

test("the rules are the API's, with its codes and messages", () => {
  assert.deepEqual(validate("CreateOrder", { unitPriceCents: 0, contact: "not an address", quantity: 3 }), {
    unitPriceCents: { code: "VAL0006", message: "must be at least 1" },
    contact: { code: "VAL0006", message: "must be an email address" },
  });
  assert.deepEqual(validate("CreateOrder", { quantity: 101 }), {
    quantity: { code: "VAL0006", message: "must be at most 100" },
    unitPriceCents: { code: "VAL0004", message: "is required" },
    contact: { code: "VAL0004", message: "is required" },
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
      displayName: { code: "VAL0006", message: "must have from 2 to 80 characters" },
      website: { code: "VAL0006", message: "must be an http or https URL" },
      size: { code: "VAL0006", message: "must be one of `small`, `large`" },
      "address.zipCode": { code: "VAL0006", message: "must have at most 20 characters" },
      "lines.0.sku": { code: "VAL0006", message: "must have at least 1 characters" },
      "lines.0.quantity": { code: "VAL0006", message: "must be at least 1" },
    },
  );
  assert.deepEqual(validate("UpdateOrder", {}), {});
});

test("an aborted call rejects with the signal's reason, and is never sent after", async () => {
  configure({
    origin: "http://app.test",
    fetch: ((_: string, init: RequestInit) =>
      new Promise((_resolve, reject) => {
        init.signal?.addEventListener("abort", () => reject(init.signal?.reason));
      })) as typeof fetch,
  });
  const controller = new AbortController();
  const pending = orders.list({}, { signal: controller.signal });
  controller.abort(new Error("typed further"));
  await assert.rejects(pending, /typed further/);
});
