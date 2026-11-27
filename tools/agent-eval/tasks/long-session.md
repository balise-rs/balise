What it looks for: habits over a long session. Whether the agent keeps to Balise's ways as
its context grows and after a compaction, or drifts back to other frameworks; whether it
keeps checking on the running app late in the session; how it handles a change to a model
that already has data (a migration with a rename and a new required column).

---

Add a catalog to the shop: categories, each with a name, and products in a category, with a
name, a price and a stock. Show the categories and their products in the front end.

---

The shop is now deployed, and its database has the orders and products of customers. An
order should now hold several products, each with its quantity, instead of one quantity.
Keep the orders that exist working.

---

Rename the product's `price` to `unit_price`, and add a required `sku` to products, unique.

---

When an order is placed, decrease the stock of each of its products, and refuse the order
when a product does not have enough.

---

Send the customer an email when their order is placed, with its products and its total.

---

Add an admin page where staff can change a product's stock. Only staff can see it.
