import { useNavigate } from "react-router";
import { orders } from "@/balise";
import { useForm } from "@/balise/react";

/** A new order: checked with the API's rules before it is sent, then by the API. */
export function OrderForm() {
  const navigate = useNavigate();
  const form = useForm(orders.create, {
    values: { quantity: 1 },
    onSuccess: (order) => navigate(`/orders/${order.id}`),
  });

  return (
    <main>
      <h1>New order</h1>
      <form noValidate onSubmit={form.submit}>
        <label>
          Quantity
          <input type="number" {...form.field("quantity")} />
        </label>
        {form.errors.quantity && <p className="error">{form.errors.quantity.message}</p>}
        <label>
          Unit price, in cents
          <input type="number" {...form.field("unitPriceCents")} />
        </label>
        {form.errors.unitPriceCents && <p className="error">{form.errors.unitPriceCents.message}</p>}
        <label>
          Contact email
          <input type="email" {...form.field("contact")} />
        </label>
        {form.errors.contact && <p className="error">{form.errors.contact.message}</p>}
        <label>
          Note
          <textarea {...form.field("note")} />
        </label>
        {form.errors.note && <p className="error">{form.errors.note.message}</p>}
        {form.error && <p className="error">{form.error.message}</p>}
        <button type="submit" disabled={form.isPending}>
          Create
        </button>
      </form>
    </main>
  );
}
