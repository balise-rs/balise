{{#if example}}import { Link } from "react-router";

{{/if}}export function Home() {
  return (
    <main>
      <h1>{{name}}</h1>
{{#if example}}      <ul>
        {/* balise:orders */}
        <li>
          <Link to="/orders">Orders</Link>
        </li>
        {/* /balise:orders */}
      </ul>
{{/if}}    </main>
  );
}
