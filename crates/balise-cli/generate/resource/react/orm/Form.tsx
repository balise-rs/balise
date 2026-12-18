import { useNavigate } from "react-router";
import { {{group}} } from "@/balise";
import { useForm } from "@/balise/react";

/** A new {{model_words}}: checked with the API's rules before it is sent, then by the API. */
export function {{Model}}Form() {
  const navigate = useNavigate();
  const form = useForm({{group}}.create, {
    onSuccess: ({{model_camel}}) => navigate(`/{{resource}}/${{{model_camel}}.id}`),
  });

  return (
    <main>
      <h1>New {{model_words}}</h1>
      <form noValidate onSubmit={form.submit}>
        <label>
          Name
          <input {...form.field("name")} />
        </label>
        {form.errors.name && <p className="error">{form.errors.name.message}</p>}
        {form.error && <p className="error">{form.error.message}</p>}
        <button type="submit" disabled={form.isPending}>
          Create
        </button>
      </form>
    </main>
  );
}
