// The hooks of `tests/client/react.ts`, rendered by React in a document of happy-dom, over
// a fake `fetch` and `EventSource`: what they read, keep, read again, send and subscribe to. Run by `cargo test -p
// balise-ts` with `TEST_BALISE_FRONTEND=1`, after `pnpm install` in this folder.

import "./dom.ts";

import assert from "node:assert/strict";
import { after, afterEach, mock, test } from "node:test";
import { createElement } from "react";
import type { ReactNode } from "react";
import { act, cleanup, renderHook, waitFor } from "@testing-library/react";
import { GlobalRegistrator } from "@happy-dom/global-registrator";

import { configure, imports, orders, shops } from "./client/index.ts";
import type { OrderId } from "./client/index.ts";
import { BaliseProvider, useChannel, useForm, useInfiniteQuery, useMutation, useQuery } from "./client/react.ts";

const id = "order_1" as OrderId;

const order = (quantity: number) => ({
  id: "order_1",
  quantity,
  unit_price_cents: 450,
  note: null,
  contact: "a@b.fr",
  status: "pending",
  created_at: "2026-10-24T10:00:00Z",
  updated_at: "2026-10-24T10:00:00Z",
});

const READ_AT = "2026-10-24T10:00:00Z";

/** Answers each request with what `reply` gives for its method and URL, and keeps them. */
function serve(reply: (method: string, url: string) => [number, unknown?]): string[] {
  const sent: string[] = [];
  configure({
    origin: "http://app.test",
    fetch: (async (url: string, init: RequestInit) => {
      const method = String(init.method);
      sent.push(`${method} ${url}`);
      const [status, body] = reply(method, url);
      const text = body === undefined ? null : JSON.stringify(body);
      return new Response(text, { status, headers: { "content-type": "application/json" } });
    }) as typeof fetch,
  });
  return sent;
}

afterEach(cleanup);
// The cache's timers belong to the document: closing it lets the process end.
after(() => GlobalRegistrator.unregister());

const wrapper = ({ children }: { children: ReactNode }) => createElement(BaliseProvider, null, children);

const refused = (status: number, code: string) => ({
  error: { code, message: `refused: ${code}`, request_id: "req_1" },
});

test("a read gives the route's data, under the client's names", async () => {
  const sent = serve(() => [200, order(2)]);
  const { result } = renderHook(() => useQuery(orders.get, { params: { id } }), { wrapper });
  assert.equal(result.current.isPending, true);
  await waitFor(() => assert.equal(result.current.isSuccess, true));
  assert.equal(result.current.data?.unitPriceCents, 450);
  assert.equal(result.current.error, null);
  assert.deepEqual(sent, ["GET http://app.test/api/orders/order_1"]);
});

test("a refusal is the error of the API, never read again", async () => {
  const sent = serve(() => [404, refused(404, "HTTP0010")]);
  const { result } = renderHook(() => useQuery(orders.get, { params: { id } }), { wrapper });
  await waitFor(() => assert.equal(result.current.isError, true));
  assert.equal(result.current.error?.code, "HTTP0010");
  assert.equal(result.current.error?.status, 404);
  assert.equal(result.current.error?.requestId, "req_1");
  assert.equal(result.current.data, undefined);
  assert.equal(sent.length, 1);
});

test("a read the API failed is tried once more", async () => {
  let calls = 0;
  serve(() => (++calls === 1 ? [500, refused(500, "HTTP0500")] : [200, order(1)]));
  const { result } = renderHook(() => useQuery(orders.get, { params: { id } }), { wrapper });
  await waitFor(() => assert.equal(result.current.isSuccess, true), { timeout: 3000 });
  assert.equal(calls, 2);
});

test("a read waits while it is not enabled", async () => {
  const sent = serve(() => [200, order(1)]);
  const { result } = renderHook(() => useQuery(orders.get, { params: { id } }, { enabled: false }), {
    wrapper,
  });
  await new Promise((resolve) => setTimeout(resolve, 50));
  assert.equal(result.current.isPending, true);
  assert.equal(sent.length, 0);
});

test("a read no longer wanted is aborted: a search typed further", async () => {
  const aborted: string[] = [];
  configure({
    origin: "http://app.test",
    fetch: ((url: string, init: RequestInit) =>
      new Promise((resolve, reject) => {
        init.signal?.addEventListener("abort", () => {
          aborted.push(url);
          reject(init.signal?.reason);
        });
        if (url.endsWith("status=cancelled")) {
          const page = { items: [], next_cursor: null, prev_cursor: null, has_more: false, total: null, total_estimated: false };
          resolve(new Response(JSON.stringify(page), { status: 200, headers: { "content-type": "application/json" } }));
        }
      })) as typeof fetch,
  });
  const { result, rerender } = renderHook(
    ({ status }: { status: "pending" | "cancelled" }) => useQuery(orders.list, { query: { status } }),
    { wrapper, initialProps: { status: "pending" } },
  );
  rerender({ status: "cancelled" });
  await waitFor(() => assert.equal(result.current.isSuccess, true));
  assert.deepEqual(aborted, ["http://app.test/api/orders?status=pending"]);
});

test("a read aborted is not read again, as an API that did not answer is", async () => {
  const asked: string[] = [];
  configure({
    origin: "http://app.test",
    fetch: ((url: string, init: RequestInit) =>
      new Promise((resolve, reject) => {
        asked.push(url);
        init.signal?.addEventListener("abort", () => reject(init.signal?.reason));
        if (url.endsWith("status=cancelled")) {
          const page = { items: [], next_cursor: null, prev_cursor: null, has_more: false, total: null, total_estimated: false };
          resolve(new Response(JSON.stringify(page), { status: 200, headers: { "content-type": "application/json" } }));
        }
      })) as typeof fetch,
  });
  const { result, rerender } = renderHook(
    ({ status }: { status: "pending" | "cancelled" }) => useQuery(orders.list, { query: { status } }),
    { wrapper, initialProps: { status: "pending" } },
  );
  rerender({ status: "cancelled" });
  await waitFor(() => assert.equal(result.current.isSuccess, true));
  await new Promise((done) => setTimeout(done, 1500));
  assert.deepEqual(asked, ["http://app.test/api/orders?status=pending", "http://app.test/api/orders?status=cancelled"]);
  assert.equal(result.current.error, null);
});

test("a change makes the reads of its resource stale: they are read again", async () => {
  let quantity = 1;
  const sent = serve((method) => {
    if (method === "PATCH") quantity = 5;
    return [200, order(quantity)];
  });
  const { result } = renderHook(
    () => ({ read: useQuery(orders.get, { params: { id } }), update: useMutation(orders.update) }),
    { wrapper },
  );
  await waitFor(() => assert.equal(result.current.read.data?.quantity, 1));
  act(() => result.current.update.mutate({ params: { id }, body: { quantity: 5, updatedAt: READ_AT } }));
  await waitFor(() => assert.equal(result.current.read.data?.quantity, 5));
  assert.equal(result.current.update.isSuccess, true);
  assert.equal(result.current.update.data?.quantity, 5);
  assert.deepEqual(sent, [
    "GET http://app.test/api/orders/order_1",
    "PATCH http://app.test/api/orders/order_1",
    "GET http://app.test/api/orders/order_1",
  ]);
});

test("a refused change is its error, in the hook and in what `mutateAsync` gives", async () => {
  serve(() => [409, refused(409, "ORD0001")]);
  const errors: string[] = [];
  const { result } = renderHook(
    () => useMutation(orders.update, { onError: (error) => errors.push(error.code) }),
    { wrapper },
  );
  let res: Awaited<ReturnType<typeof result.current.mutateAsync>> | undefined;
  await act(async () => {
    res = await result.current.mutateAsync({ params: { id }, body: { quantity: 2, updatedAt: READ_AT } });
  });
  assert.ok(res !== undefined && !res.ok);
  assert.equal(res.error.code, "ORD0001");
  await waitFor(() => assert.equal(result.current.error?.code, "ORD0001"));
  assert.deepEqual(errors, ["ORD0001"]);
  act(() => result.current.reset());
  await waitFor(() => assert.equal(result.current.error, null));
});

test("a list is read page after page, its items together", async () => {
  const sent = serve((_, url) => {
    const next = url.includes("cursor=abc");
    return [200, {
      items: [order(next ? 2 : 1)],
      next_cursor: next ? null : "abc",
      prev_cursor: null,
      has_more: !next,
      total: null,
      total_estimated: false,
    }];
  });
  const { result } = renderHook(() => useInfiniteQuery(orders.list, { query: { status: "pending" } }), {
    wrapper,
  });
  await waitFor(() => assert.equal(result.current.isSuccess, true));
  assert.equal(result.current.hasNextPage, true);
  act(() => result.current.fetchNextPage());
  await waitFor(() => assert.equal(result.current.data?.items.length, 2));
  assert.deepEqual(result.current.data?.items.map((o) => o.quantity), [1, 2]);
  assert.equal(result.current.hasNextPage, false);
  assert.deepEqual(sent, [
    "GET http://app.test/api/orders?status=pending",
    "GET http://app.test/api/orders?status=pending&cursor=abc",
  ]);
});

/** What an input gives `onChange`. */
const typed = (value: string) => ({ target: { value } }) as never;

test("a form checks its values with the API's rules before sending, then as they change", async () => {
  const sent = serve(() => [201, order(2)]);
  const { result } = renderHook(() => useForm(orders.create), { wrapper });
  act(() => result.current.field("quantity").onChange(typed("0")));
  // Nothing is said before the first try.
  assert.deepEqual(result.current.errors, {});
  act(() => result.current.submit());
  assert.equal(result.current.errors.quantity?.code, "VAL0006");
  assert.equal(result.current.errors.quantity?.message, "must be at least 1");
  assert.equal(result.current.errors.contact?.code, "VAL0004");
  assert.equal(sent.length, 0);
  act(() => result.current.field("quantity").onChange(typed("2")));
  assert.equal(result.current.errors.quantity, undefined);
  assert.equal(result.current.field("quantity").value, "2");
  assert.equal(result.current.values.quantity, 2);
});

test("a group of fields one of which is required shows its error under each field, and leaves them as one is given", async () => {
  const sent = serve(() => [201, { id: 1 }]);
  const { result } = renderHook(() => useForm(imports.create), { wrapper });
  act(() => result.current.submit());
  assert.equal(result.current.errors.listingUrl?.rule, "at_least_one");
  assert.equal(result.current.errors.listingUrl?.message, "is required unless `content` is given");
  assert.equal(result.current.errors.content?.message, "is required unless `listing_url` is given");
  assert.equal(sent.length, 0);
  // An empty field is sent as absent, so typing then clearing is not a value.
  act(() => result.current.field("content").onChange(typed("x")));
  act(() => result.current.field("content").onChange(typed("")));
  act(() => result.current.submit());
  assert.equal(result.current.errors.listingUrl?.rule, "at_least_one");
  act(() => result.current.field("content").onChange(typed("pasted")));
  assert.equal(result.current.errors.listingUrl, undefined);
  assert.equal(result.current.errors.content, undefined);
});

test("a form sends its values, with the route's path parameters, then says it is done", async () => {
  let body: unknown;
  configure({
    origin: "http://app.test",
    fetch: (async (url: string, init: RequestInit) => {
      body = JSON.parse(String(init.body));
      assert.equal(url, "http://app.test/api/orders/order_1");
      return new Response(JSON.stringify(order(5)), { status: 200, headers: { "content-type": "application/json" } });
    }) as typeof fetch,
  });
  const done: number[] = [];
  const { result } = renderHook(
    () => useForm(orders.update, { params: { id }, values: { quantity: 1, updatedAt: READ_AT }, onSuccess: (o) => done.push(o.quantity) }),
    { wrapper },
  );
  assert.equal(result.current.field("quantity").value, "1");
  act(() => result.current.field("quantity").onChange(typed("5")));
  act(() => result.current.field("note").onChange(typed("")));
  act(() => result.current.submit());
  await waitFor(() => assert.deepEqual(done, [5]));
  // An empty field is absent.
  assert.deepEqual(body, { quantity: 5, updated_at: READ_AT });
  // The form holds the row as saved: reset goes back to it.
  act(() => result.current.field("quantity").onChange(typed("7")));
  act(() => result.current.reset());
  assert.equal(result.current.values.quantity, 5);
});

test("a nullable field of a partial update that had a value and is emptied is sent as null", async () => {
  const bodies: unknown[] = [];
  configure({
    origin: "http://app.test",
    fetch: (async (_url: string, init: RequestInit) => {
      bodies.push(JSON.parse(String(init.body)));
      return new Response(JSON.stringify(order(1)), { status: 200, headers: { "content-type": "application/json" } });
    }) as typeof fetch,
  });
  const { result } = renderHook(
    () => useForm(orders.update, { params: { id }, values: { quantity: 1, note: "gift", updatedAt: READ_AT } }),
    { wrapper },
  );
  act(() => result.current.field("note").onChange(typed("")));
  act(() => result.current.submit());
  await waitFor(() => assert.equal(bodies.length, 1));
  assert.deepEqual(bodies[0], { quantity: 1, note: null, updated_at: READ_AT });
  // The row came back without a note: it is empty now, and the next save leaves it be.
  await waitFor(() => assert.equal(result.current.isPending, false));
  act(() => result.current.submit());
  await waitFor(() => assert.equal(bodies.length, 2));
  assert.deepEqual(bodies[1], { quantity: 1, updated_at: READ_AT });
});

test("a nullable field that is untouched or was empty is not sent as null; one that cannot be cleared stays absent", async () => {
  const bodies: unknown[] = [];
  configure({
    origin: "http://app.test",
    fetch: (async (_url: string, init: RequestInit) => {
      bodies.push(JSON.parse(String(init.body)));
      return new Response(JSON.stringify(order(1)), { status: 200, headers: { "content-type": "application/json" } });
    }) as typeof fetch,
  });
  const { result } = renderHook(
    () => useForm(orders.update, { params: { id }, values: { quantity: 1, note: "gift", updatedAt: READ_AT } }),
    { wrapper },
  );
  act(() => result.current.submit());
  await waitFor(() => assert.equal(bodies.length, 1));
  assert.deepEqual(bodies[0], { quantity: 1, note: "gift", updated_at: READ_AT });
  // A field that cannot be cleared, emptied, is absent: never sent as null (a 422).
  act(() => result.current.field("quantity").onChange(typed("")));
  act(() => result.current.submit());
  await waitFor(() => assert.equal(bodies.length, 2));
  // (The first save returned a row without a note: it is the form's base now.)
  assert.deepEqual(bodies[1], { updated_at: READ_AT });
});

test("a nullable field of a nested input, or of an item of a list, is sent as null when emptied", async () => {
  const bodies: unknown[] = [];
  configure({
    origin: "http://app.test",
    fetch: (async (_url: string, init: RequestInit) => {
      bodies.push(JSON.parse(String(init.body)));
      return new Response(JSON.stringify(order(1)), { status: 200, headers: { "content-type": "application/json" } });
    }) as typeof fetch,
  });
  const values = {
    quantity: 1,
    updatedAt: READ_AT,
    shipping: { carrier: "ups", phone: "0102" },
    lines: [
      { sku: "a", comment: "fragile" },
      { sku: "b", comment: "gift" },
    ],
  };
  const { result } = renderHook(() => useForm(orders.update, { params: { id }, values }), { wrapper });
  // Nothing emptied: nothing is nulled.
  act(() => result.current.submit());
  await waitFor(() => assert.equal(bodies.length, 1));
  assert.deepEqual(bodies[0], {
    quantity: 1,
    updated_at: READ_AT,
    shipping: { carrier: "ups", phone: "0102" },
    lines: [
      { sku: "a", comment: "fragile" },
      { sku: "b", comment: "gift" },
    ],
  });
  act(() => result.current.reset());
  // The phone of the shipping, and the comment of the second line, emptied; the others kept.
  act(() => result.current.field("shipping.phone").onChange(typed("")));
  act(() => result.current.field("lines.1.comment").onChange(typed("")));
  act(() => result.current.submit());
  await waitFor(() => assert.equal(bodies.length, 2));
  assert.deepEqual(bodies[1], {
    quantity: 1,
    updated_at: READ_AT,
    shipping: { carrier: "ups", phone: null },
    lines: [
      { sku: "a", comment: "fragile" },
      { sku: "b", comment: null },
    ],
  });
});

test("a nullable field of a nested input that had no value is not sent as null", async () => {
  const bodies: unknown[] = [];
  configure({
    origin: "http://app.test",
    fetch: (async (_url: string, init: RequestInit) => {
      bodies.push(JSON.parse(String(init.body)));
      return new Response(JSON.stringify(order(1)), { status: 200, headers: { "content-type": "application/json" } });
    }) as typeof fetch,
  });
  const { result } = renderHook(
    () => useForm(orders.update, { params: { id }, values: { updatedAt: READ_AT, shipping: { carrier: "ups" } } }),
    { wrapper },
  );
  act(() => result.current.field("shipping.phone").onChange(typed("")));
  act(() => result.current.submit());
  await waitFor(() => assert.equal(bodies.length, 1));
  assert.deepEqual(bodies[0], { updated_at: READ_AT, shipping: { carrier: "ups" } });
});

test("a form holds the row its save returned, and sends it back at the next save", async () => {
  const bodies: unknown[] = [];
  let saved = 0;
  configure({
    origin: "http://app.test",
    fetch: (async (_url: string, init: RequestInit) => {
      bodies.push(JSON.parse(String(init.body)));
      saved += 1;
      // The API returns the row as written: another quantity than sent, as a rule may.
      return new Response(JSON.stringify(order(10 * saved)), { status: 200, headers: { "content-type": "application/json" } });
    }) as typeof fetch,
  });
  const { result } = renderHook(() => useForm(orders.update, { params: { id }, values: { quantity: 1, updatedAt: READ_AT } }), { wrapper });
  act(() => result.current.field("quantity").onChange(typed("2")));
  act(() => result.current.submit());
  await waitFor(() => assert.equal(result.current.values.quantity, 10));
  assert.equal(result.current.field("quantity").value, "10");
  act(() => result.current.submit());
  await waitFor(() => assert.equal(saved, 2));
  // Only the fields of the body: the row's others stay out.
  assert.deepEqual(bodies, [{ quantity: 2, updated_at: READ_AT }, { quantity: 10, updated_at: READ_AT }]);
});

test("a save refused as a concurrent edit keeps the values, and reads the row as it is now", async () => {
  const bodies: unknown[] = [];
  const NOW = "2026-10-24T11:00:00Z";
  serve((method, url) => {
    if (method === "PATCH") {
      bodies.push(null);
      return bodies.length === 1
        ? [409, { error: { code: "DB0049", message: "This order changed since it was read" } }]
        : [200, { ...order(2), updated_at: "2026-10-24T12:00:00Z" }];
    }
    assert.equal(url, "http://app.test/api/orders/order_1");
    return [200, { ...order(9), note: "theirs", updated_at: NOW }];
  });
  const { result } = renderHook(
    () => useForm(orders.update, { params: { id }, values: { quantity: 1, updatedAt: READ_AT }, read: orders.get }),
    { wrapper },
  );
  assert.equal(result.current.conflict, null);
  act(() => result.current.field("quantity").onChange(typed("2")));
  act(() => result.current.submit());
  await waitFor(() => assert.notEqual(result.current.conflict, null));
  // What was typed stays, beside the row as it is now; the refusal is no error of the form.
  assert.equal(result.current.values.quantity, 2);
  assert.equal(result.current.field("quantity").value, "2");
  const { conflict } = result.current;
  assert.equal(conflict?.mine.quantity, 2);
  assert.equal(conflict?.current.quantity, 9);
  assert.equal(result.current.error, null);
  // Keeping mine sends what was typed over the row as it is now.
  act(() => result.current.keepMine());
  assert.equal(result.current.conflict, null);
  assert.equal(result.current.values.quantity, 2);
  assert.equal(result.current.values.updatedAt, NOW);
  act(() => result.current.submit());
  await waitFor(() => assert.equal(bodies.length, 2));
});

test("a conflict ends by taking the row as it is now", async () => {
  serve((method) =>
    method === "PATCH"
      ? [409, { error: { code: "DB0049", message: "This order changed since it was read" } }]
      : [200, { ...order(9), updated_at: "2026-10-24T11:00:00Z" }],
  );
  const { result } = renderHook(
    () => useForm(orders.update, { params: { id }, values: { quantity: 1, updatedAt: READ_AT }, read: orders.get }),
    { wrapper },
  );
  act(() => result.current.field("quantity").onChange(typed("2")));
  act(() => result.current.submit());
  await waitFor(() => assert.notEqual(result.current.conflict, null));
  act(() => result.current.takeCurrent());
  assert.equal(result.current.conflict, null);
  assert.equal(result.current.values.quantity, 9);
  assert.equal(result.current.field("quantity").value, "9");
  assert.equal(result.current.values.updatedAt, "2026-10-24T11:00:00Z");
});

test("another 409 is no conflict, and a form without `read` shows the refusal", async () => {
  serve(() => [409, { error: { code: "ORD0001", message: "This order is cancelled" } }]);
  const { result } = renderHook(
    () => useForm(orders.update, { params: { id }, values: { updatedAt: READ_AT }, read: orders.get }),
    { wrapper },
  );
  act(() => result.current.submit());
  await waitFor(() => assert.equal(result.current.error?.code, "ORD0001"));
  assert.equal(result.current.conflict, null);
  serve(() => [409, { error: { code: "DB0049", message: "This order changed since it was read" } }]);
  const plain = renderHook(() => useForm(orders.update, { params: { id }, values: { updatedAt: READ_AT } }), { wrapper });
  act(() => plain.result.current.submit());
  await waitFor(() => assert.equal(plain.result.current.error?.code, "DB0049"));
});

test("the API's refusals are under their fields, and leave a field as it changes", async () => {
  serve(() => [422, {
    error: {
      code: "VAL0001",
      message: "Invalid fields: address.zip_code",
      fields: { "address.zip_code": { code: "VAL0006", message: "must be a postal code" } },
    },
  }]);
  const { result } = renderHook(() => useForm(shops.create), { wrapper });
  for (const [path, value] of [["displayName", "Corner"], ["size", "small"], ["address.street", "1 rue"], ["address.zipCode", "x"]] as const) {
    act(() => result.current.field(path).onChange(typed(value)));
  }
  act(() => result.current.setValue("lines", [{ sku: "a", quantity: 1 }]));
  act(() => result.current.submit());
  await waitFor(() => assert.equal(result.current.errors["address.zipCode"]?.message, "must be a postal code"));
  assert.equal(result.current.error, null);
  act(() => result.current.field("address.zipCode").onChange(typed("75001")));
  assert.equal(result.current.errors["address.zipCode"], undefined);
});

test("a form shows the app's own messages, checked here or refused by the API", async () => {
  const french: Record<string, string> = { min: "doit être au moins 1", required: "est obligatoire", unique: "est déjà pris" };
  configure({ messages: (error) => french[error.rule ?? error.code] });
  try {
    serve(() => [
      422,
      {
        error: {
          code: "VAL0001",
          message: "Invalid fields: contact",
          fields: { contact: { code: "DB0027", rule: "unique", params: { model: "Order", fields: ["contact"] }, message: "is already taken" } },
        },
      },
    ]);
    const { result } = renderHook(() => useForm(orders.create), { wrapper });
    act(() => result.current.field("quantity").onChange(typed("0")));
    act(() => result.current.submit());
    // Checked here: the rule's name and params are kept, the message is the app's.
    assert.equal(result.current.errors.quantity?.message, "doit être au moins 1");
    assert.equal(result.current.errors.quantity?.rule, "min");
    assert.equal(result.current.errors.contact?.message, "est obligatoire");
    act(() => result.current.setValue("quantity", 2));
    act(() => result.current.setValue("unitPriceCents", 450));
    act(() => result.current.setValue("contact", "a@b.fr"));
    act(() => result.current.submit());
    // Refused by the API.
    await waitFor(() => assert.equal(result.current.errors.contact?.message, "est déjà pris"));
    assert.deepEqual(result.current.errors.contact?.params, { model: "Order", fields: ["contact"] });
  } finally {
    configure({ messages: undefined });
  }
});

test("an error of no field is the form's", async () => {
  serve(() => [409, { error: { code: "ORD0001", message: "This order is cancelled" } }]);
  const { result } = renderHook(() => useForm(orders.update, { params: { id }, values: { updatedAt: READ_AT } }), { wrapper });
  act(() => result.current.submit());
  await waitFor(() => assert.equal(result.current.error?.code, "ORD0001"));
  assert.deepEqual(result.current.errors, {});
});

test("files are read from their input and checked under their field", async () => {
  const sent = serve(() => [204]);
  const { result } = renderHook(() => useForm(shops.uploadLogo, { params: { shopId: 3 } }), { wrapper });
  const text = new File(["x"], "a.txt", { type: "text/plain" });
  const pdf = new File(["%PDF"], "a.pdf", { type: "application/pdf" });
  assert.equal(result.current.field("logo").value, undefined);
  act(() => result.current.field("logo").onChange({ target: { files: [text] } } as never));
  act(() => result.current.field("documents").onChange({ target: { files: [pdf] } } as never));
  act(() => result.current.submit());
  assert.equal(result.current.errors.logo?.code, "FILE0002");
  assert.equal(sent.length, 0);
  const png = new File([new Uint8Array(10)], "logo.png", { type: "image/png" });
  act(() => result.current.field("logo").onChange({ target: { files: [png] } } as never));
  assert.equal(result.current.errors.logo, undefined);
  act(() => result.current.submit());
  await waitFor(() => assert.equal(sent.length, 1));
});

/** An `EventSource` the tests drive: what the server would send. */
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
    act(() => this.onmessage?.({ data: JSON.stringify(frame) }));
  }
}

/** The connection the page has open now. */
const source = () => Source.opened.filter((s) => !s.closed).at(-1)!;

test("an event of a channel makes the reads of its resource stale", async () => {
  configure({ EventSource: Source as unknown as typeof EventSource });
  let quantity = 1;
  const sent = serve(() => [200, order(quantity)]);
  const events: number[] = [];
  const { result, unmount } = renderHook(
    () => ({
      read: useQuery(orders.get, { params: { id } }),
      live: useChannel(orders.live, { params: { shopId: 3 } }, { onEvent: (event) => events.push(event.quantity) }),
      quiet: useChannel(orders.live, { params: { shopId: 4 } }, { invalidate: false }),
    }),
    { wrapper },
  );
  await waitFor(() => assert.equal(result.current.read.data?.quantity, 1));
  assert.equal(result.current.live.status, "connecting");
  await waitFor(() => assert.ok(Source.opened.length > 0));
  assert.equal(source().url, "http://app.test/api/_channels?c=%2Fshops%2F3%2Forders%2Flive&c=%2Fshops%2F4%2Forders%2Flive");
  source().send({ channel: "/shops/3/orders/live", subscribed: true });
  source().send({ channel: "/shops/4/orders/live", subscribed: true });
  assert.equal(result.current.live.status, "open");

  // Without invalidating, an event leaves the reads as they are.
  quantity = 3;
  source().send({ channel: "/shops/4/orders/live", event: order(3) });
  assert.equal(result.current.quiet.last?.quantity, 3);
  await new Promise((resolve) => setTimeout(resolve, 50));
  assert.equal(sent.length, 1);

  quantity = 7;
  source().send({ channel: "/shops/3/orders/live", event: order(7) });
  assert.equal(result.current.live.last?.unitPriceCents, 450);
  assert.deepEqual(events, [7]);
  await waitFor(() => assert.equal(result.current.read.data?.quantity, 7));
  assert.equal(sent.length, 2);

  unmount();
  await waitFor(() => assert.ok(Source.opened.every((s) => s.closed)));
});

test("a channel refused says why; one connected again reads its resource again", async () => {
  configure({ EventSource: Source as unknown as typeof EventSource });
  mock.method(Math, "random", () => 0);
  let quantity = 1;
  const sent = serve(() => [200, order(quantity)]);
  try {
    const { result, unmount } = renderHook(
      () => ({
        read: useQuery(orders.get, { params: { id } }),
        refused: useChannel(orders.live, { params: { shopId: 0 } }),
        live: useChannel(orders.live, { params: { shopId: 1 } }),
      }),
      { wrapper },
    );
    await waitFor(() => assert.equal(result.current.read.data?.quantity, 1));
    await waitFor(() => assert.ok(Source.opened.some((s) => !s.closed)));
    source().send({ channel: "/shops/0/orders/live", status: 403, error: { code: "SHP0001", message: "This shop is closed to you" } });
    source().send({ channel: "/shops/1/orders/live", subscribed: true });
    assert.equal(result.current.refused.status, "refused");
    assert.equal(result.current.refused.error?.code, "SHP0001");

    // Lost, then subscribed again after its wait: events may have been missed.
    quantity = 2;
    source().send({ closed: { code: "RT0004", message: "The server is stopping" } });
    assert.equal(result.current.live.status, "closed");
    assert.equal(result.current.live.error?.code, "RT0004");
    await waitFor(() => assert.ok(Source.opened.some((s) => !s.closed)), { timeout: 2000 });
    assert.equal(source().url, "http://app.test/api/_channels?c=%2Fshops%2F1%2Forders%2Flive");
    source().send({ channel: "/shops/1/orders/live", subscribed: true });
    assert.equal(result.current.live.status, "open");
    await waitFor(() => assert.equal(result.current.read.data?.quantity, 2));
    unmount();
  } finally {
    mock.restoreAll();
  }
});

test("changing a page's channels keeps the events of a channel kept, once each", async () => {
  configure({ EventSource: Source as unknown as typeof EventSource });
  Source.opened = [];
  serve(() => [200, order(1)]);
  const events: number[] = [];
  const { result, rerender, unmount } = renderHook(
    ({ other }: { other: number }) => ({
      kept: useChannel(orders.live, { params: { shopId: 3 } }, { onEvent: (event) => events.push(event.quantity), invalidate: false }),
      other: useChannel(orders.live, { params: { shopId: other } }, { invalidate: false }),
    }),
    { wrapper, initialProps: { other: 4 } },
  );
  await waitFor(() => assert.ok(Source.opened.length > 0));
  const old = source();
  old.send({ channel: "/shops/3/orders/live", subscribed: true });
  old.send({ channel: "/shops/4/orders/live", subscribed: true });
  old.send({ channel: "/shops/3/orders/live", event: order(1), epoch: "e1", seq: 1 });

  // The other channel changes: the kept one is read on both connections meanwhile.
  rerender({ other: 5 });
  await waitFor(() => assert.equal(Source.opened.filter((s) => !s.closed).length, 2));
  const fresh = Source.opened.filter((s) => !s.closed)[1];
  assert.equal(fresh.url, "http://app.test/api/_channels?c=%2Fshops%2F3%2Forders%2Flive&c=%2Fshops%2F5%2Forders%2Flive");
  old.send({ channel: "/shops/3/orders/live", event: order(2), epoch: "e1", seq: 2 });
  fresh.send({ channel: "/shops/3/orders/live", subscribed: true });
  fresh.send({ channel: "/shops/3/orders/live", event: order(2), epoch: "e1", seq: 2 });
  fresh.send({ channel: "/shops/5/orders/live", subscribed: true });
  // The old connection is listened to a moment longer, then closed.
  assert.ok(!old.closed);
  fresh.send({ channel: "/shops/3/orders/live", event: order(3), epoch: "e1", seq: 3 });
  assert.deepEqual(events, [1, 2, 3]);
  assert.equal(result.current.kept.status, "open");
  unmount();
  await waitFor(() => assert.ok(old.closed));
});

const ADDRESS = { street: "1 rue" };

test("a list stays a list as an item is added, edited and removed", () => {
  serve(() => [204]);
  const { result } = renderHook(() => useForm(shops.create), { wrapper });
  const lines = () => result.current.values.lines as unknown;
  act(() => result.current.setValue("lines.0", { sku: "a", quantity: 1 }));
  assert.deepEqual(lines(), [{ sku: "a", quantity: 1 }]);
  act(() => result.current.setValue("lines.1", { sku: "b", quantity: 2 }));
  act(() => result.current.field("lines.0.sku").onChange(typed("z")));
  assert.ok(Array.isArray(lines()));
  assert.deepEqual(lines(), [{ sku: "z", quantity: 1 }, { sku: "b", quantity: 2 }]);
  assert.equal(result.current.field("lines.1.sku").value, "b");
  act(() => result.current.setValue("lines.0", undefined));
  assert.deepEqual(lines(), [{ sku: "b", quantity: 2 }]);
  assert.equal(result.current.field("lines.0.sku").value, "b");
  // A path into an item that is not there makes it, in a list.
  act(() => result.current.field("lines.2.sku").onChange(typed("c")));
  assert.ok(Array.isArray(lines()));
  assert.equal((lines() as unknown[]).length, 3);
});

test("a number in a list is a number, and the rules of its item apply", async () => {
  const sent = serve(() => [422, {
    error: {
      code: "VAL0001",
      message: "Invalid fields: lines.0.quantity",
      fields: { "lines.0.quantity": { code: "VAL0006", message: "must be at least 1" } },
    },
  }]);
  const { result } = renderHook(() => useForm(shops.create, { values: { lines: [{ sku: "a", quantity: 1 }, { sku: "b", quantity: 1 }] } }), { wrapper });
  act(() => result.current.field("lines.1.quantity").onChange(typed("3")));
  assert.deepEqual((result.current.values.lines as unknown[])[1], { sku: "b", quantity: 3 });
  // The rules of the item, before sending: nothing is sent.
  act(() => result.current.field("lines.0.sku").onChange(typed("")));
  act(() => result.current.field("lines.1.quantity").onChange(typed("0")));
  act(() => result.current.submit());
  assert.equal(result.current.errors["lines.0.sku"]?.code, "VAL0004");
  assert.equal(result.current.errors["lines.1.quantity"]?.message, "must be at least 1");
  assert.equal(sent.length, 0);
  // The API's refusal of an item is under its path, and leaves it as the field changes.
  act(() => result.current.field("lines.0.sku").onChange(typed("a")));
  act(() => result.current.field("lines.1.quantity").onChange(typed("2")));
  act(() => result.current.field("address.street").onChange(typed("1 rue")));
  act(() => result.current.field("displayName").onChange(typed("Corner")));
  act(() => result.current.field("size").onChange(typed("small")));
  act(() => result.current.submit());
  await waitFor(() => assert.equal(result.current.errors["lines.0.quantity"]?.code, "VAL0006"));
  act(() => result.current.field("lines.0.quantity").onChange(typed("2")));
  assert.equal(result.current.errors["lines.0.quantity"], undefined);
});

test("what the API refused in a list goes when the list is written, and a removed item leaves no text behind", async () => {
  serve(() => [422, {
    error: {
      code: "VAL0001",
      message: "Invalid fields: lines.1.sku",
      fields: { "lines.1.sku": { code: "VAL0006", message: "is taken" } },
    },
  }]);
  const { result } = renderHook(() => useForm(shops.create, {
    values: { displayName: "Corner", size: "small", address: ADDRESS, lines: [{ sku: "a", quantity: 1 }, { sku: "b", quantity: 1 }] },
  }), { wrapper });
  act(() => result.current.submit());
  await waitFor(() => assert.equal(result.current.errors["lines.1.sku"]?.message, "is taken"));
  act(() => result.current.setValue("lines", [{ sku: "b", quantity: 1 }]));
  assert.equal(result.current.errors["lines.1.sku"], undefined);
  // Text typed in the number of one line is not shown for the line that takes its place.
  act(() => result.current.field("lines.0.quantity").onChange(typed("1.")));
  assert.equal(result.current.field("lines.0.quantity").value, "1.");
  act(() => result.current.setValue("lines", [{ sku: "c", quantity: 7 }]));
  assert.equal(result.current.field("lines.0.quantity").value, "7");
});

test("validate shows the errors of the fields given alone, sends nothing, and checks them as they change", () => {
  const sent = serve(() => [204]);
  const { result } = renderHook(() => useForm(orders.create), { wrapper });
  let ok: boolean | undefined;
  act(() => void (ok = result.current.validate(["quantity", "contact"])));
  // `quantity` may be left out; `unitPriceCents`, required, is of no step yet.
  assert.equal(ok, false);
  assert.deepEqual(Object.keys(result.current.errors), ["contact"]);
  act(() => result.current.field("quantity").onChange(typed("0")));
  assert.equal(result.current.errors.quantity?.message, "must be at least 1");
  act(() => result.current.field("quantity").onChange(typed("2")));
  act(() => result.current.field("contact").onChange(typed("a@b.fr")));
  assert.deepEqual(result.current.errors, {});
  act(() => void (ok = result.current.validate(["quantity", "contact"])));
  assert.equal(ok, true);
  assert.equal(sent.length, 0);
});

test("a path given to validate covers what it holds, a line added afterwards included", () => {
  serve(() => [204]);
  const { result } = renderHook(() => useForm(shops.create), { wrapper });
  act(() => result.current.setValue("address", {}));
  act(() => result.current.setValue("lines", [{ sku: "a", quantity: 1 }]));
  act(() => void result.current.validate(["address", "lines"]));
  assert.deepEqual(Object.keys(result.current.errors), ["address.street"]);
  act(() => result.current.setValue("lines.1", { sku: "b" }));
  assert.deepEqual(Object.keys(result.current.errors), ["address.street", "lines.1.quantity"]);
});

test("validate of one line leaves the lines whose index starts as its own", () => {
  serve(() => [204]);
  const lines = Array.from({ length: 11 }, () => ({ sku: "a" }));
  const { result } = renderHook(() => useForm(shops.create, { values: { lines: lines as never } }), { wrapper });
  act(() => void result.current.validate(["lines.1"]));
  assert.deepEqual(Object.keys(result.current.errors), ["lines.1.quantity"]);
});

test("a form in steps keeps the errors of its steps, submit shows them all, and reset silences them", () => {
  const sent = serve(() => [204]);
  const { result } = renderHook(() => useForm(shops.create), { wrapper });
  act(() => void result.current.validate(["displayName"]));
  act(() => void result.current.validate(["size"]));
  assert.deepEqual(Object.keys(result.current.errors), ["displayName", "size"]);
  act(() => result.current.submit());
  assert.deepEqual(Object.keys(result.current.errors), ["displayName", "size", "address", "lines"]);
  act(() => result.current.reset());
  assert.deepEqual(result.current.errors, {});
  act(() => result.current.field("displayName").onChange(typed("C")));
  assert.deepEqual(result.current.errors, {});
  assert.equal(sent.length, 0);
});

test("validate refuses a field inside a required input that is absent", () => {
  serve(() => [204]);
  const { result } = renderHook(() => useForm(shops.create), { wrapper });
  let ok: boolean | undefined;
  act(() => void (ok = result.current.validate(["address.zipCode"])));
  assert.equal(ok, false);
  assert.equal(result.current.errors.address?.code, "VAL0004");
  // The input is there now: its other fields are of no step.
  act(() => result.current.field("address.zipCode").onChange(typed("75001")));
  assert.deepEqual(result.current.errors, {});
});

test("validate refuses a field the API refused, until it changes", async () => {
  serve(() => [
    422,
    { error: { code: "VAL0001", message: "Invalid fields: contact", fields: { contact: { code: "DB0027", message: "is already taken" } } } },
  ]);
  const { result } = renderHook(() => useForm(orders.create, { values: { unitPriceCents: 450, contact: "a@b.fr" } }), { wrapper });
  act(() => result.current.submit());
  await waitFor(() => assert.equal(result.current.errors.contact?.message, "is already taken"));
  let ok: boolean | undefined;
  act(() => void (ok = result.current.validate(["contact"])));
  assert.equal(ok, false);
  act(() => void (ok = result.current.validate(["quantity"])));
  assert.equal(ok, true);
  // In one handler, before the next render.
  act(() => {
    result.current.setValue("contact", "c@d.fr");
    ok = result.current.validate(["contact"]);
  });
  assert.equal(ok, true);
  assert.deepEqual(result.current.errors, {});
});

const euros = {
  format: (cents: number) => (cents / 100).toFixed(2),
  parse: (text: string) => {
    const value = Number(text.replace(",", "."));
    return Number.isFinite(value) ? Math.round(value * 100) : undefined;
  },
};

const utcDay = {
  format: (iso: string) => iso.slice(0, 10),
  parse: (day: string) => (/^\d{4}-\d{2}-\d{2}$/.test(day) ? `${day}T00:00:00Z` : undefined),
};

const localDay = {
  format: (iso: string) => {
    const d = new Date(iso);
    const y = d.getFullYear();
    const m = String(d.getMonth() + 1).padStart(2, "0");
    const day = String(d.getDate()).padStart(2, "0");
    return `${y}-${m}-${day}`;
  },
  parse: (text: string) => {
    const match = /^(\d{4})-(\d{2})-(\d{2})$/.exec(text);
    if (match === null) return undefined;
    const [, y, m, d] = match;
    return new Date(Number(y), Number(m) - 1, Number(d)).toISOString();
  },
};

test("a formatted field shows euros while sending integer cents, keeping intermediate text", async () => {
  let sentBody: unknown;
  configure({
    origin: "http://app.test",
    fetch: (async (_url: string, init: RequestInit) => {
      sentBody = JSON.parse(String(init.body));
      return new Response(JSON.stringify(order(1)), { status: 201, headers: { "content-type": "application/json" } });
    }) as typeof fetch,
  });
  let formatCalls = 0;
  const trackedEuros = {
    format: (cents: number) => {
      formatCalls += 1;
      return euros.format(cents);
    },
    parse: euros.parse,
  };

  // Empty initial value renders "" without calling `format`.
  const empty = renderHook(() => useForm(orders.create), { wrapper });
  assert.equal(empty.result.current.field("unitPriceCents", trackedEuros).value, "");
  assert.equal(formatCalls, 0);

  const { result } = renderHook(
    () => useForm(orders.create, { values: { unitPriceCents: 1250, contact: "a@b.fr" } }),
    { wrapper },
  );
  assert.equal(result.current.field("unitPriceCents", euros).value, "12.50");

  // Intermediate text stays as typed while `values` holds parsed cents.
  act(() => result.current.field("unitPriceCents", euros).onChange(typed("12.")));
  assert.equal(result.current.field("unitPriceCents", euros).value, "12.");
  assert.equal(result.current.values.unitPriceCents, 1200);

  act(() => result.current.field("unitPriceCents", euros).onChange(typed("12,5")));
  assert.equal(result.current.field("unitPriceCents", euros).value, "12,5");
  assert.equal(result.current.values.unitPriceCents, 1250);

  // Validation rules (`min: 1`) run on the parsed cents.
  act(() => result.current.field("unitPriceCents", euros).onChange(typed("0")));
  act(() => result.current.submit());
  assert.equal(result.current.errors.unitPriceCents?.code, "VAL0006");
  assert.equal(result.current.errors.unitPriceCents?.message, "must be at least 1");
  assert.equal(sentBody, undefined);

  act(() => result.current.field("unitPriceCents", euros).onChange(typed("12,5")));
  assert.equal(result.current.errors.unitPriceCents, undefined);
  act(() => result.current.submit());
  await waitFor(() => assert.notEqual(sentBody, undefined));
  assert.deepEqual(sentBody, { unit_price_cents: 1250, contact: "a@b.fr" });
});

test("a formatted date field converts between YYYY-MM-DD and an ISO instant and clears nullable PATCH fields", async () => {
  const bodies: unknown[] = [];
  configure({
    origin: "http://app.test",
    fetch: (async (_url: string, init: RequestInit) => {
      bodies.push(JSON.parse(String(init.body)));
      return new Response(JSON.stringify(order(1)), { status: 200, headers: { "content-type": "application/json" } });
    }) as typeof fetch,
  });

  // UTC midnight round-trip.
  const utc = renderHook(
    () => useForm(orders.update, { params: { id }, values: { note: "2026-10-24T00:00:00Z", updatedAt: READ_AT } }),
    { wrapper },
  );
  assert.equal(utc.result.current.field("updatedAt", utcDay).value, "2026-10-24");
  assert.equal(utc.result.current.field("note", utcDay).value, "2026-10-24");
  act(() => utc.result.current.field("updatedAt", utcDay).onChange(typed("2026-11-05")));
  assert.equal(utc.result.current.values.updatedAt, "2026-11-05T00:00:00Z");

  // Clearing a clearable PATCH field sends `null`.
  act(() => utc.result.current.field("note", utcDay).onChange(typed("")));
  assert.equal(utc.result.current.field("note", utcDay).value, "");
  act(() => utc.result.current.submit());
  await waitFor(() => assert.equal(bodies.length, 1));
  assert.deepEqual(bodies[0], { note: null, updated_at: "2026-11-05T00:00:00Z" });

  // Local midnight round-trip preserves the same calendar day.
  const local = renderHook(
    () => useForm(orders.update, { params: { id }, values: { updatedAt: READ_AT } }),
    { wrapper },
  );
  act(() => local.result.current.field("note", localDay).onChange(typed("2026-03-15")));
  const iso = local.result.current.values.note;
  assert.equal(typeof iso, "string");
  assert.equal(localDay.format(iso as string), "2026-03-15");
});

test("unparseable text stays silent until validate or submit, shows localized VAL0005, and blocks sending", () => {
  const sent = serve(() => [201, order(1)]);
  const strictEuros = {
    format: euros.format,
    parse: (text: string) => (/^\d+(?:[.,]\d{1,2})?$/.test(text) ? Math.round(Number(text.replace(",", ".")) * 100) : undefined),
  };
  const { result } = renderHook(
    () => useForm(orders.create, { values: { contact: "a@b.fr" } }),
    { wrapper },
  );

  // Silent while typing unparseable text; input keeps what was typed.
  act(() => result.current.field("unitPriceCents", strictEuros).onChange(typed("12.")));
  assert.equal(result.current.field("unitPriceCents", strictEuros).value, "12.");
  assert.equal(result.current.values.unitPriceCents, undefined);
  assert.deepEqual(result.current.errors, {});

  // `validate` shows VAL0005 (`rule: "type"`), overriding VAL0004 (`required`).
  let ok: boolean | undefined;
  act(() => void (ok = result.current.validate(["unitPriceCents"])));
  assert.equal(ok, false);
  assert.equal(result.current.errors.unitPriceCents?.code, "VAL0005");
  assert.equal(result.current.errors.unitPriceCents?.rule, "type");
  assert.deepEqual(result.current.errors.unitPriceCents?.params, { expected: "number", found: "text" });
  assert.equal(result.current.errors.unitPriceCents?.message, "must be a number, not text");

  // `submit` sends no request while unparseable text remains.
  act(() => result.current.submit());
  assert.equal(sent.length, 0);

  // Non-finite numbers returned by `parse` (NaN / Infinity) are also rejected as VAL0005.
  const naive = { format: String, parse: (text: string) => Number(text) };
  act(() => result.current.field("unitPriceCents", naive).onChange(typed("abc")));
  assert.equal(result.current.errors.unitPriceCents?.code, "VAL0005");

  // Synchronous onChange + validate in one handler sees the updated parse state.
  act(() => {
    result.current.field("unitPriceCents", strictEuros).onChange(typed("12.50"));
    ok = result.current.validate(["unitPriceCents"]);
  });
  assert.equal(ok, true);
  assert.equal(result.current.errors.unitPriceCents, undefined);

  act(() => {
    result.current.field("unitPriceCents", strictEuros).onChange(typed("nope"));
    ok = result.current.validate(["unitPriceCents"]);
  });
  assert.equal(ok, false);
  assert.equal(result.current.errors.unitPriceCents?.code, "VAL0005");

  // Clearing to "" switches a required field back to VAL0004.
  act(() => result.current.field("unitPriceCents", strictEuros).onChange(typed("")));
  assert.equal(result.current.errors.unitPriceCents?.code, "VAL0004");

  // Fixing to a value that fails a rule runs the rule.
  act(() => result.current.field("unitPriceCents", strictEuros).onChange(typed("0")));
  assert.equal(result.current.errors.unitPriceCents?.code, "VAL0006");

  // `configure({ messages })` localizes client-side VAL0005.
  configure({ messages: (e) => (e.rule === "type" ? `invalide (${e.params.expected})` : undefined) });
  try {
    act(() => result.current.field("unitPriceCents", strictEuros).onChange(typed("xyz")));
    assert.equal(result.current.errors.unitPriceCents?.code, "VAL0005");
    assert.equal(result.current.errors.unitPriceCents?.message, "invalide (number)");
  } finally {
    configure({ messages: undefined });
  }
});

test("unparseable text blocks a clearable PATCH field instead of sending null, and plain number fields check VAL0005 on the client", () => {
  const sent = serve(() => [200, order(1)]);

  // Clearable PATCH field with unparseable text: VAL0005 (`expected: "value"`), no request sent.
  const patch = renderHook(
    () => useForm(orders.update, { params: { id }, values: { note: "2026-10-24T00:00:00Z", updatedAt: READ_AT } }),
    { wrapper },
  );
  act(() => patch.result.current.field("note", utcDay).onChange(typed("not-a-date")));
  act(() => patch.result.current.submit());
  assert.equal(sent.length, 0);
  assert.equal(patch.result.current.errors.note?.code, "VAL0005");
  assert.equal(patch.result.current.errors.note?.rule, "type");
  assert.deepEqual(patch.result.current.errors.note?.params, { expected: "value", found: "text" });
  assert.equal(patch.result.current.errors.note?.message, "must be a valid value, not text");
  assert.equal(patch.result.current.field("note", utcDay).value, "not-a-date");

  // Plain number field: unparseable text and Infinity fail client-side with VAL0005.
  const plain = renderHook(
    () => useForm(orders.create, { values: { unitPriceCents: 450, contact: "a@b.fr" } }),
    { wrapper },
  );
  act(() => plain.result.current.field("quantity").onChange(typed("abc")));
  assert.equal(plain.result.current.field("quantity").value, "abc");
  assert.equal(plain.result.current.values.quantity, undefined);
  assert.deepEqual(plain.result.current.errors, {});
  let ok: boolean | undefined;
  act(() => void (ok = plain.result.current.validate(["quantity"])));
  assert.equal(ok, false);
  assert.equal(plain.result.current.errors.quantity?.code, "VAL0005");
  assert.deepEqual(plain.result.current.errors.quantity?.params, { expected: "number", found: "text" });
  act(() => plain.result.current.submit());
  assert.equal(sent.length, 0);

  act(() => plain.result.current.field("quantity").onChange(typed("1e309")));
  assert.equal(plain.result.current.errors.quantity?.code, "VAL0005");
  // Clearing an optional number field clears the error.
  act(() => plain.result.current.field("quantity").onChange(typed("")));
  assert.equal(plain.result.current.errors.quantity, undefined);
});

test("whitespace-only text is treated as absent without calling parse", () => {
  serve(() => [201, order(1)]);
  let parseCalls = 0;
  const fmt = {
    format: euros.format,
    parse: (text: string) => {
      parseCalls += 1;
      return euros.parse(text);
    },
  };
  const { result } = renderHook(() => useForm(orders.create), { wrapper });
  act(() => result.current.field("unitPriceCents", fmt).onChange(typed("   ")));
  assert.equal(parseCalls, 0);
  assert.equal(result.current.field("unitPriceCents", fmt).value, "   ");
  assert.equal(result.current.values.unitPriceCents, undefined);
  act(() => result.current.submit());
  assert.equal(result.current.errors.unitPriceCents?.code, "VAL0004");
});

test("a formatted field reformats after a PATCH save, reset, takeCurrent and external setValue, and keeps typed text on keepMine", async () => {
  let patchCount = 0;
  const NOW = "2026-10-24T11:00:00Z";
  serve((method) => {
    if (method === "PATCH") {
      patchCount += 1;
      if (patchCount === 1) return [200, order(2)];
      return [409, { error: { code: "DB0049", message: "This order changed since it was read" } }];
    }
    return [200, { ...order(9), updated_at: NOW }];
  });
  const qtyFormat = {
    format: (n: number) => n.toFixed(2),
    parse: (text: string) => {
      const value = Number(text.replace(",", "."));
      return Number.isFinite(value) ? Math.round(value) : undefined;
    },
  };
  const { result } = renderHook(
    () => useForm(orders.update, { params: { id }, values: { quantity: 1, updatedAt: READ_AT }, read: orders.get }),
    { wrapper },
  );
  assert.equal(result.current.field("quantity", qtyFormat).value, "1.00");

  // Typing "2,0" keeps "2,0"; saving re-formats to "2.00" from the returned row (same value 2).
  act(() => result.current.field("quantity", qtyFormat).onChange(typed("2,0")));
  assert.equal(result.current.field("quantity", qtyFormat).value, "2,0");
  act(() => result.current.submit());
  await waitFor(() => assert.equal(result.current.field("quantity", qtyFormat).value, "2.00"));

  // `reset` clears parse errors and reverts to the last saved row formatted.
  act(() => result.current.field("quantity", qtyFormat).onChange(typed("bad")));
  act(() => void result.current.validate(["quantity"]));
  assert.equal(result.current.errors.quantity?.code, "VAL0005");
  act(() => result.current.reset());
  assert.equal(result.current.errors.quantity, undefined);
  assert.equal(result.current.field("quantity", qtyFormat).value, "2.00");

  // External `setValue` drops typed text and parse errors and shows `format(newValue)`.
  act(() => result.current.field("quantity", qtyFormat).onChange(typed("bad")));
  act(() => void result.current.validate(["quantity"]));
  act(() => result.current.setValue("quantity", 5));
  assert.equal(result.current.errors.quantity, undefined);
  assert.equal(result.current.field("quantity", qtyFormat).value, "5.00");

  // Conflict: `keepMine` keeps edited typed text while adopting unchanged server fields; `takeCurrent` reformats from server.
  act(() => result.current.field("quantity", qtyFormat).onChange(typed("3,0")));
  act(() => result.current.submit());
  await waitFor(() => assert.notEqual(result.current.conflict, null));
  act(() => result.current.keepMine());
  assert.equal(result.current.field("quantity", qtyFormat).value, "3,0");
  assert.equal(result.current.values.updatedAt, NOW);

  // Second conflict: `takeCurrent` drops typed text and reformats from the server row.
  act(() => result.current.submit());
  await waitFor(() => assert.notEqual(result.current.conflict, null));
  act(() => result.current.takeCurrent());
  assert.equal(result.current.field("quantity", qtyFormat).value, "9.00");
  assert.equal(result.current.values.quantity, 9);
});

test("formatted list fields shift and drop typed text and parse errors when items are removed or replaced", async () => {
  const sent = serve(() => [201, { display_name: "Corner", address: { street: "1 rue", zip_code: null }, tags: [], rating: null, location: { type: "Point", coordinates: [0, 0] }, zone: null, prices: {} }]);
  const qtyFormat = {
    format: (n: number) => n.toFixed(2),
    parse: (text: string) => {
      const value = Number(text.replace(",", "."));
      return Number.isFinite(value) ? Math.round(value) : undefined;
    },
  };
  const { result } = renderHook(
    () =>
      useForm(shops.create, {
        values: {
          displayName: "Corner",
          size: "small",
          address: ADDRESS,
          lines: [
            { sku: "a", quantity: 1 },
            { sku: "b", quantity: 1 },
            { sku: "c", quantity: 2 },
          ],
        },
      }),
    { wrapper },
  );

  // Removing line 0 drops its typed text even when line 1 has the same value, and shifts line 2's parse error down.
  act(() => result.current.field("lines.0.quantity", qtyFormat).onChange(typed("1,0")));
  act(() => result.current.field("lines.2.quantity", qtyFormat).onChange(typed("bad")));
  act(() => void result.current.validate(["lines"]));
  assert.equal(result.current.field("lines.0.quantity", qtyFormat).value, "1,0");
  assert.equal(result.current.errors["lines.2.quantity"]?.code, "VAL0005");

  act(() => result.current.setValue("lines.0", undefined));
  // Line 1 (untouched, value 1) is now at index 0 and shows formatted "1.00", not line 0's "1,0".
  assert.equal(result.current.field("lines.0.quantity", qtyFormat).value, "1.00");
  // Line 2 (with "bad") shifted to index 1, keeping its text and VAL0005 error.
  assert.equal(result.current.field("lines.1.quantity", qtyFormat).value, "bad");
  assert.equal(result.current.errors["lines.1.quantity"]?.code, "VAL0005");
  assert.equal(result.current.errors["lines.2.quantity"], undefined);

  // Removing the line that holds the parse error leaves no ghost error blocking `submit`.
  act(() => result.current.setValue("lines.1", undefined));
  assert.equal(result.current.errors["lines.1.quantity"], undefined);
  assert.deepEqual(result.current.errors, {});
  act(() => result.current.submit());
  await waitFor(() => assert.equal(sent.length, 1));

  // Replacing the whole list drops every `lines.*` typed text and parse error.
  act(() => result.current.field("lines.0.quantity", qtyFormat).onChange(typed("bad")));
  act(() => void result.current.validate(["lines"]));
  assert.equal(result.current.errors["lines.0.quantity"]?.code, "VAL0005");
  act(() => result.current.setValue("lines", [{ sku: "d", quantity: 4 }]));
  assert.equal(result.current.errors["lines.0.quantity"], undefined);
  assert.equal(result.current.field("lines.0.quantity", qtyFormat).value, "4.00");
  act(() => result.current.submit());
  await waitFor(() => assert.equal(sent.length, 2));
});
