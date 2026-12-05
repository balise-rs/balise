import { useParams } from "react-router";
import { shops } from "@/balise";
import type { ShopId } from "@/balise";
import { useForm } from "@/balise/react";
import type { FieldPath } from "@/balise/react";

/** A type that holds itself: its paths stop, they do not make TypeScript give up. */
interface Category {
  name: string;
  children: Category[];
}
export const deepest: FieldPath<Category> = "children.0.children.1.name";

/** The lines of a restock: a list of inputs, each reached by its index. */
export function Restock() {
  const shopId = useParams().id as ShopId;
  const form = useForm(shops.restock, { params: { shopId }, values: { lines: [{ product: "", quantity: 1 }] } });
  const lines = form.values.lines ?? [];

  return (
    <form onSubmit={form.submit}>
      {lines.map((_, index) => (
        <div key={index}>
          <input {...form.field(`lines.${index}.product`)} />
          {form.errors[`lines.${index}.product`] && <p>{form.errors[`lines.${index}.product`]?.message}</p>}
          <input type="number" {...form.field(`lines.${index}.quantity`)} />
          <button type="button" onClick={() => form.setValue("lines", lines.filter((_, i) => i !== index))}>
            Remove
          </button>
        </div>
      ))}
      {form.errors["lines.0.quantity"]?.message}
      <button type="button" onClick={() => form.setValue(`lines.${lines.length}`, { product: "", quantity: 1 })}>
        Add
      </button>
      <button disabled={form.isPending}>Send</button>
    </form>
  );
}
