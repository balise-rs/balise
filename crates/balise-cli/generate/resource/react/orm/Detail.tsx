import { Link, useNavigate, useParams } from "react-router";
import { {{group}} } from "@/balise";
import type { {{Model}}Id, {{Model}}View } from "@/balise";
import { useForm, useMutation, useQuery } from "@/balise/react";

/** One {{model_words}}: its name changed, or the {{model_words}} deleted. */
export function {{Model}}Detail() {
  const id = useParams().id as {{Model}}Id;
  const { data: {{model_camel}}, error, isPending } = useQuery({{group}}.get, { params: { id } });

  if (isPending) return <main>Loading…</main>;
  if (error) return <main className="error">{error.message}</main>;

  return (
    <main>
      <Link to="/{{resource}}">All {{resource_words}}</Link>
      <h1>{{{model_camel}}.name}</h1>
      <NameForm {{model_camel}}={{{model_camel}}} />
      <DeleteButton id={{{model_camel}}.id} />
    </main>
  );
}

function NameForm({ {{model_camel}} }: { {{model_camel}}: {{Model}}View }) {
  // Once it is saved, the {{model_words}} is read again, here and in the list.
  const form = useForm({{group}}.update, {
    params: { id: {{model_camel}}.id },
    values: { name: {{model_camel}}.name },
  });

  return (
    <form noValidate onSubmit={form.submit}>
      <label>
        Name
        <input {...form.field("name")} />
      </label>
      {form.errors.name && <p className="error">{form.errors.name.message}</p>}
      {form.error && <p className="error">{form.error.message}</p>}
      <button type="submit" disabled={form.isPending}>
        Save
      </button>
    </form>
  );
}

function DeleteButton({ id }: { id: {{Model}}Id }) {
  const navigate = useNavigate();
  const remove = useMutation({{group}}.delete, { onSuccess: () => navigate("/{{resource}}") });

  return (
    <button onClick={() => remove.mutate({ params: { id } })} disabled={remove.isPending}>
      Delete
    </button>
  );
}
