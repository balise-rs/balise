import { Link } from "react-router";
import { auth } from "@/balise";
import { useForm } from "@/balise/react";
import { reloadAt } from "./useCurrentUser";

/** A new account, signed in at once; a username taken is said. */
export function SignUp() {
  const form = useForm(auth.signUp, { onSuccess: () => reloadAt("/") });

  return (
    <main>
      <h1>Sign up</h1>
      <form noValidate onSubmit={form.submit}>
        <label>
          Username
          <input autoComplete="username" {...form.field("username")} />
        </label>
        {form.errors.username && <p className="error">{form.errors.username.message}</p>}
        <label>
          Password
          <input type="password" autoComplete="new-password" {...form.field("password")} />
        </label>
        {form.errors.password && <p className="error">{form.errors.password.message}</p>}
        {form.error && <p className="error">{form.error.message}</p>}
        <button type="submit" disabled={form.isPending}>
          Sign up
        </button>
      </form>
      <p>
        Already have an account? <Link to="/sign-in">Sign in</Link>
      </p>
    </main>
  );
}
