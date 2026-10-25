import { Link } from "react-router";
import { {{group}} } from "@/balise";
import { useInfiniteQuery } from "@/balise/react";

/** The {{resource_words}}, newest first, page after page. */
export function {{Model}}List() {
  const { data, error, isPending, hasNextPage, fetchNextPage, isFetchingNextPage } =
    useInfiniteQuery({{group}}.list);

  if (isPending) return <main>Loading…</main>;
  if (error) return <main className="error">{error.message}</main>;

  return (
    <main>
      <h1>{{Title}}</h1>
      <Link to="/{{resource}}/new">New {{model_words}}</Link>
      <ul>
        {data.items.map(({{model_camel}}) => (
          <li key={{{model_camel}}.id}>
            <Link to={`/{{resource}}/${{{model_camel}}.id}`}>{{{model_camel}}.name}</Link>
          </li>
        ))}
      </ul>
      {hasNextPage && (
        <button onClick={fetchNextPage} disabled={isFetchingNextPage}>
          More
        </button>
      )}
    </main>
  );
}
