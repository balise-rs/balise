import { Link, useNavigate, useParams } from "react-router";
import { orders } from "@/balise";
import type { OrderId, OrderView } from "@/balise";
import { useForm, useMutation, useQuery } from "@/balise/react";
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
  // Once it is saved, the order is read again, here and in the list. If someone saved it
  // first, `form.conflict` holds the order as it is now; what was typed stays in the form.
  const form = useForm(orders.update, {
    params: { id: order.id },
    values: { quantity: order.quantity, updatedAt: order.updatedAt },
    read: orders.get,
  });

  return (
    <form noValidate onSubmit={form.submit}>
      <label>
        Quantity
        <input type="number" {...form.field("quantity")} />
      </label>
      {form.errors.quantity && <p className="error">{form.errors.quantity.message}</p>}
      {form.error && <p className="error">{form.error.message}</p>}
      {form.conflict && (
        <div className="error">
          <p>
            Someone else changed this order: it is now {form.conflict.current.quantity} ×{" "}
            {formatPrice(form.conflict.current.unitPriceCents)}. You typed a quantity of{" "}
            {form.conflict.mine.quantity}.
          </p>
          <button type="button" onClick={form.keepMine}>
            Keep mine
          </button>
          <button type="button" onClick={form.takeCurrent}>
            Use the current order
          </button>
        </div>
      )}
      <button type="submit" disabled={form.isPending}>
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
