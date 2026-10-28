import { Link, useNavigate } from "react-router";
import { auth } from "@/balise";
import { useForm } from "@/balise/react";

export function SignIn() {
  const navigate = useNavigate();
  const form = useForm(auth.signIn, { onSuccess: () => navigate("/") });

  return (
    <main>
      <h1>Sign in</h1>
      <form onSubmit={form.submit}>
        <label>
          Email
          <input type="email" autoComplete="email" {...form.field("email")} />
        </label>
        {form.errors.email && <p className="error">{form.errors.email.message}</p>}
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
        <Link to="/forgot-password">Forgot your password?</Link> · <Link to="/sign-up">Sign up</Link>
      </p>
    </main>
  );
}
