import { useNavigate, useSearchParams } from "react-router";
import { auth } from "@/balise";
import { useForm } from "@/balise/react";

/** The page of the reset mail's link: the new password, then signed in, here only. */
export function ResetPassword() {
  const navigate = useNavigate();
  const token = useSearchParams()[0].get("token") ?? "";
  const form = useForm(auth.resetPassword, { values: { token }, onSuccess: () => navigate("/") });

  return (
    <main>
      <h1>Choose a new password</h1>
      <form onSubmit={form.submit}>
        <label>
          New password
          <input type="password" autoComplete="new-password" {...form.field("password")} />
        </label>
        {form.errors.password && <p className="error">{form.errors.password.message}</p>}
        {form.error && <p className="error">{form.error.message}</p>}
        <button type="submit" disabled={form.isPending}>
          Save
        </button>
      </form>
    </main>
  );
}
