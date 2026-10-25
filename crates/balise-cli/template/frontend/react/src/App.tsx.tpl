import { BrowserRouter, Route, Routes } from "react-router";
import { Home } from "./pages/Home";
{{#if example}}// balise:orders
import { OrderDetail } from "./pages/orders/OrderDetail";
import { OrderForm } from "./pages/orders/OrderForm";
import { OrderList } from "./pages/orders/OrderList";
// /balise:orders
{{/if}}// balise:generate imports

export function App() {
  return (
    <BrowserRouter>
      <Routes>
        <Route path="/" element={<Home />} />
{{#if example}}        {/* balise:orders */}
        <Route path="/orders" element={<OrderList />} />
        <Route path="/orders/new" element={<OrderForm />} />
        <Route path="/orders/:id" element={<OrderDetail />} />
        {/* /balise:orders */}
{{/if}}        {/* balise:generate routes */}
      </Routes>
    </BrowserRouter>
  );
}
