import { useState } from "react";
import type { FormEvent } from "react";
import { useNavigate } from "react-router";
import { {{group}}, validate } from "@/balise";
import type { FieldError } from "@/balise";
import { useMutation } from "@/balise/react";

/** A new {{model_words}}: checked with the API's rules before it is sent, then by the API. */
export function {{Model}}Form() {
  const navigate = useNavigate();
  const [name, setName] = useState("");
  const [invalid, setInvalid] = useState<Record<string, FieldError>>({});
  const create = useMutation({{group}}.create, {
    onSuccess: ({{model_camel}}) => navigate(`/{{resource}}/${{{model_camel}}.id}`),
  });
  // The fields the API refused, or those the rules refused before sending.
  const errors = create.error?.fields ?? invalid;

  const submit = (event: FormEvent) => {
    event.preventDefault();
    const body = { name };
    const broken = validate("Create{{Model}}", body);
    setInvalid(broken);
    if (Object.keys(broken).length === 0) create.mutate({ body });
  };

  return (
    <main>
      <h1>New {{model_words}}</h1>
      <form onSubmit={submit}>
        <label>
          Name
          <input value={name} onChange={(e) => setName(e.target.value)} />
        </label>
        {errors.name && <p className="error">{errors.name.message}</p>}
        {create.error && Object.keys(create.error.fields).length === 0 && (
          <p className="error">{create.error.message}</p>
        )}
        <button type="submit" disabled={create.isPending}>
          Create
        </button>
      </form>
    </main>
  );
}
