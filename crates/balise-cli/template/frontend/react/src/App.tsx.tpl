import { BrowserRouter, Route, Routes } from "react-router";
{{#if auth}}import { Account } from "./pages/auth/Account";
{{/if}}{{#if email}}import { ConfirmEmail } from "./pages/auth/ConfirmEmail";
import { ForgotPassword } from "./pages/auth/ForgotPassword";
import { ResetPassword } from "./pages/auth/ResetPassword";
{{/if}}{{#if auth}}import { SignIn } from "./pages/auth/SignIn";
import { SignUp } from "./pages/auth/SignUp";
{{/if}}import { Home } from "./pages/Home";
{{#if example}}// balise:orders
{{/if}}{{#if owned_orders}}import { RequireUser } from "./pages/auth/RequireUser";
{{/if}}{{#if example}}import { OrderDetail } from "./pages/orders/OrderDetail";
import { OrderForm } from "./pages/orders/OrderForm";
import { OrderList } from "./pages/orders/OrderList";
// /balise:orders
{{/if}}// balise:generate imports

export function App() {
  return (
    <BrowserRouter>
{{#if auth}}      <Account />
{{/if}}      <Routes>
        <Route path="/" element={<Home />} />
{{#if auth}}        <Route path="/sign-in" element={<SignIn />} />
        <Route path="/sign-up" element={<SignUp />} />
{{/if}}{{#if email}}        {/* The pages of the links of mails: `user.link(db, purpose)` leads to them. */}
        <Route path="/confirm-email" element={<ConfirmEmail />} />
        <Route path="/forgot-password" element={<ForgotPassword />} />
        <Route path="/reset-password" element={<ResetPassword />} />
{{/if}}{{#if example}}        {/* balise:orders */}
{{/if}}{{#if owned_orders}}        {/* Each user's orders: for signed-in users. */}
        <Route path="/orders" element={<RequireUser><OrderList /></RequireUser>} />
        <Route path="/orders/new" element={<RequireUser><OrderForm /></RequireUser>} />
        <Route path="/orders/:id" element={<RequireUser><OrderDetail /></RequireUser>} />
{{/if}}{{#if public_orders}}        <Route path="/orders" element={<OrderList />} />
        <Route path="/orders/new" element={<OrderForm />} />
        <Route path="/orders/:id" element={<OrderDetail />} />
{{/if}}{{#if example}}        {/* /balise:orders */}
{{/if}}        {/* balise:generate routes */}
      </Routes>
    </BrowserRouter>
  );
}
