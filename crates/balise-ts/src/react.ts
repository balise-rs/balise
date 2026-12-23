// The hooks of React over the generated client, on TanStack Query: reads cached and shared
// between components, changes and events that make the reads of their resource stale. Written by Balise
// with the rest of this folder: never edited by hand.

import { createElement, useEffect, useMemo, useRef, useState } from "react";
import type { ChangeEvent, FormEvent, ReactNode } from "react";
import {
  QueryClient,
  QueryClientProvider,
  keepPreviousData,
  useInfiniteQuery as useTanStackInfiniteQuery,
  useMutation as useTanStackMutation,
  useQuery as useTanStackQuery,
  useQueryClient,
} from "@tanstack/react-query";

import { fieldError, fileErrors, subscribe } from "./client.ts";
import type {
  ApiError,
  Channel,
  ChannelStatus,
  FieldError,
  FieldKind,
  FieldRules,
  Page,
  Result,
  RouteSpec,
} from "./client.ts";
import { rules } from "./rules.ts";
import { validate } from "./routes.ts";

/** A route of the client. */
type AnyRoute = RouteSpec & ((args: never) => Promise<Result<unknown, string>>);

/** A route that answers a `Page<T>`: a list read with a cursor. */
type PagedRoute = RouteSpec & ((args: never) => Promise<Result<Page<unknown>, string>>);

type ArgsOf<R> = R extends (args: infer A) => unknown ? A : never;
type DataOf<R extends AnyRoute> = Extract<Awaited<ReturnType<R>>, { ok: true }>["data"];
type ErrorOf<R extends AnyRoute> = Extract<Awaited<ReturnType<R>>, { ok: false }>["error"];
type CodeOf<R extends AnyRoute> = ErrorOf<R>["code"];
type ItemOf<R extends AnyRoute> = DataOf<R> extends Page<infer T> ? T : never;
type BodyOf<R> = NonNullable<ArgsOf<R>> extends { body: infer B } ? B : never;
type ParamsOf<R> = NonNullable<ArgsOf<R>> extends { params: infer P } ? P : undefined;

/** The arguments of a route, which may be left out when it needs none. */
type Call<R> = {} extends NonNullable<ArgsOf<R>> ? [args?: ArgsOf<R>] : [args: NonNullable<ArgsOf<R>>];

/** The arguments of a route, then the options of a read. */
type Read<R> = {} extends NonNullable<ArgsOf<R>>
  ? [args?: ArgsOf<R>, options?: QueryOptions]
  : [args: NonNullable<ArgsOf<R>>, options?: QueryOptions];

/** The options of a read. */
export interface QueryOptions {
  /** `false` to wait, while what the read needs is not known yet. */
  enabled?: boolean;
}

/** What a read gives: pending, failed, or its data. */
export type QueryResult<T, E> = {
  /** Whether it is being read, the first time or again. */
  isFetching: boolean;
  /** Reads it again. */
  refetch: () => void;
} & (
  | { isPending: true; isError: false; isSuccess: false; data: undefined; error: null }
  | { isPending: false; isError: true; isSuccess: false; data: undefined; error: E }
  | { isPending: false; isError: false; isSuccess: true; data: T; error: null }
);

/** What a read of a list page after page gives: its items so far, and the next page. */
export type InfiniteQueryResult<T, E> = QueryResult<{ items: T[]; total: number | null }, E> & {
  /** Reads the next page, whose items are added to `data.items`. */
  fetchNextPage: () => void;
  hasNextPage: boolean;
  isFetchingNextPage: boolean;
};

/** What to do once a change is done, or refused. */
export interface MutationOptions<T, E> {
  onSuccess?: (data: T) => void;
  onError?: (error: E) => void;
}

/** A change, sent with `mutate`, and where it is. */
export type MutationResult<R extends AnyRoute> = {
  /** Sends the change: its result goes to `data` or `error`, and to the hook's options. */
  mutate: (...args: Call<R>) => void;
  /** Sends the change and gives its result, which never throws, as a route's call does. */
  mutateAsync: (...args: Call<R>) => Promise<Result<DataOf<R>, CodeOf<R>>>;
  /** Back to before the first change: no data, no error. */
  reset: () => void;
} & (
  | { isPending: boolean; isError: false; isSuccess: false; data: undefined; error: null }
  | { isPending: false; isError: true; isSuccess: false; data: undefined; error: ErrorOf<R> }
  | { isPending: false; isError: false; isSuccess: true; data: DataOf<R>; error: null }
);

/** Where the hooks keep what they read: once, around the app. */
export function BaliseProvider({ children }: { children: ReactNode }): ReactNode {
  const [client] = useState(
    () => new QueryClient({ defaultOptions: { queries: { retry } } }),
  );
  return createElement(QueryClientProvider, { client }, children);
}

/** A read again after an API that did not answer or failed, once; never after a refusal or an abort. */
function retry(failures: number, error: unknown): boolean {
  const { status, code } = error as ApiError;
  return code !== "HTTP0017" && failures < 1 && (status === 0 || status >= 500);
}

/**
 * Reads a route, `useQuery(orders.get, { params: { id } })`: kept and shared between the
 * components that read it, read again when a change of its resource makes it stale. A
 * numbered page keeps the last one shown while the next is read.
 */
export function useQuery<R extends AnyRoute>(route: R, ...[args, options]: Read<R>): QueryResult<DataOf<R>, ErrorOf<R>> {
  const query = useTanStackQuery<unknown, ApiError>({
    queryKey: key(route, args),
    queryFn: ({ signal }) => read(route, args, signal),
    enabled: options?.enabled ?? true,
    ...(route.page?.mode === "numbered" ? { placeholderData: keepPreviousData } : {}),
  });
  return {
    data: query.data,
    error: query.error,
    isPending: query.isPending,
    isError: query.isError,
    isSuccess: query.isSuccess,
    isFetching: query.isFetching,
    refetch: () => void query.refetch(),
  } as QueryResult<DataOf<R>, ErrorOf<R>>;
}

/**
 * Reads a list page after page, for infinite scroll, `useInfiniteQuery(orders.list, { query })`:
 * `data.items` holds the items of every page read, `fetchNextPage` reads one more.
 */
export function useInfiniteQuery<R extends PagedRoute>(
  route: R,
  ...[args, options]: Read<R>
): InfiniteQueryResult<ItemOf<R>, ErrorOf<R>> {
  const query = useTanStackInfiniteQuery({
    queryKey: [...key(route, args), "pages"],
    queryFn: ({ pageParam, signal }) =>
      read(route, withCursor(args, pageParam), signal) as Promise<Page<unknown>>,
    initialPageParam: null as string | null,
    getNextPageParam: (last: Page<unknown>) => (last.hasMore ? last.nextCursor : null),
    enabled: options?.enabled ?? true,
  });
  const pages = query.data?.pages;
  const data = useMemo(
    () => pages && { items: pages.flatMap((page) => page.items), total: pages[0]?.total ?? null },
    [pages],
  );
  return {
    data,
    error: query.error,
    isPending: query.isPending,
    isError: query.isError,
    isSuccess: query.isSuccess,
    isFetching: query.isFetching,
    refetch: () => void query.refetch(),
    fetchNextPage: () => void query.fetchNextPage(),
    hasNextPage: query.hasNextPage,
    isFetchingNextPage: query.isFetchingNextPage,
  } as InfiniteQueryResult<ItemOf<R>, ErrorOf<R>>;
}

/**
 * A change through a route, `useMutation(orders.update, { onSuccess })`, then
 * `mutate({ params: { id }, body })`. Once it is done, every read of its resource is stale,
 * and read again where it is shown.
 */
export function useMutation<R extends AnyRoute>(
  route: R,
  options?: MutationOptions<DataOf<R>, ErrorOf<R>>,
): MutationResult<R> {
  const client = useQueryClient();
  const mutation = useTanStackMutation<Result<unknown> & { ok: true }, ApiError, unknown>({
    mutationFn: async (args) => {
      const res = await call(route, args);
      if (!res.ok) throw res.error;
      return res;
    },
    onSuccess: (res) => {
      void client.invalidateQueries({ queryKey: [route.resource] });
      options?.onSuccess?.(res.data as DataOf<R>);
    },
    onError: (error) => options?.onError?.(error as ErrorOf<R>),
  });
  return {
    mutate: (...[args]: Call<R>) => mutation.mutate(args),
    mutateAsync: async (...[args]: Call<R>) => {
      try {
        return (await mutation.mutateAsync(args)) as Result<DataOf<R>, CodeOf<R>>;
      } catch (error) {
        return { ok: false, error: error as ErrorOf<R> };
      }
    },
    reset: mutation.reset,
    data: mutation.data?.data,
    error: mutation.error,
    isPending: mutation.isPending,
    isError: mutation.isError,
    isSuccess: mutation.isSuccess,
  } as MutationResult<R>;
}

/** A channel of the client. */
type AnyChannel = Channel<never, unknown, string>;

type ChannelArgsOf<H> = H extends Channel<infer A, unknown, string> ? A : never;
type EventOf<H> = H extends Channel<never, infer E, string> ? E : never;
type ChannelErrorOf<H> = H extends Channel<never, unknown, infer C> ? ApiError<C> : never;

/** The options of a subscription. */
export interface ChannelOptions<E> {
  /** Each event, under the client's names. */
  onEvent?: (event: E) => void;
  /** `false` to wait, while what the subscription needs is not known yet. */
  enabled?: boolean;
  /**
   * `false` to keep the reads of the channel's resource as they are when an event comes, or
   * the connection is opened again.
   */
  invalidate?: boolean;
}

/** The parameters of a channel, which may be left out when it has none, then the options. */
type Subscribe<H> = {} extends ChannelArgsOf<H>
  ? [args?: ChannelArgsOf<H>, options?: ChannelOptions<EventOf<H>>]
  : [args: ChannelArgsOf<H>, options?: ChannelOptions<EventOf<H>>];

/** Where a subscription is, and the last event it got. */
export interface ChannelResult<E, Err> {
  /** The last event, or `null` before the first. */
  last: E | null;
  status: ChannelStatus;
  /** Why it is `closed` or `refused`. */
  error: Err | null;
}

/**
 * Subscribes to a channel while the component is shown, `useChannel(orders.live, { params:
 * { shopId } })`: each event makes the reads of the channel's resource stale, and so does a
 * connection opened again after it was lost, when events may have been missed. The
 * components of a page share one connection; when a page's channels change, the new
 * connection opens before the old closes, so a channel kept loses no event and gets none twice.
 */
export function useChannel<H extends AnyChannel>(
  channel: H,
  ...[args, options]: Subscribe<H>
): ChannelResult<EventOf<H>, ChannelErrorOf<H>> {
  const client = useQueryClient();
  const [state, setState] = useState<{ last: unknown; status: ChannelStatus; error: ApiError | null }>({
    last: null,
    status: "connecting",
    error: null,
  });
  // The latest options, without subscribing again when they change.
  const latest = useRef(options);
  latest.current = options;
  const enabled = options?.enabled ?? true;
  const instance = JSON.stringify((args as { params?: unknown } | undefined)?.params ?? {});
  useEffect(() => {
    if (!enabled) return;
    const stale = () => {
      if (latest.current?.invalidate !== false) void client.invalidateQueries({ queryKey: [channel.resource] });
    };
    let lost = false;
    const unsubscribe = subscribe(channel as Channel<unknown, unknown, string>, args, {
      onEvent: (event) => {
        setState((state) => ({ ...state, last: event }));
        stale();
        latest.current?.onEvent?.(event as EventOf<H>);
      },
      onStatus: (status, error) => {
        setState((state) => ({ ...state, status, error }));
        if (status === "open" && lost) stale();
        lost = status === "closed";
      },
    });
    return unsubscribe;
    // The instance is its parameters' values, not the object that holds them.
  }, [channel, instance, enabled, client]);
  return state as ChannelResult<EventOf<H>, ChannelErrorOf<H>>;
}

/** What a read is kept under: its resource first, which a change makes stale. */
function key(route: RouteSpec, args: unknown): unknown[] {
  return [route.resource, `${route.method} ${route.path}`, args ?? {}];
}

function call(route: AnyRoute, args: unknown, signal?: AbortSignal): Promise<Result<unknown>> {
  type Callable = (args: unknown, options: { signal?: AbortSignal }) => Promise<Result<unknown>>;
  return (route as unknown as Callable)(args, { signal });
}

/**
 * The data of a route, or its error thrown, as TanStack Query reads them; aborted when the
 * read is no longer wanted, a search typed further for one.
 */
async function read(route: AnyRoute, args: unknown, signal?: AbortSignal): Promise<unknown> {
  // An aborted read throws `HTTP0017`, which TanStack Query drops: the read was cancelled.
  const res = await call(route, args, signal);
  if (!res.ok) throw res.error;
  return res.data;
}

function withCursor(args: unknown, cursor: string | null): unknown {
  if (cursor === null) return args;
  const given = (args ?? {}) as { query?: Record<string, unknown> };
  return { ...given, query: { ...given.query, cursor } };
}

/**
 * The paths of a form's fields: `quantity`, `address.zipCode`, and through a list of objects
 * `lines.${number}.product`, as `form.field(\`lines.${index}.product\`)` writes it. A path goes
 * five levels in, which a type that holds itself (`children: Node[]`) never ends.
 */
export type FieldPath<T, Depth extends unknown[] = []> = Depth["length"] extends 5
  ? never
  : T extends object
    ? {
        [K in keyof T & string]: NonNullable<T[K]> extends File | readonly File[]
          ? K
          : NonNullable<T[K]> extends readonly (infer Item)[]
            ? Item extends object
              ? K | `${K}.${number}` | `${K}.${number}.${FieldPath<Item, [...Depth, unknown]>}`
              : K
            : NonNullable<T[K]> extends object
              ? K | `${K}.${FieldPath<NonNullable<T[K]>, [...Depth, unknown]>}`
              : K;
      }[keyof T & string]
    : never;

/** The non-empty value type at `P` in `T`, through nested objects, maps and indexed lists. */
type FieldValue<T, P extends string> =
  string extends keyof T
    ? P extends `${infer Head}.${infer Rest}`
      ? FieldValue<NonNullable<T[Head & keyof T]>, Rest>
      : NonNullable<T[P & keyof T]>
    : P extends keyof T
      ? NonNullable<T[P]>
      : P extends `${infer Head}.${infer Rest}`
        ? Head extends keyof T
          ? NonNullable<T[Head]> extends readonly (infer Item)[]
            ? Rest extends `${number}.${infer Tail}`
              ? FieldValue<NonNullable<Item>, Tail>
              : Rest extends `${number}`
                ? NonNullable<Item>
                : never
            : FieldValue<NonNullable<T[Head]>, Rest>
          : never
        : never;

/** How a form field shows a value in another form than the one it sends. */
export interface FieldFormat<V> {
  /** How a non-empty value of the form is shown in the input. */
  format: (value: V) => string;
  /** How non-empty text typed in the input becomes the value sent; `undefined` when it does not parse. */
  parse: (text: string) => V | undefined;
}

/** What to spread on an `<input>`, a `<select>` or a `<textarea>`. */
export interface FieldProps {
  name: string;
  value?: string;
  checked?: boolean;
  onChange: (event: ChangeEvent<HTMLInputElement | HTMLSelectElement | HTMLTextAreaElement>) => void;
}

/** A form's options: the route's path parameters, its first values, what to do once sent. */
export type FormOptions<R extends AnyRoute, Q extends AnyRoute = never> = {
  values?: Partial<BodyOf<R>>;
  /**
   * The `GET` route of the same row, `orders.get`, with the same `params`: read again when a
   * save is refused as `DB0049` (409), it gives `form.conflict` the row as it is now.
   */
  read?: Q;
  onSuccess?: (data: DataOf<R>) => void;
  onError?: (error: ErrorOf<R>) => void;
} & (ParamsOf<R> extends undefined ? { params?: undefined } : { params: ParamsOf<R> });

/** A form, by field: its values, its errors, and how it is sent. */
export interface FormResult<R extends AnyRoute, Q extends AnyRoute = never> {
  /** The props of the field at `path`, to spread on its input; optional `format` shows another form than the one sent. */
  field: <P extends FieldPath<BodyOf<R>>>(path: P, format?: FieldFormat<FieldValue<BodyOf<R>, P>>) => FieldProps;
  /** Checks the values with the API's rules, then sends them: the form's `onSubmit`. */
  submit: (event?: FormEvent) => void;
  /**
   * Checks the fields at `paths` and what they hold, and sends nothing: "Next" in a form in
   * steps. `false` if one of them breaks a rule or is refused by the API; their errors show,
   * and are checked again as they change. The other fields stay silent until `submit`.
   */
  validate: (paths: readonly FieldPath<BodyOf<R>>[]) => boolean;
  /** What each field breaks, by path: the rules before sending, then the API. */
  errors: { [P in FieldPath<BodyOf<R>>]?: FieldError } & { [path: string]: FieldError | undefined };
  /** An error of the API that belongs to no field. */
  error: ErrorOf<R> | null;
  isPending: boolean;
  /**
   * After a save refused as `DB0049` (409), once `read` gave the row as it is now: that row
   * and what the person typed, which `values` still holds. Null otherwise.
   */
  conflict: { current: DataOf<Q>; mine: Partial<BodyOf<R>> } | null;
  /** Ends the conflict, keeping what was typed: the next `submit` replaces the other change. */
  keepMine: () => void;
  /** Ends the conflict with the row as it is now: what was typed is dropped. */
  takeCurrent: () => void;
  values: Partial<BodyOf<R>>;
  setValue: (path: FieldPath<BodyOf<R>>, value: unknown) => void;
  /** Back to the first values, or to those of the last save of a row, without errors. */
  reset: () => void;
}

/** A route that takes a body: the only ones a form sends. */
type WithBody<R> = R & (NonNullable<ArgsOf<R>> extends { body: unknown } ? unknown : { "useForm takes a route with a body": never });

/**
 * A form that sends a route's body, `useForm(orders.create, { onSuccess })`: each field with
 * `form.field("quantity")`, or `form.field("unitPriceCents", { format, parse })` when the input
 * shows another form than the one sent, and its errors in `form.errors.quantity`. It checks the
 * values with the API's rules before sending, and places the API's refusals under their fields;
 * in a form in steps, `form.validate(["name"])` checks the fields of one step. Once
 * sent, the reads of its resource are stale, as after `useMutation`. `values` is read once;
 * after a save by a `PATCH` or `PUT` route, the form holds the row the route returned, its
 * fields the body shares: its `updated_at`, which the next save sends back, with them.
 * When someone else saved the row first (`DB0049`, 409) and `read` is given, the values stay
 * and `form.conflict` holds the row as it is now: `keepMine()` or `takeCurrent()` ends it.
 * Put `noValidate` on the `<form>`: otherwise the browser's own validation (`type="url"`,
 * `type="email"`, `required`…) stops the submit before `submit` runs, with no call and no message.
 */
export function useForm<R extends AnyRoute, Q extends AnyRoute = never>(
  route: WithBody<R>,
  ...[options]: ParamsOf<R> extends undefined ? [options?: FormOptions<R, Q>] : [options: FormOptions<R, Q>]
): FormResult<R, Q> {
  const [first] = useState(() => (options?.values ?? {}) as Record<string, unknown>);
  // What `reset` goes back to: the first values, then those of the last save of a row.
  const base = useRef(first);
  const [values, setValues] = useState<Record<string, unknown>>(first);
  // The values as last set, for two changes before the next render.
  const latest = useRef(values);
  // What is typed in a formatted or number field, as typed: `12.` or text that does not parse yet.
  const [typed, setTyped] = useState<Record<string, Typed>>({});
  // The typed text as last written, for `validate` or `submit` right after `onChange`.
  const latestTyped = useRef(typed);
  const writeTyped = (next: Record<string, Typed>) => {
    latestTyped.current = next;
    setTyped(next);
  };
  // The fields checked as they change: those given to `validate`, all of them once submitted.
  // A ref, as `latest`: `setValue` may follow `validate` or `submit` before the next render.
  const watched = useRef<true | readonly string[]>([]);
  const [checked, setChecked] = useState<Record<string, FieldError>>({});
  const [refused, setRefused] = useState<Record<string, FieldError>>({});
  // The refusals as last set, for `validate` right after `setValue`.
  const latestRefused = useRef(refused);
  const refuse = (next: Record<string, FieldError>) => {
    latestRefused.current = next;
    setRefused(next);
  };
  const [conflicted, setConflicted] = useState(false);
  const client = useQueryClient();
  /** Takes from `data`, a row, the fields of the body that `take` says; `rebase` makes them what `reset` goes back to. */
  function adopt(data: unknown, take: (name: string) => boolean, rebase: boolean): void {
    const row = data as Record<string, unknown> | null | undefined;
    if (route.body === null || typeof row !== "object" || row === null) return;
    const saved = { ...latest.current };
    let nextTyped = latestTyped.current;
    for (const name of Object.keys(route.body.rules)) {
      if (!(name in row) || !take(name)) continue;
      // An empty field is absent, as the form sends it.
      if (row[name] === null) delete saved[name];
      else saved[name] = row[name];
      if (!rebase) nextTyped = dropTyped(nextTyped, name, saved[name], latest.current);
    }
    latest.current = saved;
    setValues(saved);
    if (rebase) {
      // What `reset` goes back to, and no text as typed any more.
      base.current = saved;
      writeTyped({});
    } else if (nextTyped !== latestTyped.current) {
      writeTyped(nextTyped);
    }
  }
  // The row as it is now, once a conflict asks for it and it is read again.
  const readRoute = (options?.read ?? route) as unknown as AnyRoute;
  const readArgs = options?.params === undefined ? undefined : { params: options.params };
  const current = useQuery(readRoute, ...([readArgs, { enabled: conflicted && options?.read !== undefined }] as never as Read<AnyRoute>));
  const currentRow = conflicted && current.isSuccess && !current.isFetching ? current.data : undefined;
  // Its types are the hook's: the mutation's are those of any route.
  const mutation = useMutation(route as unknown as AnyRoute, {
    onSuccess: (data) => {
      // A row saved: the form holds it as the route returned it, to save it again.
      setConflicted(false);
      if (route.method === "PATCH" || route.method === "PUT") adopt(data, () => true, true);
      options?.onSuccess?.(data as DataOf<R>);
    },
    onError: (error) => {
      if (error.status === 409 && error.code === "DB0049" && options?.read !== undefined) {
        // Someone saved first: what was typed stays, and the row is read as it is now.
        setConflicted(true);
        void client.invalidateQueries({ queryKey: [route.resource] });
      }
      refuse(error.fields);
      options?.onError?.(error as ErrorOf<R>);
    },
  });
  const body = route.body;

  /** What the rules, the file limits and the inputs that did not parse refuse in `next`. */
  const check = (next: Record<string, unknown>) => {
    if (body === null) return {};
    const broken: Record<string, FieldError> = { ...validate(body.shape, next), ...fileErrors(body.files, next) };
    for (const [path, entry] of Object.entries(latestTyped.current)) {
      if (entry.invalid) broken[path] = invalidError(kindOf(body.shape, path));
    }
    return broken;
  };

  /** Of `broken`, what the fields checked as they change show. */
  const shown = (broken: Record<string, FieldError>, next: Record<string, unknown>) => {
    const paths = watched.current;
    if (paths === true) return broken;
    return Object.fromEntries(Object.entries(broken).filter(([name]) => concerns(paths, name, next)));
  };

  const writeValue = (path: string, value: unknown) => {
    const next = setAt(latest.current, path, value);
    latest.current = next;
    setValues(next);
    setChecked(shown(check(next), next));
    // What the API refused in the value, and in what it holds: a list, its items.
    const kept = Object.entries(latestRefused.current).filter(([name]) => !covers([path], name));
    if (kept.length < Object.keys(latestRefused.current).length) refuse(Object.fromEntries(kept));
  };

  const setValue = (path: string, value: unknown) => {
    const nextTyped = dropTyped(latestTyped.current, path, value, latest.current);
    if (nextTyped !== latestTyped.current) writeTyped(nextTyped);
    writeValue(path, value);
  };

  const field = (path: string, format?: FieldFormat<unknown>): FieldProps => {
    const kind = kindOf(body?.shape ?? null, path);
    const value = getAt(values, path);
    const active = (format ?? (kind === "number" ? NUMBER_FORMAT : undefined)) as FieldFormat<unknown> | undefined;
    if (active !== undefined) {
      const entry = typed[path];
      const shownValue =
        entry !== undefined && Object.is(entry.value, value)
          ? entry.text
          : value === undefined || value === null
            ? ""
            : active.format(value);
      const onChange = (event: ChangeEvent<HTMLInputElement | HTMLSelectElement | HTMLTextAreaElement>) => {
        const text = event.target.value;
        if (text === "") {
          if (path in latestTyped.current) {
            const { [path]: _, ...rest } = latestTyped.current;
            writeTyped(rest);
          }
          return writeValue(path, undefined);
        }
        if (text.trim() === "") {
          writeTyped({ ...latestTyped.current, [path]: { text, value: undefined } });
          return writeValue(path, undefined);
        }
        const parsed = active.parse(text);
        if (parsed === undefined || parsed === null || (typeof parsed === "number" && !Number.isFinite(parsed))) {
          writeTyped({ ...latestTyped.current, [path]: { text, value: undefined, invalid: true } });
          return writeValue(path, undefined);
        }
        writeTyped({ ...latestTyped.current, [path]: { text, value: parsed } });
        return writeValue(path, parsed);
      };
      return { name: path, value: shownValue, onChange };
    }
    const onChange = (event: ChangeEvent<HTMLInputElement | HTMLSelectElement | HTMLTextAreaElement>) => {
      const target = event.target as HTMLInputElement;
      switch (kind) {
        case "boolean":
          return setValue(path, target.checked);
        case "file":
          return setValue(path, target.files?.[0] ?? undefined);
        case "files":
          return setValue(path, Array.from(target.files ?? []));
        default:
          // An empty field is absent, as the API reads it.
          return setValue(path, target.value === "" ? undefined : target.value);
      }
    };
    switch (kind) {
      case "boolean":
        return { name: path, checked: value === true, onChange };
      case "file":
      case "files":
        return { name: path, onChange };
      default:
        return { name: path, value: value === undefined || value === null ? "" : String(value), onChange };
    }
  };

  const validateFields = (paths: readonly string[]): boolean => {
    if (watched.current !== true) watched.current = [...watched.current, ...paths];
    const current = latest.current;
    const broken = check(current);
    setChecked(shown(broken, current));
    return !Object.keys({ ...broken, ...latestRefused.current }).some((name) => concerns(paths, name, current));
  };

  const submit = (event?: FormEvent) => {
    event?.preventDefault();
    watched.current = true;
    const current = latest.current;
    const broken = check(current);
    setChecked(broken);
    if (Object.keys(broken).length > 0) return;
    refuse({});
    setConflicted(false);
    const sent = withClears(current, base.current, body?.shape ?? undefined);
    const args = options?.params === undefined ? { body: sent } : { params: options.params, body: sent };
    mutation.mutate(args as never);
  };

  const endConflict = () => {
    setConflicted(false);
    mutation.reset();
  };

  const keepMine = () => {
    // What the person did not change takes the row's value: its `updated_at`, sent back.
    const mine = latest.current;
    adopt(currentRow, (name) => name in mine && mine[name] === base.current[name], false);
    endConflict();
  };

  const takeCurrent = () => {
    adopt(currentRow, () => true, true);
    watched.current = [];
    setChecked({});
    refuse({});
    endConflict();
  };

  const reset = () => {
    setConflicted(false);
    latest.current = base.current;
    setValues(base.current);
    writeTyped({});
    watched.current = [];
    setChecked({});
    refuse({});
    mutation.reset();
  };

  const error = mutation.error as ApiError | null;
  // A conflict is shown by `conflict` once the row is read; if that fails, as an error.
  const inConflict = conflicted && !current.isError;
  return {
    field: field as FormResult<R>["field"],
    submit,
    validate: validateFields as FormResult<R>["validate"],
    errors: { ...refused, ...checked } as FormResult<R>["errors"],
    error: (error !== null && Object.keys(error.fields).length === 0 && !inConflict ? error : null) as ErrorOf<R> | null,
    isPending: mutation.isPending,
    conflict: (currentRow === undefined ? null : { current: currentRow, mine: values }) as FormResult<R, Q>["conflict"],
    keepMine,
    takeCurrent,
    values: values as Partial<BodyOf<R>>,
    setValue: setValue as FormResult<R>["setValue"],
    reset,
  };
}

/** Whether `name` is one of `paths`, or is held by one: `lines` covers `lines.0.sku`. */
function covers(paths: readonly string[], name: string): boolean {
  return paths.some((path) => name === path || name.startsWith(`${path}.`));
}

/**
 * Whether the error of `name` is one of the fields at `paths`: covered by them, or of an
 * absent input or list that holds one, a required `address` with nothing typed in it.
 */
function concerns(paths: readonly string[], name: string, values: Record<string, unknown>): boolean {
  if (covers(paths, name)) return true;
  const value = getAt(values, name);
  return (value === undefined || value === null) && paths.some((path) => path.startsWith(`${name}.`));
}

/**
 * `values` with `null` for each nullable field of a partial update (`clearable`) that had a
 * value in `first` and is now empty: absent would leave it as it is. Through the inputs
 * and the lists of inputs the fields hold.
 */
function withClears(values: unknown, first: unknown, shape: string | undefined): unknown {
  if (shape === undefined || values === null || typeof values !== "object" || isFileValue(values)) return values;
  if (Array.isArray(values)) {
    const before = Array.isArray(first) ? first : [];
    return values.map((item, i) => withClears(item, before[i], shape));
  }
  const all = rules as Record<string, Record<string, FieldRules>>;
  const before = (first !== null && typeof first === "object" ? first : {}) as Record<string, unknown>;
  const out: Record<string, unknown> = { ...(values as Record<string, unknown>) };
  for (const [name, rule] of Object.entries(all[shape] ?? {})) {
    if (out[name] === undefined && rule.clearable === true && before[name] !== undefined && before[name] !== null) out[name] = null;
    else if (out[name] !== undefined && rule.of !== undefined) out[name] = withClears(out[name], before[name], rule.of);
  }
  return out;
}

function isFileValue(value: object): boolean {
  return typeof File !== "undefined" && value instanceof File;
}

/** What a person typed in a formatted or number input, and the value it parsed to. */
interface Typed {
  text: string;
  value: unknown;
  invalid?: true;
}

/** How a plain number field formats and parses its value. */
const NUMBER_FORMAT: FieldFormat<number> = {
  format: String,
  parse: (text) => {
    const value = Number(text);
    return Number.isFinite(value) ? value : undefined;
  },
};

/** The error of a formatted or number input whose text did not parse. */
function invalidError(kind: FieldKind): FieldError {
  return fieldError(
    "VAL0005",
    "type",
    { expected: kind === "number" ? "number" : "value", found: "text" },
    kind === "number" ? "must be a number, not text" : "must be a valid value, not text",
  );
}

/**
 * Drops typed text and parse errors covered by `path`; when an item of a list is removed
 * (`setValue("lines.0", undefined)`), shifts the following items' paths down by one.
 */
function dropTyped(
  entries: Record<string, Typed>,
  path: string,
  value: unknown,
  before: Record<string, unknown>,
): Record<string, Typed> {
  if (Object.keys(entries).length === 0) return entries;
  const segments = path.split(".");
  const last = segments.at(-1) ?? "";
  const parent = segments.slice(0, -1).join(".");
  const list = value === undefined && segments.length >= 2 && INDEX.test(last) ? getAt(before, parent) : undefined;
  const removed = Array.isArray(list) && Number(last) < list.length ? Number(last) : undefined;
  const prefix = `${parent}.`;
  let changed = false;
  const out: Record<string, Typed> = {};
  for (const [key, entry] of Object.entries(entries)) {
    if (covers([path], key)) {
      changed = true;
      continue;
    }
    if (removed !== undefined && key.startsWith(prefix)) {
      const rest = key.slice(prefix.length);
      const dot = rest.indexOf(".");
      const head = dot === -1 ? rest : rest.slice(0, dot);
      if (INDEX.test(head) && Number(head) > removed) {
        const shifted = `${prefix}${Number(head) - 1}${dot === -1 ? "" : rest.slice(dot)}`;
        out[shifted] = entry;
        changed = true;
        continue;
      }
    }
    out[key] = entry;
  }
  return changed ? out : entries;
}

/** What the field at `path` of the input `shape` holds, through the inputs it holds. */
function kindOf(shape: string | null, path: string): FieldKind {
  let current: string | undefined = shape ?? undefined;
  let kind: FieldKind = "text";
  let inList = false;
  for (const segment of path.split(".")) {
    // The index of an item of a list: the item is of the input the list holds.
    if (inList && INDEX.test(segment)) {
      inList = false;
      continue;
    }
    const all = rules as Record<string, Record<string, FieldRules>>;
    const field: FieldRules | undefined = current === undefined ? undefined : all[current]?.[segment];
    if (field === undefined) return "text";
    kind = field.kind;
    current = field.of;
    inList = field.kind === "list";
  }
  return kind;
}

/** A segment of a path that is an index in a list. */
const INDEX = /^\d+$/;

function getAt(values: Record<string, unknown>, path: string): unknown {
  let current: unknown = values;
  for (const segment of path.split(".")) {
    if (current === null || typeof current !== "object") return undefined;
    current = (current as Record<string, unknown>)[segment];
  }
  return current;
}

/**
 * `values` with `value` at `path`, the objects and lists on the way copied: a list stays a
 * list, and `undefined` at an index removes the item.
 */
function setAt(values: Record<string, unknown>, path: string, value: unknown): Record<string, unknown> {
  return setIn(values, path.split("."), value) as Record<string, unknown>;
}

function setIn(node: unknown, [head = "", ...rest]: string[], value: unknown): unknown {
  if (Array.isArray(node) && INDEX.test(head)) {
    const items = [...node];
    const i = Number(head);
    if (rest.length === 0) {
      if (value === undefined) items.splice(i, 1);
      else items[i] = value;
    } else {
      items[i] = setIn(items[i], rest, value);
    }
    return items;
  }
  const object = node !== null && typeof node === "object" && !Array.isArray(node) ? (node as Record<string, unknown>) : {};
  if (rest.length === 0) {
    const { [head]: _, ...others } = object;
    return value === undefined ? others : { ...object, [head]: value };
  }
  // A list is made where an index comes next, an object otherwise.
  const inner = object[head] ?? (INDEX.test(rest[0] ?? "") ? [] : undefined);
  return { ...object, [head]: setIn(inner, rest, value) };
}
