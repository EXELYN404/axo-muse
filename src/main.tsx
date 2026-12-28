import "@fontsource/dm-sans/400.css";
import "@fontsource/dm-sans/500.css";
import "@fontsource/dm-sans/600.css";
import { StrictMode } from "react";
import { createRoot } from "react-dom/client";
import App from "./App";
import { CallPreview, isCallPreview } from "./CallPreview";
import { applyTheme, readSettings } from "./lib/settings";
import "./motion.css";
import "./companion-avatar.css";
import "./styles/tokens.css";
import "./styles/base.css";
import "./styles/call.css";
import "./styles/chat.css";
import "./styles/drawer.css";
import "./styles/pages.css";
import "./styles/settings.css";

applyTheme(readSettings().theme);

// The iOS keyboard shrinks the visual viewport without resizing the layout
// viewport, so size the shell to the visible area.
const viewport = window.visualViewport;
const syncViewport = () => {
  if (viewport && viewport.scale === 1) {
    document.documentElement.style.setProperty("--app-height", `${viewport.height}px`);
  }
};
viewport?.addEventListener("resize", syncViewport);
syncViewport();

const preview = isCallPreview();

createRoot(document.getElementById("root")!).render(
  <StrictMode>{preview ? <CallPreview /> : <App />}</StrictMode>,
);
