import { StrictMode } from "react";
import { createRoot } from "react-dom/client";
import { BaliseProvider } from "@/balise/react";
import { App } from "./App";
import "./styles.css";

createRoot(document.getElementById("root")!).render(
  <StrictMode>
    <BaliseProvider>
      <App />
    </BaliseProvider>
  </StrictMode>,
);
