import { StrictMode } from "react";
import { createRoot } from "react-dom/client";
import "./styles/tokens.css";
import "./styles/base.css";
import { MotionProvider } from "./components/primitives";
import { isTauri } from "./ipc";
import { HudApp } from "./screens/Hud/HudApp";

if (isTauri()) document.documentElement.dataset["host"] = "tauri";
document.documentElement.dataset["window"] = "hud";

createRoot(document.getElementById("root") as HTMLElement).render(
  <StrictMode>
    <MotionProvider>
      <HudApp />
    </MotionProvider>
  </StrictMode>,
);
