import { {{group}} } from "@/balise";
import { useQuery } from "@/balise/react";

/** The {{resource_words}}. */
export function {{Model}}List() {
  const { data, error, isPending } = useQuery({{group}}.list);

  if (isPending) return <main>Loading…</main>;
  if (error) return <main className="error">{error.message}</main>;

  return (
    <main>
      <h1>{{Title}}</h1>
      <ul>
        {data.map(({{model_camel}}, i) => (
          <li key={i}>{{{model_camel}}.name}</li>
        ))}
      </ul>
    </main>
  );
}
