import { auth } from "@/balise";
import type { CurrentUserView } from "@/balise";
import { useQuery } from "@/balise/react";

/**
 * The signed-in user: `null` when nobody is (`auth.me` answers `401`), `undefined` while it
 * is read. Read once and shared by every component that asks.
 */
export function useCurrentUser(): CurrentUserView | null | undefined {
  const me = useQuery(auth.me);
  if (me.isPending) return undefined;
  return me.data ?? null;
}

/** Where to go once signed in: the page asked for, `?next=/orders`, on this site only. */
export function nextPage(search: URLSearchParams): string {
  const next = search.get("next") ?? "/";
  return next.startsWith("/") && !next.startsWith("//") ? next : "/";
}

/**
 * Opens `page` as a new load of the app, after a sign-in or a sign-out: nothing read for
 * the user before stays in the cache.
 */
export function reloadAt(page: string) {
  window.location.assign(page);
}
