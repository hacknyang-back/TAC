import { api } from "./api";

export interface Settings {
  theme: "dark" | "light";
  fontFamily: string;
  fontSize: number;
  lineHeight: number;
  scrollback: number;
  cursorBlink: boolean;
  copyOnSelect: boolean;
  rightClickPaste: boolean;
  confirmMultilinePaste: boolean;
  gpuRenderer: boolean;
  sidebarWidth: number;
  sidebarVisible: boolean;
  restoreWorkspace: boolean;
}

export const DEFAULT_FONT =
  "'Cascadia Mono', 'D2Coding', Consolas, 'Malgun Gothic', 'Noto Sans Mono CJK KR', 'DejaVu Sans Mono', monospace";

export const defaults: Settings = {
  theme: "dark",
  fontFamily: DEFAULT_FONT,
  fontSize: 14,
  lineHeight: 1.1,
  scrollback: 10000,
  cursorBlink: true,
  copyOnSelect: true,
  rightClickPaste: true,
  confirmMultilinePaste: true,
  gpuRenderer: true,
  sidebarWidth: 240,
  sidebarVisible: true,
  restoreWorkspace: true,
};

type Listener = (s: Settings) => void;
let current: Settings = { ...defaults };
const listeners = new Set<Listener>();
let saveTimer: number | undefined;

export async function loadSettings(): Promise<Settings> {
  try {
    const raw = await api.settingsGet("ui");
    if (raw) current = { ...defaults, ...JSON.parse(raw) };
  } catch {
    /* first run */
  }
  return current;
}

export function getSettings(): Settings {
  return current;
}

export function updateSettings(patch: Partial<Settings>) {
  current = { ...current, ...patch };
  listeners.forEach((l) => l(current));
  window.clearTimeout(saveTimer);
  saveTimer = window.setTimeout(() => {
    api.settingsSet("ui", JSON.stringify(current)).catch(() => {});
  }, 300);
}

export function onSettings(l: Listener): () => void {
  listeners.add(l);
  return () => listeners.delete(l);
}

export const terminalThemes = {
  dark: {
    background: "#0a141f",
    foreground: "#d5e1ec",
    cursor: "#22d3ee",
    cursorAccent: "#0a141f",
    selectionBackground: "#22d3ee55",
    black: "#1b2836",
    red: "#f87171",
    green: "#4ade80",
    yellow: "#facc15",
    blue: "#60a5fa",
    magenta: "#c084fc",
    cyan: "#22d3ee",
    white: "#d5e1ec",
    brightBlack: "#5b6f84",
    brightRed: "#fca5a5",
    brightGreen: "#86efac",
    brightYellow: "#fde68a",
    brightBlue: "#93c5fd",
    brightMagenta: "#d8b4fe",
    brightCyan: "#67e8f9",
    brightWhite: "#f8fafc",
  },
  light: {
    background: "#fbfcfd",
    foreground: "#1f2a37",
    cursor: "#0891b2",
    cursorAccent: "#fbfcfd",
    selectionBackground: "#0891b240",
    black: "#1f2a37",
    red: "#dc2626",
    green: "#15803d",
    yellow: "#a16207",
    blue: "#1d4ed8",
    magenta: "#9333ea",
    cyan: "#0e7490",
    white: "#cbd5e1",
    brightBlack: "#64748b",
    brightRed: "#ef4444",
    brightGreen: "#16a34a",
    brightYellow: "#ca8a04",
    brightBlue: "#2563eb",
    brightMagenta: "#a855f7",
    brightCyan: "#0891b2",
    brightWhite: "#f1f5f9",
  },
};
