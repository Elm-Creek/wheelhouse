import { StrictMode } from "react";
import { createRoot } from "react-dom/client";
import { App } from "./App";
import "../../shared/theme.css";
import "./control.css";
import "./tasks.css";

// Before the first paint, so the page does not flash the other colours.
const saved = localStorage.getItem("wh-theme");
if (saved === "dark" || saved === "light") document.documentElement.dataset.theme = saved;

createRoot(document.getElementById("root")!).render(
  <StrictMode>
    <App />
  </StrictMode>,
);
