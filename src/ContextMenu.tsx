import { useEffect, useLayoutEffect, useRef, useState } from "react";

export type MenuItem =
  | { label: string; shortcut?: string; onClick: () => void; disabled?: boolean; danger?: boolean }
  | "sep";

interface MenuState {
  x: number;
  y: number;
  items: MenuItem[];
}

let setter: ((m: MenuState | null) => void) | null = null;

export function showMenu(x: number, y: number, items: MenuItem[]) {
  setter?.({ x, y, items });
}

export function ContextMenuHost() {
  const [m, setM] = useState<MenuState | null>(null);
  const [pos, setPos] = useState({ x: 0, y: 0 });
  const [hi, setHi] = useState(-1);
  const ref = useRef<HTMLDivElement>(null);
  setter = (v) => {
    setHi(-1);
    setM(v);
  };

  useLayoutEffect(() => {
    if (!m || !ref.current) return;
    const r = ref.current.getBoundingClientRect();
    setPos({
      x: Math.min(m.x, window.innerWidth - r.width - 4),
      y: Math.min(m.y, window.innerHeight - r.height - 4),
    });
  }, [m]);

  useEffect(() => {
    if (!m) return;
    const close = () => setM(null);
    const key = (e: KeyboardEvent) => {
      const enabled = m.items.map((it, i) => (it !== "sep" && !it.disabled ? i : -1)).filter((i) => i >= 0);
      if (e.key === "Escape") close();
      else if (e.key === "ArrowDown" || e.key === "ArrowUp") {
        e.preventDefault();
        const cur = enabled.indexOf(hi);
        const n = e.key === "ArrowDown" ? (cur + 1) % enabled.length : (cur - 1 + enabled.length) % enabled.length;
        setHi(enabled[n]);
      } else if (e.key === "Enter" && hi >= 0) {
        e.preventDefault();
        const it = m.items[hi];
        close();
        if (it !== "sep") it.onClick();
      }
    };
    window.addEventListener("mousedown", close);
    window.addEventListener("blur", close);
    window.addEventListener("keydown", key, true);
    return () => {
      window.removeEventListener("mousedown", close);
      window.removeEventListener("blur", close);
      window.removeEventListener("keydown", key, true);
    };
  }, [m, hi]);

  if (!m) return null;
  return (
    <div
      ref={ref}
      className="ctx"
      style={{ left: pos.x, top: pos.y }}
      onMouseDown={(e) => e.stopPropagation()}
      onContextMenu={(e) => e.preventDefault()}
      role="menu"
    >
      {m.items.map((it, i) =>
        it === "sep" ? (
          <div key={i} className="ctx-sep" />
        ) : (
          <button
            key={i}
            role="menuitem"
            className={"ctx-item" + (it.danger ? " danger" : "") + (hi === i ? " hi" : "")}
            disabled={it.disabled}
            onMouseEnter={() => setHi(i)}
            onClick={() => {
              setM(null);
              it.onClick();
            }}
          >
            <span>{it.label}</span>
            {it.shortcut && <kbd>{it.shortcut}</kbd>}
          </button>
        ),
      )}
    </div>
  );
}
