import { Link } from "react-router";

/** The lists of the resources, which `balise generate resource` adds to. */
const resources: { path: string; title: string }[] = [
{{#if example}}  // balise:orders
  { path: "/orders", title: "Orders" },
  // /balise:orders
{{/if}}  // balise:generate links
];

export function Home() {
  return (
    <main>
      <h1>{{name}}</h1>
      <ul>
        {resources.map((resource) => (
          <li key={resource.path}>
            <Link to={resource.path}>{resource.title}</Link>
          </li>
        ))}
      </ul>
    </main>
  );
}
