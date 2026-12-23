import { StrictMode } from "react";
import { createRoot } from "react-dom/client";
import App from "./App";
import "./App.css";

// The menu of the browser can reload the page, which would lose what the user is typing.
window.addEventListener("contextmenu", (e) => {
  const inField = e.target instanceof Element && e.target.closest("input, textarea");
  if (!inField && !getSelection()?.toString()) e.preventDefault();
});

createRoot(document.getElementById("root")!).render(
  <StrictMode>
    <App />
  </StrictMode>,
);
