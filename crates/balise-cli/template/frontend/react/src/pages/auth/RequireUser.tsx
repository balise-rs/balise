import type { ReactNode } from "react";
import { Navigate, useLocation } from "react-router";
import { useCurrentUser } from "./useCurrentUser";

/**
 * Shows `children` to a signed-in user only; sends anyone else to the sign-in page, which
 * comes back here. The API refuses them anyway (`401`): this spares a page of errors.
 */
export function RequireUser({ children }: { children: ReactNode }) {
  const user = useCurrentUser();
  const location = useLocation();
  if (user === undefined) return null;
  if (user === null) {
    const next = encodeURIComponent(location.pathname + location.search);
    return <Navigate to={`/sign-in?next=${next}`} replace />;
  }
  return children;
}
