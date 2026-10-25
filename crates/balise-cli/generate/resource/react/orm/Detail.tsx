import { useState } from "react";
import { Link, useNavigate, useParams } from "react-router";
import { {{group}} } from "@/balise";
import type { {{Model}}Id, {{Model}}View } from "@/balise";
import { useMutation, useQuery } from "@/balise/react";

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
  const [name, setName] = useState({{model_camel}}.name);
  // Once it is done, the {{model_words}} is read again, here and in the list.
  const update = useMutation({{group}}.update);

  return (
    <form
      onSubmit={(event) => {
        event.preventDefault();
        update.mutate({ params: { id: {{model_camel}}.id }, body: { name } });
      }}
    >
      <label>
        Name
        <input value={name} onChange={(e) => setName(e.target.value)} />
      </label>
      {update.error && (
        <p className="error">{update.error.fields.name?.message ?? update.error.message}</p>
      )}
      <button type="submit" disabled={update.isPending}>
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
