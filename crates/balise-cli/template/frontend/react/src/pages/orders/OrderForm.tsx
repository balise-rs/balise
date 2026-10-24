import { useState } from "react";
import type { FormEvent } from "react";
import { useNavigate } from "react-router";
import { orders, validate } from "@/balise";
import type { FieldError } from "@/balise";
import { useMutation } from "@/balise/react";

/** A new order: checked with the API's rules before it is sent, then by the API. */
export function OrderForm() {
  const navigate = useNavigate();
  const [quantity, setQuantity] = useState(1);
  const [price, setPrice] = useState("");
  const [contact, setContact] = useState("");
  const [note, setNote] = useState("");
  const [invalid, setInvalid] = useState<Record<string, FieldError>>({});
  const create = useMutation(orders.create, {
    onSuccess: (order) => navigate(`/orders/${order.id}`),
  });
  // The fields the API refused, or those the rules refused before sending.
  const errors = create.error?.fields ?? invalid;

  const submit = (event: FormEvent) => {
    event.preventDefault();
    const body = {
      quantity,
      unitPriceCents: Math.round(Number(price) * 100),
      contact,
      note: note === "" ? null : note,
    };
    const broken = validate("CreateOrder", body);
    setInvalid(broken);
    if (Object.keys(broken).length === 0) create.mutate({ body });
  };

  return (
    <main>
      <h1>New order</h1>
      <form onSubmit={submit}>
        <label>
          Quantity
          <input type="number" value={quantity} onChange={(e) => setQuantity(e.target.valueAsNumber)} />
        </label>
        {errors.quantity && <p className="error">{errors.quantity.message}</p>}
        <label>
          Unit price
          <input inputMode="decimal" value={price} onChange={(e) => setPrice(e.target.value)} />
        </label>
        {errors.unitPriceCents && <p className="error">{errors.unitPriceCents.message}</p>}
        <label>
          Contact email
          <input type="email" value={contact} onChange={(e) => setContact(e.target.value)} />
        </label>
        {errors.contact && <p className="error">{errors.contact.message}</p>}
        <label>
          Note
          <textarea value={note} onChange={(e) => setNote(e.target.value)} />
        </label>
        {errors.note && <p className="error">{errors.note.message}</p>}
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
