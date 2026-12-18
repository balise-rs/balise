import { Link, useSearchParams } from "react-router";
import { auth } from "@/balise";
import { useForm } from "@/balise/react";
import { nextPage, reloadAt } from "./useCurrentUser";

export function SignIn() {
  const [search] = useSearchParams();
  // Back to the page that asked for a sign-in.
  const form = useForm(auth.signIn, { onSuccess: () => reloadAt(nextPage(search)) });

  return (
    <main>
      <h1>Sign in</h1>
      <form noValidate onSubmit={form.submit}>
        <label>
          Username
          <input autoComplete="username" {...form.field("username")} />
        </label>
        {form.errors.username && <p className="error">{form.errors.username.message}</p>}
        <label>
          Password
          <input type="password" autoComplete="current-password" {...form.field("password")} />
        </label>
        {form.errors.password && <p className="error">{form.errors.password.message}</p>}
        {form.error && <p className="error">{form.error.message}</p>}
        <button type="submit" disabled={form.isPending}>
          Sign in
        </button>
      </form>
      <p>
        No account yet? <Link to="/sign-up">Sign up</Link>
      </p>
    </main>
  );
}
