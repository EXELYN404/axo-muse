import type { ExecutionMode, RoutingStrategy } from "../../shared/types";

export type Settings = {
  theme: "dark" | "light";
  execution: ExecutionMode;
  strategy: RoutingStrategy;
  engine: "zero-setup" | "full";
  historyOpenHint: boolean;
};

const KEY = "axo.settings.v1";

export const defaultSettings: Settings = {
  theme: "dark",
  execution: "normal",
  strategy: "balanced",
  engine: "zero-setup",
  historyOpenHint: true,
};

export function readSettings(): Settings {
  try {
    const raw = localStorage.getItem(KEY);
    if (!raw) return { ...defaultSettings };
    const parsed = JSON.parse(raw) as Partial<Settings>;
    return {
      ...defaultSettings,
      ...parsed,
      theme: parsed.theme === "light" ? "light" : "dark",
      execution:
        parsed.execution === "manual" || parsed.execution === "auto"
          ? parsed.execution
          : "normal",
      engine: parsed.engine === "full" ? "full" : "zero-setup",
      strategy:
        parsed.strategy === "smartest" ||
        parsed.strategy === "fastest" ||
        parsed.strategy === "reliable"
          ? parsed.strategy
          : "balanced",
    };
  } catch {
    return { ...defaultSettings };
  }
}

export function writeSettings(settings: Settings) {
  try {
    localStorage.setItem(KEY, JSON.stringify(settings));
  } catch {
    /* storage can be unavailable in private windows; defaults still apply */
  }
}

export function applyTheme(theme: Settings["theme"]) {
  document.documentElement.dataset.theme = theme;
  const meta = document.querySelector('meta[name="theme-color"]');
  meta?.setAttribute("content", theme === "dark" ? "#09090B" : "#F6F5F0");
}
