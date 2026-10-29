import { Link } from "react-router";
import { auth } from "@/balise";
import { useMutation } from "@/balise/react";
import { reloadAt, useCurrentUser } from "./useCurrentUser";

/** Who is signed in, and how to sign out. */
export function Account() {
  const user = useCurrentUser();
  const signOut = useMutation(auth.signOut, { onSuccess: () => reloadAt("/") });

  if (user === undefined) return null;
  return (
    <header>
      <Link to="/">Home</Link>
      {user ? (
        <span>
          {user.username}{" "}
          <button type="button" onClick={() => signOut.mutate()} disabled={signOut.isPending}>
            Sign out
          </button>
        </span>
      ) : (
        <span>
          <Link to="/sign-in">Sign in</Link> <Link to="/sign-up">Sign up</Link>
        </span>
      )}
    </header>
  );
}
