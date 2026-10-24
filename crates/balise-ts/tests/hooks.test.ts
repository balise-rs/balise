// The hooks of `tests/client/react.ts`, rendered by React in a document of happy-dom, over
// a fake `fetch`: what they read, keep, read again and send. Run by `cargo test -p
// balise-ts` with `TEST_BALISE_FRONTEND=1`, after `pnpm install` in this folder.

import "./dom.ts";

import assert from "node:assert/strict";
import { after, afterEach, test } from "node:test";
import { createElement } from "react";
import type { ReactNode } from "react";
import { act, cleanup, renderHook, waitFor } from "@testing-library/react";
import { GlobalRegistrator } from "@happy-dom/global-registrator";

import { configure, orders } from "./client/index.ts";
import type { OrderId } from "./client/index.ts";
import { BaliseProvider, useInfiniteQuery, useMutation, useQuery } from "./client/react.ts";

const id = "order_1" as OrderId;

const order = (quantity: number) => ({
  id: "order_1",
  quantity,
  unit_price_cents: 450,
  note: null,
  contact: "a@b.fr",
  status: "pending",
  created_at: "2026-10-24T10:00:00Z",
});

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
  act(() => result.current.update.mutate({ params: { id }, body: { quantity: 5 } }));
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
    res = await result.current.mutateAsync({ params: { id }, body: { quantity: 2 } });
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
