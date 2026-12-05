// The actions of `balise page` (`--fill`, `--click`), run by the script `balise dev` adds to
// the pages (`balise-engine/src/front/dev.js`): loaded here in a document of happy-dom, as a
// rendering of `balise page`, over the real `useForm` of a form with a list. Run with the
// hooks by `cargo test -p balise-ts` with `TEST_BALISE_FRONTEND=1`.

import "./dom.ts";

import assert from "node:assert/strict";
import { readFileSync } from "node:fs";
import { after, afterEach, beforeEach, test } from "node:test";
import { createElement as h } from "react";
import { act, cleanup, render } from "@testing-library/react";
import { GlobalRegistrator } from "@happy-dom/global-registrator";

import { configure, shops } from "./client/index.ts";
import { BaliseProvider, useForm } from "./client/react.ts";

after(() => GlobalRegistrator.unregister());
afterEach(cleanup);

const script = readFileSync(new URL("../../balise-engine/src/front/dev.js", import.meta.url), "utf8").replace(
  "__BALISE_API_BASE__",
  JSON.stringify("/api"),
);
const TOKEN = "a".repeat(32);

/** What the app answers and keeps: the actions, the report the script sends, the calls. */
const sent: { report?: any; calls: string[] } = { calls: [] };
let actions: string[] = [];
const original = globalThis.fetch;

beforeEach(() => {
  sent.report = undefined;
  sent.calls = [];
  sessionStorage.clear();
  document.cookie = `balise_page=${TOKEN}.8000`;
  // happy-dom has no layout: everything is shown.
  (Element.prototype as any).getClientRects = () => [{}];
  globalThis.fetch = (async (input: any, init?: RequestInit) => {
    const url = new URL(typeof input === "string" ? input : input.url, "http://app.test");
    if (url.pathname === "/__balise/page/actions") return Response.json(actions);
    if (url.pathname === "/__balise/page") {
      sent.report = JSON.parse(String(init?.body));
      return new Response(null, { status: 204 });
    }
    sent.calls.push(`${init?.method ?? "GET"} ${url.pathname} ${init?.body ?? ""}`);
    return Response.json({ error: { code: "VAL0001", message: "no", fields: {} } }, { status: 422 });
  }) as typeof fetch;
});

/** A form with a list, as `Restock.tsx`: each line reached by its index. */
function Restock() {
  const form = useForm(shops.create, {
    values: { displayName: "C", size: "small", address: { street: "1" }, lines: [{ sku: "", quantity: 1 }] } as never,
  });
  const lines = (form.values.lines ?? []) as { sku: string }[];
  const errors = form.errors as Record<string, { message: string } | undefined>;
  return h(
    "form",
    { onSubmit: form.submit },
    ...lines.map((_, i) =>
      h(
        "div",
        { key: i },
        h("label", null, "Product", h("input", { ...form.field(`lines.${i}.sku` as never) })),
        h("input", { "aria-label": "Quantity", type: "number", ...form.field(`lines.${i}.quantity` as never) }),
        h("p", null, errors[`lines.${i}.quantity`]?.message),
      ),
    ),
    h(
      "button",
      { type: "button", onClick: () => form.setValue(`lines.${lines.length}` as never, { sku: "", quantity: 1 } as never) },
      "Add",
    ),
    h("button", { disabled: form.isPending }, "Send"),
  );
}

/** Loads the script, renders the page, and gives the report once the script has sent it. */
async function rendered(asked: string[]) {
  actions = asked;
  // The client's calls go through the script's `fetch`, as the page's do.
  new Function(script)();
  configure({ origin: "http://app.test", fetch: ((input: any, init: any) => globalThis.fetch(input, init)) as typeof fetch });
  render(h(BaliseProvider, null, h(Restock)));
  const until = Date.now() + 7000;
  while (!sent.report && Date.now() < until) await act(async () => new Promise((resolve) => setTimeout(resolve, 100)));
  assert.ok(sent.report, "the script reported");
  return sent.report;
}

test("a list is filled by the names of its lines, and the page's own errors are what is shown", async () => {
  const report = await rendered(["click Add", "fill lines.1.sku=pear", "fill lines.1.quantity=0", "fill product=apple", "click send"]);
  // `product` is the label of both lines: nothing is typed once it is ambiguous.
  assert.equal(report.failed_action.cause, "several");
  assert.equal(report.failed_action.text, "product=apple");
  assert.deepEqual(report.actions.map((a: any) => a.kind + " " + a.text), [
    "click Add",
    "fill lines.1.sku=pear",
    "fill lines.1.quantity=0",
  ]);
  assert.equal(report.failed_action.candidates.length, 2);
});

test("a form is filled and sent as a person does, and its errors are in the text", async () => {
  const report = await rendered(["click Add", "fill lines.1.sku=pear", "fill lines.1.quantity=0", "click send"]);
  assert.equal(report.failed_action, null);
  assert.equal(report.actions.length, 4);
  assert.match(report.text, /must be at least 1/);
  const values = Object.fromEntries(report.fields.map((f: any) => [f.label, f.value]));
  assert.ok(report.fields.some((f: any) => f.value === "pear"), JSON.stringify(values));
  // The API's rules refused it before any request was sent.
  assert.deepEqual(sent.calls, []);
  assert.equal(report.settled, true);
});

test("a label that matches nothing stops the run and lists what the page has", async () => {
  const report = await rendered(["fill Colour=red", "click Send"]);
  assert.equal(report.failed_action.cause, "none");
  assert.ok(report.failed_action.candidates.some((c: string) => c.includes("lines.0.sku")), JSON.stringify(report.failed_action));
  assert.deepEqual(report.actions, []);
});

test("a run that navigated goes on where it was", async () => {
  // What an earlier document kept: two actions to run, the first done.
  sessionStorage.setItem(
    "balise_run",
    JSON.stringify({
      token: TOKEN,
      started: Date.now(),
      actions: ["click Add", "fill lines.1.sku=pear"],
      index: 1,
      done: [{ kind: "click", text: "Add", detail: "add" }],
      visited: ["/restock"],
      errors: [],
      calls: [{ method: "POST", path: "/api/x", status: 201 }],
    }),
  );
  // The second line exists only after the first action: here it is the fill that cannot.
  const report = await rendered([]);
  assert.equal(report.failed_action.text, "lines.1.sku=pear");
  assert.deepEqual(report.calls[0], { method: "POST", path: "/api/x", status: 201 });
  assert.deepEqual(report.actions.map((a: any) => a.text), ["Add"]);
});
