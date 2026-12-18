import { useState } from "react";
import { Link } from "react-router";
import { auth } from "@/balise";
import { useForm, useQuery } from "@/balise/react";

/**
 * Sign-up answers the same whether the email has an account or not: the mail tells the rest.
 * The password is asked here with `auth.sign_up = "password"`, from the mail's link otherwise.
 */
export function SignUp() {
  const settings = useQuery(auth.settings);
  const [sent, setSent] = useState(false);
  const form = useForm(auth.signUp, { onSuccess: () => setSent(true) });

  if (sent) {
    return (
      <main>
        <h1>Check your mail</h1>
        <p>We sent a link to {form.values.email}: follow it to finish signing up.</p>
      </main>
    );
  }
  return (
    <main>
      <h1>Sign up</h1>
      <form noValidate onSubmit={form.submit}>
        <label>
          Email
          <input type="email" autoComplete="email" {...form.field("email")} />
        </label>
        {form.errors.email && <p className="error">{form.errors.email.message}</p>}
        {settings.data?.passwordAtSignUp && (
          <label>
            Password
            <input type="password" autoComplete="new-password" {...form.field("password")} />
          </label>
        )}
        {form.errors.password && <p className="error">{form.errors.password.message}</p>}
        {form.error && <p className="error">{form.error.message}</p>}
        <button type="submit" disabled={form.isPending || settings.isPending}>
          Sign up
        </button>
      </form>
      <p>
        Already have an account? <Link to="/sign-in">Sign in</Link>
      </p>
    </main>
  );
}
