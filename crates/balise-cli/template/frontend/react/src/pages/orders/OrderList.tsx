import { Link } from "react-router";
import { orders } from "@/balise";
import { useInfiniteQuery } from "@/balise/react";

/** The orders, newest first, page after page. */
export function OrderList() {
  const { data, error, isPending, hasNextPage, fetchNextPage, isFetchingNextPage } =
    useInfiniteQuery(orders.list);

  if (isPending) return <main>Loading…</main>;
  if (error) return <main className="error">{error.message}</main>;

  return (
    <main>
      <h1>Orders</h1>
      <Link to="/orders/new">New order</Link>
      <ul>
        {data.items.map((order) => (
          <li key={order.id}>
            <Link to={`/orders/${order.id}`}>
              {order.quantity} × {formatPrice(order.unitPriceCents)}, {order.contact}
            </Link>{" "}
            ({order.status})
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

export function formatPrice(cents: number): string {
  return (cents / 100).toLocaleString(undefined, { style: "currency", currency: "EUR" });
}
