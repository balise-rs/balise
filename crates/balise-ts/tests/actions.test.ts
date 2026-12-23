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
  delete (window as any).__baliseCdp;
  delete (window as any).__baliseCdpDone;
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

/** Loads the script, renders `page`, and gives the report once the script has sent it. */
async function renderedPage(page: ReturnType<typeof h>, asked: string[], setup?: () => void) {
  actions = asked;
  // The client's calls go through the script's `fetch`, as the page's do.
  new Function(script)();
  configure({ origin: "http://app.test", fetch: ((input: any, init: any) => globalThis.fetch(input, init)) as typeof fetch });
  render(page);
  setup?.();
  const until = Date.now() + 7000;
  while (!sent.report && Date.now() < until) await act(async () => new Promise((resolve) => setTimeout(resolve, 100)));
  assert.ok(sent.report, "the script reported");
  return sent.report;
}

/** Loads the script, renders the page, and gives the report once the script has sent it. */
async function rendered(asked: string[]) {
  return renderedPage(h(BaliseProvider, null, h(Restock)), asked);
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

test("field names use the accessible name and skip aria-hidden marks and embedded options", async () => {
  const page = h(
    "form",
    null,
    h(
      "label",
      null,
      h("span", null, "Prix (€)", h("span", { "aria-hidden": "true" }, "lu sur l'annonce")),
      h("input", { name: "price" }),
    ),
    h("span", { id: "tot-a", hidden: true }, "Total", h("span", { "aria-hidden": "true" }, "ignored")),
    h("span", { id: "tot-b" }, "EUR"),
    h("input", { name: "total", "aria-labelledby": "tot-a tot-b" }),
    h("label", null, "Raw label", h("input", { name: "pref", "aria-label": "Preferred label" })),
    h(
      "label",
      null,
      "Size ",
      h("select", { name: "size" }, h("option", { value: "s" }, "Small"), h("option", { value: "l" }, "Large")),
    ),
  );
  const report = await renderedPage(page, [
    "fill Prix (€)=1",
    "fill Total EUR=42",
    "fill Preferred label=ok",
    "fill Size=Large",
  ]);
  assert.equal(report.failed_action, null);
  assert.deepEqual(
    report.fields.map((f: any) => [f.label, f.value]),
    [
      ["Prix (€)", "1"],
      ["Total EUR", "42"],
      ["Preferred label", "ok"],
      ["Size", "Large"],
    ],
  );
  assert.match(report.text, /Prix \(€\)/);
  assert.doesNotMatch(report.text, /lu sur l'annonce/);
});

test("controls, DEV0031 candidates, and links use the accessible name", async () => {
  const clicked: string[] = [];
  const page = h(
    "div",
    null,
    h("button", { type: "button", onClick: () => clicked.push("save") }, h("span", { "aria-hidden": "true" }, "★"), " Save"),
    h(
      "button",
      { type: "button", "aria-label": "Close", onClick: () => clicked.push("close") },
      h("span", { "aria-hidden": "true" }, "×"),
    ),
    h("a", { href: "/orders" }, "Orders ", h("span", { "aria-hidden": "true" }, "→")),
    h("a", { href: "/secret", style: { display: "none" } }, "Secret"),
  );
  const report = await renderedPage(page, ["click Save", "click Close", "click Missing"]);
  assert.deepEqual(clicked, ["save", "close"]);
  assert.deepEqual(report.links, [{ text: "Orders", href: "/orders" }]);
  assert.equal(report.failed_action.cause, "none");
  assert.deepEqual(report.failed_action.candidates, ["save", "close", "orders"]);
});

test("hidden fields are omitted from Fields and --fill", async () => {
  const page = h(
    "form",
    null,
    h("label", null, "Visible", h("input", { name: "visible" })),
    h("label", { hidden: true }, "By hidden", h("input", { name: "h1" })),
    h("div", { style: { display: "none" } }, h("label", null, "By display", h("input", { name: "h2" }))),
    h("div", { style: { visibility: "hidden" } }, h("label", null, "By visibility", h("input", { name: "h3" }))),
    h("div", { "aria-hidden": "true" }, h("label", null, "By aria", h("input", { name: "h4" }))),
    h("div", { inert: true }, h("label", null, "By inert", h("input", { name: "h5" }))),
  );
  const report = await renderedPage(page, ["fill By display=1"]);
  assert.equal(report.failed_action.cause, "none");
  assert.deepEqual(report.failed_action.candidates, ["visible"]);
  assert.deepEqual(
    report.fields.map((f: any) => f.label),
    ["Visible"],
  );
});

test("page text leaves out hidden and off-screen elements while keeping visible and sr-only text", async () => {
  const page = h(
    "main",
    null,
    h("h1", null, "Dashboard"),
    h("span", { id: "sr-edge", className: "sr-only" }, "Screen reader label"),
    h("span", { "aria-hidden": "true" }, "decorative icon"),
    h("p", { hidden: true }, "hidden paragraph"),
    h("div", { inert: true }, h("p", null, "inert background")),
    h("p", { style: { display: "none" } }, "display none text"),
    h(
      "div",
      { style: { visibility: "hidden" } },
      "visibility hidden text",
      h("span", { style: { visibility: "visible" } }, "nested visible text"),
    ),
    h("details", null, h("summary", null, "Summary shown"), h("p", null, "Closed details body")),
    h("span", { id: "recharts_measurement_span", style: { position: "absolute", top: "-20000px" } }, "0 k€"),
    h("span", { id: "off-left", style: { position: "absolute", left: "-9999px" } }, "off left text"),
    h("div", { id: "fixed-out", style: { position: "fixed" } }, "fixed offscreen drawer"),
  );
  const report = await renderedPage(page, [], () => {
    const box = (id: string, rect: Partial<DOMRect>) => {
      const el = document.getElementById(id)!;
      el.getBoundingClientRect = () =>
        ({ x: 0, y: 0, top: 0, bottom: 0, left: 0, right: 0, width: 0, height: 0, toJSON: () => ({}), ...rect }) as DOMRect;
    };
    box("sr-edge", { top: -1, bottom: 0, left: -1, right: 0, width: 1, height: 1 });
    box("recharts_measurement_span", { top: -20000, bottom: -19982, left: 0, right: 40, width: 40, height: 18 });
    box("off-left", { top: 10, bottom: 30, left: -9999, right: -9900, width: 99, height: 20 });
    box("fixed-out", { top: 0, bottom: 100, left: 2000, right: 2300, width: 300, height: 100 });
  });
  assert.match(report.text, /Dashboard/);
  assert.match(report.text, /Screen reader label/);
  assert.match(report.text, /nested visible text/);
  assert.match(report.text, /Summary shown/);
  for (const absent of [
    "decorative icon",
    "hidden paragraph",
    "inert background",
    "display none text",
    "visibility hidden text",
    "Closed details body",
    "0 k€",
    "off left text",
    "fixed offscreen drawer",
  ]) {
    assert.ok(!report.text.includes(absent), `unexpected ${JSON.stringify(absent)} in ${JSON.stringify(report.text)}`);
  }
});

test("`name#2` picks among controls and fields of one name", async () => {
  const clicked: string[] = [];
  const button = (text: string, id: string) => h("button", { type: "button", onClick: () => clicked.push(id) }, text);
  const block = (title: string, id: string) =>
    h("section", null, h("h2", null, title), h("label", null, "Product", h("input", { name: `${id}.product` })), button("Show", id));
  const page = h(
    "div",
    null,
    block("Cadastre", "a"),
    block("Zoning", "b"),
    button("Version #2", "literal"),
    button("Order #2", "order"),
  );
  const report = await renderedPage(page, [
    "click Show#2",
    "fill product#2=pear",
    "click Version #2",
    "click Order #2",
    "click Show#1",
    "click Show",
  ]);
  assert.deepEqual(clicked, ["b", "literal", "order", "a"]);
  assert.deepEqual(
    report.fields.map((f: any) => f.value),
    ["", "pear"],
  );
  assert.equal(report.failed_action.cause, "several");
  assert.equal(report.failed_action.total, 2);
  assert.deepEqual(report.failed_action.candidates, ["show#1", "show#2"]);
  assert.deepEqual(report.failed_action.about, ['button, under "Cadastre"', 'button, under "Zoning"']);
});

test("a number past the matches lists them, and a name before `#` that matches nothing is not numbered", async () => {
  const page = h(
    "div",
    null,
    h("table", null, h("caption", null, "Lines"), h("tbody", null, h("tr", null, h("td", null, h("input", { name: "qty", "aria-label": "Quantity" }))))),
    h("fieldset", null, h("legend", null, "Totals"), h("input", { name: "total", "aria-label": "Quantity" })),
    h("input", { name: "other", "aria-label": "Quantity" }),
  );
  const report = await renderedPage(page, ["fill Quantity#4=1"]);
  assert.equal(report.failed_action.cause, "none");
  assert.equal(report.failed_action.total, 3);
  assert.deepEqual(report.failed_action.about, [
    'input, name qty, under "Lines"',
    'input, name total, under "Totals"',
    "input, name other",
  ]);
});

test("`Order #2` is not read as a number", async () => {
  const report = await renderedPage(h("button", { type: "button" }, "Order"), ["click Order #2"]);
  assert.equal(report.failed_action.cause, "none");
  assert.equal(report.failed_action.total, undefined);
  assert.deepEqual(report.failed_action.candidates, ["order"]);
});

test("the matches are counted past the thirty listed", async () => {
  const page = h("div", null, ...Array.from({ length: 40 }, (_, i) => h("button", { type: "button", key: i }, "Show")));
  const report = await renderedPage(page, ["click Show"]);
  assert.equal(report.failed_action.total, 40);
  assert.equal(report.failed_action.candidates.length, 30);
  assert.equal(report.failed_action.about.length, 30);
});

test("`wait` pauses between actions and at the end so delayed searches and saves settle", async () => {
  let timer: any;
  const page = h(
    "div",
    null,
    h(
      "label",
      null,
      "Town",
      h("input", {
        name: "town",
        onInput: (e: any) => {
          const val = e.currentTarget.value;
          clearTimeout(timer);
          timer = setTimeout(() => {
            const btn = document.getElementById("pick-town")!;
            btn.textContent = `Pick ${val}`;
            btn.hidden = false;
          }, 250);
        },
      }),
    ),
    h(
      "button",
      {
        id: "pick-town",
        type: "button",
        hidden: true,
        onClick: () => {
          setTimeout(() => {
            void globalThis.fetch("/api/save", { method: "PUT", body: JSON.stringify({ town: "Lyon" }) });
          }, 250);
        },
      },
      "Pick",
    ),
  );
  const report = await renderedPage(page, ["fill Town=Lyon", "wait 350ms", "click Pick Lyon", "wait 350ms"]);
  assert.equal(report.failed_action, null);
  assert.deepEqual(
    report.actions.map((a: any) => `${a.kind} ${a.text}`),
    ["fill Town=Lyon", "wait 350ms", "click Pick Lyon", "wait 350ms"],
  );
  assert.ok(
    report.calls.some((c: any) => c.method === "PUT" && c.path === "/api/save"),
    JSON.stringify(report.calls),
  );
});

test("point clicks resolve accessible names, CSS selectors, `#N`, `@x,y`, and keep email-like names as text", async () => {
  const cdpCalls: any[] = [];
  const clicked: string[] = [];
  const page = h(
    "div",
    null,
    h("canvas", { id: "c1", className: "map", "aria-label": "Map" }),
    h("canvas", { id: "c2" }),
    h("button", { type: "button", onClick: () => clicked.push("ann") }, "ann@example.com"),
    h("button", { type: "button", onClick: () => clicked.push("write") }, "Write to ann@example.com, Bob"),
    h("button", { type: "button", onClick: () => clicked.push("ab") }, "canvas@a,b"),
  );
  const report = await renderedPage(
    page,
    [
      "click Map@50%,50%",
      "click .map@10,20",
      "click canvas#2@50%,50%",
      "click @100,50",
      "click ann@example.com",
      "click Write to ann@example.com, Bob",
      "click canvas@a,b",
    ],
    () => {
      const box = (id: string, left: number, top: number, width: number, height: number) => {
        const el = document.getElementById(id)!;
        el.getBoundingClientRect = () =>
          ({
            x: left,
            y: top,
            left,
            top,
            right: left + width,
            bottom: top + height,
            width,
            height,
            toJSON: () => ({}),
          }) as DOMRect;
      };
      box("c1", 20, 40, 200, 100);
      box("c2", 300, 40, 100, 80);
      (window as any).__baliseCdp = (raw: string) => {
        const msg = JSON.parse(raw);
        cdpCalls.push(msg);
        setTimeout(() => (window as any).__baliseCdpDone?.(msg.id), 10);
      };
    },
  );
  assert.equal(report.failed_action, null);
  assert.deepEqual(clicked, ["ann", "write", "ab"]);
  assert.deepEqual(
    cdpCalls.map(({ op, x, y }) => ({ op, x, y })),
    [
      { op: "click", x: 120, y: 90 },
      { op: "click", x: 30, y: 60 },
      { op: "click", x: 350, y: 80 },
      { op: "click", x: 100, y: 50 },
    ],
  );
});

const mkBox = (left: number, top: number, width: number, height: number) =>
  ({
    x: left,
    y: top,
    left,
    top,
    right: left + width,
    bottom: top + height,
    width,
    height,
    toJSON: () => ({}),
  }) as DOMRect;

test("an ambiguous camelCase selector preserves case in DEV0032 candidates", async () => {
  const report = await renderedPage(
    h("div", null, h("div", { className: "MyHandle" }), h("div", { className: "MyHandle" })),
    ["click .MyHandle@50%,50%"],
  );
  assert.equal(report.failed_action.cause, "several");
  assert.deepEqual(report.failed_action.candidates, [".MyHandle#1", ".MyHandle#2"]);
});

test("a point click on a collapsed canvas is DEV0033", async () => {
  const report = await renderedPage(h("canvas", { id: "flat" }), ["click #flat@50%,50%"], () => {
    document.getElementById("flat")!.getBoundingClientRect = () => mkBox(0, 0, 200, 0);
  });
  assert.equal(report.failed_action.cause, "unusable");
  assert.match(report.failed_action.detail, /has no size/);
});

test("a point outside the element is DEV0033", async () => {
  const report = await renderedPage(h("canvas", { id: "small" }), ["click #small@250,10"], () => {
    document.getElementById("small")!.getBoundingClientRect = () => mkBox(0, 0, 200, 100);
  });
  assert.equal(report.failed_action.cause, "unusable");
  assert.match(report.failed_action.detail, /outside/);
});

test("a bad coordinate point is refused as DEV0033", async () => {
  const report = await renderedPage(h("canvas", { id: "ok" }), ["click #ok@120%,50%"]);
  assert.equal(report.failed_action.cause, "unusable");
  assert.match(report.failed_action.detail, /not a valid point/);
});

test("a missing selector for a point click is DEV0031", async () => {
  const report = await renderedPage(h("canvas", { id: "ok" }), ["click .missing@50%,50%"]);
  assert.equal(report.failed_action.cause, "none");
  assert.ok(report.failed_action.candidates.includes("canvas#ok"), JSON.stringify(report.failed_action));
});

test("a pointer action without the browser binding is refused as DEV0033", async () => {
  const report = await renderedPage(h("canvas", { id: "ok" }), ["click #ok@50%,50%"], () => {
    document.getElementById("ok")!.getBoundingClientRect = () => mkBox(10, 20, 200, 100);
  });
  assert.equal(report.failed_action.cause, "unusable");
  assert.match(report.failed_action.detail, /input binding/);
});

test("drag sends exact coordinates for selectors, points, accessible names, email-like names, and relative offsets", async () => {
  const cdpCalls: any[] = [];
  const page = h(
    "div",
    null,
    h("canvas", { id: "map" }),
    h("div", { id: "h1", className: "handle" }),
    h("div", { id: "h2", "aria-label": "Radius handle" }),
    h("div", { id: "h3", "aria-label": "Write to ann@example.com, Bob" }),
  );
  const report = await renderedPage(
    page,
    [
      "drag .handle -> +100,0",
      "drag #map@50%,50% -> #map@70%,50%",
      "drag Radius handle -> +80,-20",
      "drag Write to ann@example.com, Bob -> Radius handle",
    ],
    () => {
      const box = (id: string, left: number, top: number, width: number, height: number) => {
        document.getElementById(id)!.getBoundingClientRect = () => mkBox(left, top, width, height);
      };
      box("map", 10, 20, 200, 100);
      box("h1", 50, 50, 20, 20);
      box("h2", 200, 100, 20, 20);
      box("h3", 300, 100, 40, 20);
      (window as any).__baliseCdp = (raw: string) => {
        const msg = JSON.parse(raw);
        cdpCalls.push(msg);
        setTimeout(() => (window as any).__baliseCdpDone?.(msg.id), 10);
      };
    },
  );
  assert.equal(report.failed_action, null);
  assert.deepEqual(
    cdpCalls.map(({ op, x1, y1, x2, y2 }) => ({ op, x1, y1, x2, y2 })),
    [
      { op: "drag", x1: 60, y1: 60, x2: 160, y2: 60 },
      { op: "drag", x1: 110, y1: 70, x2: 150, y2: 70 },
      { op: "drag", x1: 210, y1: 110, x2: 290, y2: 90 },
      { op: "drag", x1: 320, y1: 110, x2: 210, y2: 110 },
    ],
  );
});
