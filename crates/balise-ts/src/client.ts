// The runtime of the generated client: calls, results, errors, names, pages, files, rules
// and channels. Written by Balise with the rest of this folder: never edited by hand.

/** The id of a model, as the API writes it: `order_01jb8xk3m2f7q9t0v5n6c4d2ha`. */
export type Id<M extends string> = string & { readonly __model: M };

/** The page a list route is asked for, with a cursor: `nextCursor` of the page before. */
export interface CursorQuery {
  cursor?: string;
  perPage?: number;
}

/** The page a list route is asked for, by its number from 1. */
export interface NumberedQuery {
  page?: number;
  perPage?: number;
}

/** One page of a list read with a cursor: for infinite scroll. */
export interface Page<T> {
  items: T[];
  nextCursor: string | null;
  prevCursor: string | null;
  hasMore: boolean;
  total: number | null;
  /** Whether `total` is the database's estimate, for a large table. */
  totalEstimated: boolean;
}

/** One page of a list read by number: for page controls. */
export interface NumberedPage<T> {
  items: T[];
  page: number;
  perPage: number;
  total: number;
  totalPages: number;
}

/** A place, as a map library reads it: GeoJSON, longitude first. */
export interface Point {
  type: "Point";
  coordinates: [longitude: number, latitude: number];
}

/** An area, as a map library reads it: a GeoJSON `Polygon`, or a `MultiPolygon` for several parts. */
export type Polygon =
  | { type: "Polygon"; coordinates: [longitude: number, latitude: number][][] }
  | { type: "MultiPolygon"; coordinates: [longitude: number, latitude: number][][][] };

/** Any JSON value, of a shape the API does not declare: read it by its `typeof`, or by `Array.isArray`. */
export type JsonValue = null | boolean | number | string | JsonValue[] | { [key: string]: JsonValue };

/** A parameter of a rule that failed: a bound, a unit, the allowed values. */
export type Param = string | number | readonly string[];

/**
 * The rules a field error names, which an app shows in its own words. Stable like the codes:
 * added, never renamed or removed. `""` is an answer of an API older than the rule names.
 */
export type Rule =
  | "required"
  | "type"
  | "min"
  | "max"
  | "length"
  | "email"
  | "url"
  | "one_of"
  | "refuse"
  | "unknown_field"
  | "invalid_geometry"
  | "unique"
  | "references"
  | "check"
  | "file_size"
  | "file_type"
  | "file_count"
  | "conflicts_with"
  | "at_least_one"
  | "wrong_page_mode"
  | "invalid_cursor";

/**
 * What one field did not pass: its code, the rule that failed with its parameters (the same on
 * the client and on the API), and the English message, which stays unless `configure({ messages })`
 * gives another.
 */
export interface FieldError {
  code: string;
  rule: Rule | "";
  params: Record<string, Param>;
  message: string;
}

/** What `configure({ messages })` is asked for: one error, to show in the app's language. */
export interface Localizable {
  code: string;
  /** Of a field error only: `length`, `required`. Top-level errors are keyed by `code`. */
  rule?: Rule | "";
  params: Record<string, Param>;
  /** The English message. */
  message: string;
}

/** An error, as the API answers it, or as the client refuses a request before sending it. */
export interface ApiError<C extends string = string> {
  status: number;
  code: C;
  message: string;
  /** The arguments of the message, as texts: `{ max: "20" }` for `An order has at most {max} lines`. */
  params: Record<string, string>;
  /** In dev only. */
  fix?: string | undefined;
  /** By field, under the names of this client: `unitPriceCents`, `lines.0.sku`. */
  fields: Record<string, FieldError>;
  requestId?: string | undefined;
}

/** What a call gives: never an exception, an aborted call included (`HTTP0017`, to ignore). */
export type Result<T, C extends string = string> =
  | { ok: true; status: number; data: T }
  | { ok: false; error: ApiError<C> };

/** The fields of a type: its name in the API, its name here, and the type it holds. */
/** A field by its name on the wire: its name here, and the shape of the struct it holds, written
 * `{}Name` when the field is a map of them, whose keys are left as they are. */
export type Shape = Record<string, readonly [string, string?]>;

/** How a form reads a field: `number` from a text, `boolean` from a checkbox, `file` and
 * `files` from a file input; `object` and `list` hold other inputs. */
export type FieldKind = "text" | "number" | "boolean" | "file" | "files" | "object" | "list";

/** The rules of one field, its own and its model's together, and what it holds. */
export interface FieldRules {
  kind: FieldKind;
  required?: boolean;
  /** A nullable field of a partial update: `null` clears it, absent leaves it. */
  clearable?: boolean;
  min?: number;
  max?: number;
  length?: { min?: number; max?: number };
  email?: boolean;
  url?: boolean;
  oneOf?: readonly string[];
  /** Texts refused with their own message, compared ignoring ASCII case. */
  refuse?: readonly {
    by: "equals" | "startsWith" | "endsWith" | "contains";
    values: readonly string[];
    message: string;
  }[];
  /** The groups of fields, one of which must be given, this field is in: the names on the wire
   * (the `fields` param of the error) and as the client names them (`keys`, to read the value). */
  atLeastOne?: readonly { fields: readonly string[]; keys: readonly string[] }[];
  /** The rules of the input this field holds. */
  of?: string;
}

/** What a file field accepts. */
export interface FileLimits {
  maxSize: number;
  types: readonly string[];
  maxCount: number;
}

/** A route, as the generated client declares it. */
export interface RouteSpec {
  /** The resource it belongs to, `orders`: a change through it makes the resource's reads stale. */
  resource: string;
  method: "GET" | "POST" | "PUT" | "PATCH" | "DELETE";
  path: string;
  /** Its path parameters: their names in the API and here. */
  params: readonly (readonly [string, string])[];
  query: string | null;
  body: {
    shape: string;
    multipart: boolean;
    rules: Record<string, FieldRules>;
    files: Record<string, FileLimits>;
  } | null;
  response: {
    status: number;
    shape: string | null;
    page: "cursor" | "numbered" | null;
  };
  page: { mode: "cursor" | "numbered"; default: number; max: number } | null;
  limits: { bodySize: number; timeoutMs: number };
}

/** The options of one call: `signal` aborts it, as it aborts a `fetch`. */
export interface CallOptions {
  signal?: AbortSignal;
}

/**
 * A route of the API: called with its parameters, query and body, then the options of the
 * call. An aborted call gives `{ ok: false }` with the code `HTTP0017`, which the
 * caller that aborted ignores; nothing makes a call reject.
 */
export type Route<A, T, C extends string> = RouteSpec &
  ({} extends A
    ? (args?: A, options?: CallOptions) => Promise<Result<T, C>>
    : (args: A, options?: CallOptions) => Promise<Result<T, C>>);

/** A route that sends a stored file, as the generated client declares it. */
export interface FileSpec {
  resource: string;
  method: "GET";
  path: string;
  /** Its path parameters: their names in the API and here. */
  params: readonly (readonly [string, string])[];
  query: string | null;
}

/**
 * A route that sends a stored file: never called, its URL is given to the browser, which
 * sends the session's cookie with it: `<img src={shops.logo.url({ params: { id } })} />`.
 */
export type FileRoute<A> = FileSpec & {
  url: {} extends A ? (args?: A) => string : (args: A) => string;
};

/** A channel, as the generated client declares it. */
export interface ChannelSpec {
  /** The resource it belongs to, `orders`: its events make the resource's reads stale. */
  resource: string;
  path: string;
  /** Its path parameters: their names in the API and here. */
  params: readonly (readonly [string, string])[];
  /** The type of its events, for their names here. */
  event: string | null;
}

/**
 * A channel of the API: subscribed to with its parameters, `subscribe(orders.live, { params },
 * { onEvent })`, and its events typed `E`.
 */
export type Channel<A, E, C extends string> = ChannelSpec & {
  /** Its parameters, events and codes: for the types only, never there. */
  readonly __types?: (args: A) => [E, C];
};

/**
 * Where a subscription is: `connecting` until the API allows it, then `open`; `closed` while
 * the connection is lost, until it is opened again; `refused` by the channel, for good.
 */
export type ChannelStatus = "connecting" | "open" | "closed" | "refused";

/** What a subscription is told. */
export interface ChannelHandlers<E, C extends string> {
  /** Each event of the channel, under the client's names. */
  onEvent?: (event: E) => void;
  /**
   * Each change of status, with the error of `closed` and `refused`: `open` after `closed`
   * means events may have been missed meanwhile.
   */
  onStatus?: (status: ChannelStatus, error: ApiError<C> | null) => void;
}

const options: {
  fetch?: typeof fetch;
  EventSource?: typeof EventSource;
  origin: string;
  messages?: ((error: Localizable) => string | undefined) | undefined;
} = { origin: "" };

/** The error with the app's message, when `configure({ messages })` gives one. */
function localize<E extends Localizable>(error: E): E {
  const text = options.messages?.(error);
  return text === undefined ? error : { ...error, message: text };
}

/** A field error, in the app's language. */
export function fieldError(code: string, rule: Rule, params: Record<string, Param>, message: string): FieldError {
  return localize({ code, rule, params, message });
}

/** An error of the client itself, or of a frame of a channel: no field, `params` as the API gives them. */
function apiError(status: number, code: string, message: string, params: Record<string, string> = {}): ApiError {
  return localize({ status, code, message, params, fields: {} });
}

/**
 * Where the API is, for code that does not run on the page's origin, and the `fetch` and
 * `EventSource` to reach it with: by default, the page's origin and the global ones.
 */
export function configure(set: {
  fetch?: typeof fetch;
  EventSource?: typeof EventSource;
  origin?: string;
  /**
   * The app's own text for an error, in its language: given every error the client builds
   * (a field's, an answer's, a request's refused before it is sent), it returns the message to
   * show, or `undefined` to keep the English. Field errors are keyed by `rule`, the others by `code`.
   */
  messages?: ((error: Localizable) => string | undefined) | undefined;
}): void {
  if ("messages" in set) options.messages = set.messages;
  if (set.fetch !== undefined) options.fetch = set.fetch;
  if (set.EventSource !== undefined) options.EventSource = set.EventSource;
  if (set.origin !== undefined) options.origin = set.origin;
}

/** The routes' and channels' builder, for the types of this client. */
export function client(shapes: Record<string, Shape>, rules: Record<string, Record<string, FieldRules>>, base: string) {
  live.base = base;
  live.shapes = shapes;
  return {
    route<A, T, C extends string>(spec: RouteSpec): Route<A, T, C> {
      const call = (args?: unknown, options?: CallOptions) =>
        send(spec, (args ?? {}) as Args, shapes, options) as Promise<Result<T, C>>;
      return Object.assign(call, spec) as Route<A, T, C>;
    },
    file<A>(spec: FileSpec): FileRoute<A> {
      const url = (args?: unknown) => address(spec, (args ?? {}) as Args, shapes);
      return { ...spec, url } as FileRoute<A>;
    },
    channel<A, E, C extends string>(spec: ChannelSpec): Channel<A, E, C> {
      return spec;
    },
    /** The fields of `value` that break the rules of the input `name`, by field. */
    validate(name: string, value: unknown): Record<string, FieldError> {
      const errors: Record<string, FieldError> = {};
      check(rules, name, value, "", errors);
      return errors;
    },
  };
}

interface Args {
  params?: Record<string, unknown>;
  query?: Record<string, unknown>;
  body?: unknown;
}

/** What the page keys are called in a query string. */
const PAGE_KEYS: Record<string, string> = { cursor: "cursor", perPage: "per_page", page: "page" };

/** The URL of a call: its path filled with its parameters, then its query. */
function address(spec: RouteSpec | FileSpec, args: Args, shapes: Record<string, Shape>): string {
  const path = fill(spec.path, spec.params, args.params);
  const query = new URLSearchParams();
  const fields = spec.query === null ? {} : shapes[spec.query];
  for (const [name, value] of Object.entries(args.query ?? {})) {
    if (value === undefined || value === null) continue;
    const wire = PAGE_KEYS[name] ?? wireName(fields, name);
    query.append(wire, String(value));
  }
  const search = query.toString();
  return `${options.origin}${path}${search === "" ? "" : `?${search}`}`;
}

async function send(spec: RouteSpec, args: Args, shapes: Record<string, Shape>, call?: CallOptions): Promise<Result<unknown>> {
  const path = fill(spec.path, spec.params, args.params);
  const url = address(spec, args, shapes);

  const headers: Record<string, string> = { accept: "application/json" };
  const init: RequestInit = { method: spec.method, headers };
  if (call?.signal !== undefined) init.signal = call.signal;
  if (spec.body !== null) {
    if (spec.body.multipart) {
      const refused = refuse(spec.body.files, args.body as Record<string, unknown>);
      if (refused !== null) return { ok: false, error: refused };
      init.body = form(args.body as Record<string, unknown>, shapes[spec.body.shape]);
    } else {
      init.body = JSON.stringify(convert(args.body, spec.body.shape, shapes, true));
      headers["content-type"] = "application/json";
    }
  }
  if (spec.response.status === 303) init.redirect = "manual";

  if (call?.signal?.aborted) return aborted(path);
  let response: Response;
  try {
    response = await (options.fetch ?? fetch)(url, init);
  } catch (cause) {
    if (call?.signal?.aborted) return aborted(path);
    return unreached(path, String(cause));
  }
  if (response.ok || response.type === "opaqueredirect" || response.status === 303) {
    if (spec.response.shape === null) return { ok: true, status: response.status, data: undefined };
    let raw: unknown;
    try {
      raw = await response.json();
    } catch (cause) {
      if (call?.signal?.aborted) return aborted(path);
      return unreached(path, String(cause));
    }
    const data = spec.response.page === null
      ? convert(raw, spec.response.shape, shapes, false)
      : page(raw, spec.response.shape, spec.response.page, shapes);
    return { ok: true, status: response.status, data };
  }
  let body: unknown;
  try {
    body = await response.json();
  } catch {
    if (call?.signal?.aborted) return aborted(path);
    return unreached(path, `it answered ${response.status} without an error of Balise`);
  }
  const error = (body as { error?: Record<string, unknown> })?.error;
  if (error === undefined) {
    return unreached(path, `it answered ${response.status} without an error of Balise`);
  }
  const shape = spec.body?.shape ?? spec.query;
  const fieldErrors: Record<string, FieldError> = {};
  // An API older than `rule` and `params` answers without them: read as no rule and no params.
  for (const [wire, field] of Object.entries((error.fields ?? {}) as Record<string, Partial<FieldError>>)) {
    fieldErrors[fieldPath(wire, shape, shapes)] = localize({
      ...field,
      code: String(field.code),
      rule: field.rule ?? "",
      params: field.params ?? {},
      message: String(field.message),
    });
  }
  return {
    ok: false,
    error: localize({
      status: response.status,
      code: String(error.code),
      message: String(error.message),
      params: (error.params ?? {}) as Record<string, string>,
      fix: error.fix === undefined ? undefined : String(error.fix),
      fields: fieldErrors,
      requestId: error.request_id === undefined ? undefined : String(error.request_id),
    }),
  };
}

/** A path with the values of its parameters, each as one segment. */
function fill(path: string, params: ChannelSpec["params"], values: Record<string, unknown> | undefined): string {
  for (const [wire, name] of params) {
    path = path.replace(`{${wire}}`, encodeURIComponent(String(values?.[name])));
  }
  return path;
}

/** `HTTP0015`: no answer from the API. */
function unreached(path: string, cause: string): Result<unknown> {
  const message = `The request to ${path} got no answer from the API: ${cause}`;
  return { ok: false, error: apiError(0, "HTTP0015", message, { path, cause }) };
}

/** `HTTP0017`: the call's `signal` was aborted; its caller does not want the result. */
function aborted(path: string): Result<unknown> {
  return { ok: false, error: apiError(0, "HTTP0017", `The call to ${path} was aborted by its signal`, { path }) };
}

/** A value of the API's names into this client's, or back with `toWire`, field by field. */
function convert(value: unknown, shape: string | null | undefined, shapes: Record<string, Shape>, toWire: boolean): unknown {
  if (value === null || value === undefined || shape === null || shape === undefined) return value;
  if (Array.isArray(value)) return value.map((item) => convert(item, shape, shapes, toWire));
  if (typeof value !== "object" || isFile(value)) return value;
  if (shape.startsWith("{}")) {
    const values = Object.entries(value as Record<string, unknown>);
    return Object.fromEntries(values.map(([key, item]) => [key, convert(item, shape.slice(2), shapes, toWire)]));
  }
  const fields = shapes[shape];
  if (fields === undefined) return value;
  const source = value as Record<string, unknown>;
  const out: Record<string, unknown> = {};
  for (const [wire, [name, nested]] of Object.entries(fields)) {
    const [from, to] = toWire ? [name, wire] : [wire, name];
    if (from in source) out[to] = convert(source[from], nested, shapes, toWire);
  }
  return out;
}

function page(raw: unknown, shape: string, mode: "cursor" | "numbered", shapes: Record<string, Shape>): unknown {
  const wire = raw as Record<string, unknown>;
  const items = convert(wire.items, shape, shapes, false);
  if (mode === "cursor") {
    return {
      items,
      nextCursor: wire.next_cursor,
      prevCursor: wire.prev_cursor,
      hasMore: wire.has_more,
      total: wire.total,
      totalEstimated: wire.total_estimated,
    };
  }
  return {
    items,
    page: wire.page,
    perPage: wire.per_page,
    total: wire.total,
    totalPages: wire.total_pages,
  };
}

/** `lines.0.unit_price` as `lines.0.unitPrice`, through the types the fields hold. */
function fieldPath(path: string, shape: string | null, shapes: Record<string, Shape>): string {
  let current: string | null | undefined = shape;
  return path
    .split(".")
    .map((segment) => {
      if (/^\d+$/.test(segment)) return segment;
      // The key of a map: as it is, then the struct its values are.
      if (current?.startsWith("{}")) {
        current = current.slice(2);
        return segment;
      }
      const field: readonly [string, string?] | undefined =
        current === null || current === undefined ? undefined : shapes[current]?.[segment];
      if (field === undefined) {
        current = undefined;
        return segment;
      }
      current = field[1];
      return field[0];
    })
    .join(".");
}

function wireName(fields: Shape | undefined, name: string): string {
  for (const [wire, [here]] of Object.entries(fields ?? {})) {
    if (here === name) return wire;
  }
  return name;
}

function isFile(value: unknown): boolean {
  return typeof Blob !== "undefined" && value instanceof Blob;
}

/** A multipart body: each file as a part, each other value as text. */
function form(body: Record<string, unknown>, fields: Shape | undefined): FormData {
  const data = new FormData();
  for (const [name, value] of Object.entries(body ?? {})) {
    if (value === undefined || value === null) continue;
    const wire = wireName(fields, name);
    for (const item of Array.isArray(value) ? value : [value]) {
      data.append(wire, isFile(item) ? (item as Blob) : String(item));
    }
  }
  return data;
}

/** The first file the route would refuse, before it is sent: too many, too large, of a type
 * it does not take (by the type the browser gives; the API checks the content). The error is
 * also under its field. */
function refuse(limits: Record<string, FileLimits>, body: Record<string, unknown>): ApiError | null {
  for (const [field, error] of Object.entries(fileErrors(limits, body))) {
    const status = error.code === "FILE0002" ? 415 : 413;
    // The API answers these without a field: its `params` are the arguments of the message,
    // as the field error here carries them.
    return localize({ status, code: error.code, message: error.message, params: error.params as Record<string, string>, fields: { [field]: error } });
  }
  return null;
}

/** The file fields of `body` the route would refuse, by field, as `validate` gives them. */
export function fileErrors(limits: Record<string, FileLimits>, body: unknown): Record<string, FieldError> {
  const errors: Record<string, FieldError> = {};
  const values = (body ?? {}) as Record<string, unknown>;
  for (const [field, limit] of Object.entries(limits)) {
    const value = values[field];
    const files = (Array.isArray(value) ? value : value === undefined || value === null ? [] : [value]) as File[];
    if (files.length > limit.maxCount) {
      const max = String(limit.maxCount);
      errors[field] = fieldError("FILE0003", "file_count", { field, max }, `\`${field}\` takes at most ${max} file(s)`);
      continue;
    }
    for (const file of files) {
      if (file.size > limit.maxSize) {
        const size = formatSize(limit.maxSize);
        errors[field] = fieldError("FILE0001", "file_size", { field, limit: size }, `\`${field}\` is larger than its limit of ${size}`);
        break;
      }
      if (!limit.types.includes(file.type)) {
        const expected = limit.types.map((t) => `\`${t}\``).join(", ");
        const found = file.type || "unknown";
        errors[field] = fieldError("FILE0002", "file_type", { field, expected, found }, `\`${field}\` must be ${expected}; its type is \`${found}\``);
        break;
      }
    }
  }
  return errors;
}

/** `5 MB`, as the API writes sizes. */
function formatSize(bytes: number): string {
  if (bytes < 1024) return `${bytes} bytes`;
  const units = ["KB", "MB", "GB"];
  let size = bytes / 1024;
  let unit = 0;
  while (size >= 1024 && unit < units.length - 1) {
    size /= 1024;
    unit += 1;
  }
  return `${size.toFixed(1).replace(/\.0$/, "")} ${units[unit]}`;
}

/** The rules of the input `name` on `value`, with the codes and messages of the API. */
function check(
  rules: Record<string, Record<string, FieldRules>>,
  name: string,
  value: unknown,
  prefix: string,
  errors: Record<string, FieldError>,
): void {
  const fields = rules[name] ?? {};
  const source = (value ?? {}) as Record<string, unknown>;
  for (const [field, rule] of Object.entries(fields)) {
    const path = `${prefix}${field}`;
    const current = source[field];
    // As the API reads it: `null` is absent.
    if (current === undefined || current === null) {
      if (rule.required) errors[path] = fieldError("VAL0004", "required", {}, "is required");
      continue;
    }
    const broken = brokenRule(rule, current);
    if (broken !== null) {
      errors[path] = fieldError("VAL0006", broken.rule, broken.params, broken.message);
      continue;
    }
    if (rule.of !== undefined) {
      if (Array.isArray(current)) {
        current.forEach((item, i) => check(rules, rule.of as string, item, `${path}.${i}.`, errors));
      } else if (typeof current === "object") {
        check(rules, rule.of, current, `${path}.`, errors);
      }
    }
  }
  // The groups of fields one of which must be given, after the fields' own rules: a field with an
  // error keeps it. "Given" is not absent, `null`, `""` nor `[]`, whitespace being a value.
  for (const [field, rule] of Object.entries(fields)) {
    for (const { fields: names, keys } of rule.atLeastOne ?? []) {
      if (keys.some((key) => isGiven(source[key]))) continue;
      const path = `${prefix}${field}`;
      if (errors[path] !== undefined) continue;
      const wire = names[keys.indexOf(field)];
      const others = names.filter((name) => name !== wire).map((name) => `\`${name}\``);
      const list = others.length > 1 ? `${others.slice(0, -1).join(", ")} or ${others[others.length - 1]}` : others.join("");
      errors[path] = fieldError("VAL0006", "at_least_one", { fields: [...names] }, `is required unless ${list} is given`);
    }
  }
}

function isGiven(value: unknown): boolean {
  return !(value === undefined || value === null || value === "" || (Array.isArray(value) && value.length === 0));
}

/** The rule a value breaks, with the parameters the API gives for it: the same rule, the same params. */
interface Broken {
  rule: Rule;
  params: Record<string, Param>;
  message: string;
}

function brokenRule(rule: FieldRules, value: unknown): Broken | null {
  if (typeof value === "number") {
    if (rule.min !== undefined && value < rule.min) {
      return { rule: "min", params: { min: rule.min }, message: `must be at least ${rule.min}` };
    }
    if (rule.max !== undefined && value > rule.max) {
      return { rule: "max", params: { max: rule.max }, message: `must be at most ${rule.max}` };
    }
  }
  if (rule.length !== undefined && (typeof value === "string" || Array.isArray(value))) {
    // Characters, as Rust counts them, not UTF-16 units.
    const length = typeof value === "string" ? [...value].length : value.length;
    const unit = typeof value === "string" ? "characters" : "items";
    const { min, max } = rule.length;
    if ((min !== undefined && length < min) || (max !== undefined && length > max)) {
      const params: Record<string, Param> = {};
      if (min !== undefined) params.min = min;
      if (max !== undefined) params.max = max;
      params.unit = unit;
      const message = min !== undefined && max !== undefined
        ? `must have from ${min} to ${max} ${unit}`
        : min !== undefined
          ? `must have at least ${min} ${unit}`
          : `must have at most ${max} ${unit}`;
      return { rule: "length", params, message };
    }
  }
  if (typeof value === "string") {
    if (rule.email && !isEmail(value)) return { rule: "email", params: {}, message: "must be an email address" };
    if (rule.url && !isUrl(value)) return { rule: "url", params: {}, message: "must be an http or https URL" };
    for (const { by, values, message } of rule.refuse ?? []) {
      if (refuses(value, by, values)) return { rule: "refuse", params: { by: REFUSE_BY[by], values }, message };
    }
    if (rule.oneOf !== undefined && !rule.oneOf.includes(value)) {
      const message = `must be one of ${rule.oneOf.map((v) => `\`${v}\``).join(", ")}`;
      return { rule: "one_of", params: { values: rule.oneOf }, message };
    }
  }
  return null;
}

/** How the API names the comparison of a `refuse` rule in `params`. */
const REFUSE_BY = { equals: "equals", startsWith: "starts_with", endsWith: "ends_with", contains: "contains" } as const;

// ASCII case folding only, as Rust's `to_ascii_lowercase`: `toLowerCase` would fold more.
function asciiLower(text: string): string {
  return text.replace(/[A-Z]/g, (c) => c.toLowerCase());
}

function refuses(text: string, by: string, values: readonly string[]): boolean {
  const lower = asciiLower(text);
  return values.some((v) => {
    const value = asciiLower(v);
    switch (by) {
      case "equals": return lower === value;
      case "startsWith": return lower.startsWith(value);
      case "endsWith": return lower.endsWith(value);
      default: return lower.includes(value);
    }
  });
}

function isEmail(text: string): boolean {
  const at = text.indexOf("@");
  if (at <= 0) return false;
  const domain = text.slice(at + 1);
  return !domain.includes("@") && domain.includes(".") && !domain.startsWith(".") &&
    !domain.endsWith(".") && !/\s/.test(text);
}

function isUrl(text: string): boolean {
  const rest = text.startsWith("https://") ? text.slice(8) : text.startsWith("http://") ? text.slice(7) : null;
  if (rest === null) return false;
  const host = rest.split(/[/?#]/)[0];
  return host !== "" && !/\s/.test(text);
}

/**
 * Subscribes to one instance of a channel, `subscribe(orders.live, { params: { shopId } },
 * { onEvent })`, until the function it gives is called. The subscriptions of a page share one
 * connection. When they change, the new connection opens first and the old one closes once
 * the new is subscribed to every channel (or refused it), so no event of a channel kept is
 * missed; each event carries a number, and one already seen is not told twice. After a
 * connection is lost, it opens again: sooner, then later, up to 30 s apart. A subscription
 * refused is not asked again.
 */
export function subscribe<A, E, C extends string>(
  channel: Channel<A, E, C>,
  args: A,
  handlers: ChannelHandlers<E, C>,
): () => void {
  const params = (args as { params?: Record<string, unknown> } | undefined)?.params;
  const path = fill(channel.path, channel.params, params);
  const name = path.startsWith(live.base) ? path.slice(live.base.length) : path;
  let found = live.instances.get(name);
  if (found === undefined) {
    found = { spec: channel, subscribers: new Set(), status: "connecting", error: null, told: null };
    live.instances.set(name, found);
    changed();
  }
  const instance = found;
  const subscriber = handlers as ChannelHandlers<unknown, string>;
  instance.subscribers.add(subscriber);
  subscriber.onStatus?.(instance.status, instance.error);
  return () => {
    if (instance.subscribers.delete(subscriber) && instance.subscribers.size === 0) changed();
  };
}

/** One instance of a channel, `/shops/3/orders`, and who it tells. */
interface Instance {
  spec: ChannelSpec;
  subscribers: Set<ChannelHandlers<unknown, string>>;
  status: ChannelStatus;
  error: ApiError | null;
  /** The numbers of the events told, of one epoch: those below what every connection has read are forgotten. */
  told: { epoch: string; seqs: Set<number> } | null;
}

/** What a connection brings, one JSON object each, whatever its transport. */
type Frame =
  | { channel: string; subscribed: true }
  | { channel: string; event: unknown; epoch?: string; seq?: number }
  | { channel: string; status: number; error: Record<string, unknown> }
  | { closed: { code: string; message: string } };

/**
 * How frames come: over SSE, and later over WebSocket. `open` connects for `channels`, gives
 * each frame, then `lost` once if the connection ends by itself; it returns what closes it.
 */
interface Transport {
  open(channels: string[], frame: (frame: Frame) => void, lost: (error: ApiError) => void): () => void;
}

/** A connection, and the channels it was opened with that it has not yet answered for. */
interface Connection {
  channels: string[];
  close: () => void;
  waiting: Set<string>;
  /** The number of the last event it brought, by channel: each connection's frames come in order. */
  last: Map<string, { epoch: string; seq: number }>;
}

/** How long a connection replaced is still listened to, in ms: what it had already sent arrives. */
const DRAIN_MS = 2000;

/** One `EventSource` for every channel of the page, each frame a message. */
const sse: Transport = {
  open(channels, frame, lost) {
    const query = channels.map((channel) => `c=${encodeURIComponent(channel)}`).join("&");
    const at = `${live.base}/_channels`;
    const source = new (options.EventSource ?? EventSource)(`${options.origin}${at}?${query}`);
    let opened = true;
    const close = () => {
      opened = false;
      source.close();
    };
    source.onmessage = (message) => {
      if (opened) frame(JSON.parse(String(message.data)) as Frame);
    };
    // The browser would connect again by itself, with the same channels: the client does,
    // with those the page has then.
    source.onerror = () => {
      if (!opened) return;
      close();
      lost(apiError(0, "HTTP0015", `The channels at ${at} got no answer from the API`, { at }));
    };
    return close;
  },
};

/** The page's subscriptions, and its connection. */
const live = {
  base: "",
  shapes: {} as Record<string, Shape>,
  instances: new Map<string, Instance>(),
  /** The channels the newest connection is opened with. */
  opened: [] as string[],
  /** The connection whose frames are told, while one is open. */
  current: null as Connection | null,
  /** A connection opened for a change of channels, which replaces the current once subscribed. */
  pending: null as Connection | null,
  /** The connection replaced, listened to for events already sent on it, until `drain` ends. */
  draining: null as Connection | null,
  drain: null as ReturnType<typeof setTimeout> | null,
  /** The connection lost since a channel was last allowed: the wait grows with them. */
  failures: 0,
  /** Opens the connection again, once it was lost. */
  timer: null as ReturnType<typeof setTimeout> | null,
  queued: false,
};

/** The subscriptions changed: the connection follows once the current task is done with them. */
function changed(): void {
  if (live.queued) return;
  live.queued = true;
  queueMicrotask(() => {
    live.queued = false;
    reopen();
  });
}

/** Opens a connection for `channels`, whose frames `received` tells. */
function connect(channels: string[]): Connection {
  const connection: Connection = { channels, close: () => {}, waiting: new Set(channels), last: new Map() };
  connection.close = sse.open(
    channels,
    (frame) => received(frame, connection),
    (error) => lost(error, connection),
  );
  return connection;
}

/** Closes the connection replaced, if there is one. */
function endDrain(): void {
  if (live.drain !== null) clearTimeout(live.drain);
  live.drain = null;
  live.draining?.close();
  live.draining = null;
}

/**
 * Opens the connection with the channels the page has, when they are not those it has. When
 * one is open, the new one opens beside it and replaces it once subscribed.
 */
function reopen(): void {
  for (const [name, instance] of live.instances) {
    if (instance.subscribers.size === 0) live.instances.delete(name);
  }
  const wanted = [...live.instances]
    .filter(([, instance]) => instance.status !== "refused")
    .map(([name]) => name)
    .sort();
  const same = wanted.join("\n") === live.opened.join("\n");
  if (same && (live.current !== null || live.pending !== null || live.timer !== null)) return;
  // A connection not yet subscribed is of no use any more; the current one still is.
  endDrain();
  live.pending?.close();
  live.pending = null;
  live.opened = wanted;
  if (wanted.length === 0) {
    live.current?.close();
    live.current = null;
    if (live.timer !== null) clearTimeout(live.timer);
    live.timer = null;
    live.failures = 0;
    return;
  }
  // Once lost, the connection waits for its time.
  if (live.timer !== null) return;
  if (live.current === null) live.current = connect(wanted);
  else if (live.current.channels.join("\n") !== wanted.join("\n")) live.pending = connect(wanted);
}

function received(frame: Frame, connection: Connection): void {
  if (connection !== live.current && connection !== live.pending && connection !== live.draining) return;
  if ("closed" in frame) {
    lost(apiError(0, frame.closed.code, frame.closed.message), connection);
    return;
  }
  // What a connection replaced still sends are events; its answers are no longer wanted.
  if (connection === live.draining && !("event" in frame)) return;
  const instance = live.instances.get(frame.channel);
  if (instance === undefined) return;
  if ("subscribed" in frame) {
    live.failures = 0;
    tell(instance, "open", null);
  } else if ("event" in frame) {
    if (isKnown(instance, frame, connection)) return;
    const event = convert(frame.event, instance.spec.event, live.shapes, false);
    for (const subscriber of [...instance.subscribers]) subscriber.onEvent?.(event);
  } else {
    const error = frame.error;
    tell(instance, "refused", localize({
      status: frame.status,
      code: String(error.code),
      message: String(error.message),
      params: (error.params ?? {}) as Record<string, string>,
      fix: error.fix === undefined ? undefined : String(error.fix),
      fields: {},
      requestId: error.request_id === undefined ? undefined : String(error.request_id),
    }));
  }
  if ("event" in frame) return;
  connection.waiting.delete(frame.channel);
  if (connection === live.pending && connection.waiting.size === 0) {
    // Subscribed to everything: the old connection has nothing the new one lacks.
    endDrain();
    const old = live.current;
    live.current = connection;
    live.pending = null;
    if (old !== null) {
      live.draining = old;
      live.drain = setTimeout(endDrain, DRAIN_MS);
    }
  }
}

/**
 * Whether this event, brought by `connection`, was already told: its epoch and number were,
 * for this channel. The two connections of a change each bring the events in order, but
 * one may be ahead of the other, so a number below the last told is not a duplicate. A new
 * epoch (the server restarted, numbers start again) is never known, and an event without a
 * number always is told.
 */
function isKnown(instance: Instance, frame: { channel: string; epoch?: string; seq?: number }, connection: Connection): boolean {
  const { epoch, seq } = frame;
  if (epoch === undefined || seq === undefined) return false;
  connection.last.set(frame.channel, { epoch, seq });
  let known = true;
  if (instance.told === null || instance.told.epoch !== epoch) {
    instance.told = { epoch, seqs: new Set([seq]) };
    known = false;
  } else if (!instance.told.seqs.has(seq)) {
    instance.told.seqs.add(seq);
    known = false;
  }
  // A number below what every connection of the channel has read can not come again.
  let floor = seq;
  for (const other of [live.current, live.pending, live.draining]) {
    if (other === null || !other.channels.includes(frame.channel)) continue;
    const last = other.last.get(frame.channel);
    floor = Math.min(floor, last !== undefined && last.epoch === epoch ? last.seq : 0);
  }
  for (const told of [...instance.told.seqs]) if (told < floor) instance.told.seqs.delete(told);
  return known;
}

/** The connection is lost: opened again after a wait that doubles each time, from 1 s to 30 s. */
function lost(error: ApiError, connection: Connection): void {
  if (connection === live.draining) {
    // It had nothing left to say that the page needs: the current connection goes on.
    endDrain();
    return;
  }
  if (connection !== live.current && connection !== live.pending) return;
  endDrain();
  live.current?.close();
  live.pending?.close();
  live.current = null;
  live.pending = null;
  for (const instance of live.instances.values()) {
    if (instance.status !== "refused") tell(instance, "closed", error);
  }
  const wait = Math.min(30_000, 1000 * 2 ** live.failures);
  live.failures += 1;
  // Not every page at once, after the server restarts.
  live.timer = setTimeout(() => {
    live.timer = null;
    live.opened = [];
    reopen();
  }, wait * (0.5 + Math.random() / 2));
}

function tell(instance: Instance, status: ChannelStatus, error: ApiError | null): void {
  if (instance.status === status && instance.error === error) return;
  instance.status = status;
  instance.error = error;
  for (const subscriber of [...instance.subscribers]) subscriber.onStatus?.(status, error);
}
