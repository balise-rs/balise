import { useParams } from "react-router";
import { shops } from "@/balise";
import type { ShopId } from "@/balise";
import { useChannel, useInfiniteQuery } from "@/balise/react";

/** The orders of one shop, page after page, read again as new ones are made. */
export function ShopOrders() {
  const shopId = useParams().id as ShopId;
  const { data, error, isPending, hasNextPage, fetchNextPage } = useInfiniteQuery(shops.orders, {
    params: { shopId },
  });
  const live = useChannel(shops.liveOrders, { params: { shopId } });

  if (isPending) return <main>Loading…</main>;
  if (error) return <main className="error">{error.message}</main>;

  return (
    <main>
      {live.status === "closed" && <p>Reconnecting…</p>}
      <ul>
        {data.items.map((order) => (
          <li key={order.id}>{order.quantity}</li>
        ))}
      </ul>
      {hasNextPage && <button onClick={fetchNextPage}>More</button>}
    </main>
  );
}
