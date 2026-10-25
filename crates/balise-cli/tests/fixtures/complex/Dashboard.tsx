import { useState } from "react";
import { search, stats } from "@/balise";
import { useQuery } from "@/balise/react";

/** What the orders add up to, and a search read as it is typed. */
export function Dashboard() {
  const summary = useQuery(stats.summary);
  const [q, setQ] = useState("");
  const hits = useQuery(search.find, { query: { q } }, { enabled: q !== "" });

  if (summary.isPending) return <main>Loading…</main>;
  if (summary.error) return <main className="error">{summary.error.message}</main>;

  return (
    <main>
      <p>
        {summary.data.orders} orders, {summary.data.pending} pending
      </p>
      <input value={q} onChange={(event) => setQ(event.target.value)} />
      <ul>
        {hits.data?.map((hit) => (
          <li key={hit.order}>{hit.label}</li>
        ))}
      </ul>
    </main>
  );
}

let last: AbortController | null = null;

/** Outside a component: each search aborts the one before. */
export async function suggest(q: string): Promise<string[]> {
  last?.abort();
  last = new AbortController();
  const res = await search.find({ query: { q } }, { signal: last.signal });
  return res.ok ? res.data.map((hit) => hit.label) : [];
}
