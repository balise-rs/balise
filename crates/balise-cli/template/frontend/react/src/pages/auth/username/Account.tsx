import { Link } from "react-router";
import { auth } from "@/balise";
import { useMutation, useQuery } from "@/balise/react";

/** Who is signed in, and how to sign out; without a session, `auth.me` answers `401`. */
export function Account() {
  const me = useQuery(auth.me);
  const signOut = useMutation(auth.signOut);

  if (me.isPending) return null;
  return (
    <header>
      <Link to="/">Home</Link>
      {me.data ? (
        <span>
          {me.data.username}{" "}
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
