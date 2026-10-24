import { useState } from "react";
import { Link, useNavigate, useParams } from "react-router";
import { orders } from "@/balise";
import type { OrderId, OrderView } from "@/balise";
import { useMutation, useQuery } from "@/balise/react";
import { formatPrice } from "./OrderList";

/** One order: its quantity changed, or the order deleted. */
export function OrderDetail() {
  const id = useParams().id as OrderId;
  const { data: order, error, isPending } = useQuery(orders.get, { params: { id } });

  if (isPending) return <main>Loading…</main>;
  if (error) return <main className="error">{error.message}</main>;

  return (
    <main>
      <Link to="/orders">All orders</Link>
      <h1>Order of {order.contact}</h1>
      <p>
        {order.quantity} × {formatPrice(order.unitPriceCents)}, {order.status}
      </p>
      {order.note && <p>{order.note}</p>}
      <QuantityForm order={order} />
      <DeleteButton id={order.id} />
    </main>
  );
}

function QuantityForm({ order }: { order: OrderView }) {
  const [quantity, setQuantity] = useState(order.quantity);
  // Once it is done, the order is read again, here and in the list.
  const update = useMutation(orders.update);

  return (
    <form
      onSubmit={(event) => {
        event.preventDefault();
        update.mutate({ params: { id: order.id }, body: { quantity } });
      }}
    >
      <label>
        Quantity
        <input type="number" value={quantity} onChange={(e) => setQuantity(e.target.valueAsNumber)} />
      </label>
      {update.error && (
        <p className="error">{update.error.fields.quantity?.message ?? update.error.message}</p>
      )}
      <button type="submit" disabled={update.isPending}>
        Save
      </button>
    </form>
  );
}

function DeleteButton({ id }: { id: OrderId }) {
  const navigate = useNavigate();
  const remove = useMutation(orders.delete, { onSuccess: () => navigate("/orders") });

  return (
    <button onClick={() => remove.mutate({ params: { id } })} disabled={remove.isPending}>
      Delete
    </button>
  );
}
