// The hooks of React over the generated client, on TanStack Query: reads cached and shared
// between components, changes that make the reads of their resource stale. Written by Balise
// with the rest of this folder: never edited by hand.

import { createElement, useMemo, useState } from "react";
import type { ReactNode } from "react";
import {
  QueryClient,
  QueryClientProvider,
  keepPreviousData,
  useInfiniteQuery as useTanStackInfiniteQuery,
  useMutation as useTanStackMutation,
  useQuery as useTanStackQuery,
  useQueryClient,
} from "@tanstack/react-query";

import type { ApiError, Page, Result, RouteSpec } from "./client.ts";

/** A route of the client. */
type AnyRoute = RouteSpec & ((args: never) => Promise<Result<unknown, string>>);

/** A route that answers a `Page<T>`: a list read with a cursor. */
type PagedRoute = RouteSpec & ((args: never) => Promise<Result<Page<unknown>, string>>);

type ArgsOf<R> = R extends (args: infer A) => unknown ? A : never;
type DataOf<R extends AnyRoute> = Extract<Awaited<ReturnType<R>>, { ok: true }>["data"];
type ErrorOf<R extends AnyRoute> = Extract<Awaited<ReturnType<R>>, { ok: false }>["error"];
type CodeOf<R extends AnyRoute> = ErrorOf<R>["code"];
type ItemOf<R extends AnyRoute> = DataOf<R> extends Page<infer T> ? T : never;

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

/** A read again after an API that did not answer or failed, once; never after a refusal. */
function retry(failures: number, error: unknown): boolean {
  const status = (error as ApiError).status;
  return failures < 1 && (status === 0 || status >= 500);
}

/**
 * Reads a route, `useQuery(orders.get, { params: { id } })`: kept and shared between the
 * components that read it, read again when a change of its resource makes it stale. A
 * numbered page keeps the last one shown while the next is read.
 */
export function useQuery<R extends AnyRoute>(route: R, ...[args, options]: Read<R>): QueryResult<DataOf<R>, ErrorOf<R>> {
  const query = useTanStackQuery<unknown, ApiError>({
    queryKey: key(route, args),
    queryFn: () => read(route, args),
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
    queryFn: ({ pageParam }) => read(route, withCursor(args, pageParam)) as Promise<Page<unknown>>,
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

/** What a read is kept under: its resource first, which a change makes stale. */
function key(route: RouteSpec, args: unknown): unknown[] {
  return [route.resource, `${route.method} ${route.path}`, args ?? {}];
}

function call(route: AnyRoute, args: unknown): Promise<Result<unknown>> {
  return (route as unknown as (args: unknown) => Promise<Result<unknown>>)(args);
}

/** The data of a route, or its error thrown, as TanStack Query reads them. */
async function read(route: AnyRoute, args: unknown): Promise<unknown> {
  const res = await call(route, args);
  if (!res.ok) throw res.error;
  return res.data;
}

function withCursor(args: unknown, cursor: string | null): unknown {
  if (cursor === null) return args;
  const given = (args ?? {}) as { query?: Record<string, unknown> };
  return { ...given, query: { ...given.query, cursor } };
}
