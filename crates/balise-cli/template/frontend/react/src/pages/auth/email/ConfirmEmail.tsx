import { useSearchParams } from "react-router";
import { auth } from "@/balise";
import { useForm, useQuery } from "@/balise/react";
import { reloadAt } from "./useCurrentUser";

/**
 * The page of the confirmation mail's link. It waits for a click: a mail scanner that opens
 * the link confirms nothing. The password is chosen here unless sign-up took it.
 */
export function ConfirmEmail() {
  const token = useSearchParams()[0].get("token") ?? "";
  const settings = useQuery(auth.settings);
  const form = useForm(auth.confirm, { values: { token }, onSuccess: () => reloadAt("/") });

  return (
    <main>
      <h1>Confirm your email</h1>
      <form noValidate onSubmit={form.submit}>
        {settings.data?.passwordAtSignUp === false && (
          <label>
            Choose a password
            <input type="password" autoComplete="new-password" {...form.field("password")} />
          </label>
        )}
        {form.errors.password && <p className="error">{form.errors.password.message}</p>}
        {form.error && <p className="error">{form.error.message}</p>}
        <button type="submit" disabled={form.isPending || settings.isPending}>
          Confirm
        </button>
      </form>
    </main>
  );
}
