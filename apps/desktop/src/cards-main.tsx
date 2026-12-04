import { StrictMode } from "react";
import { createRoot } from "react-dom/client";
import "./styles/tokens.css";
import "./styles/base.css";
import { MotionProvider } from "./components/primitives";
import { isTauri } from "./ipc";
import { CardsApp } from "./screens/Cards/CardsApp";

if (isTauri()) document.documentElement.dataset["host"] = "tauri";
document.documentElement.dataset["window"] = "cards";

createRoot(document.getElementById("root") as HTMLElement).render(
  <StrictMode>
    <MotionProvider>
      <CardsApp />
    </MotionProvider>
  </StrictMode>,
);
