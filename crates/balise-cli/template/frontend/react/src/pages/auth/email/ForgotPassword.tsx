import { useState } from "react";
import { auth } from "@/balise";
import { useForm } from "@/balise/react";

/** The same answer whether the email has an account or not: only an account gets a mail. */
export function ForgotPassword() {
  const [sent, setSent] = useState(false);
  const form = useForm(auth.requestPasswordReset, { onSuccess: () => setSent(true) });

  if (sent) {
    return (
      <main>
        <h1>Check your mail</h1>
        <p>If {form.values.email} has an account, we sent it a link to choose a new password.</p>
      </main>
    );
  }
  return (
    <main>
      <h1>Forgot your password?</h1>
      <form noValidate onSubmit={form.submit}>
        <label>
          Email
          <input type="email" autoComplete="email" {...form.field("email")} />
        </label>
        {form.errors.email && <p className="error">{form.errors.email.message}</p>}
        {form.error && <p className="error">{form.error.message}</p>}
        <button type="submit" disabled={form.isPending}>
          Send me a link
        </button>
      </form>
    </main>
  );
}
