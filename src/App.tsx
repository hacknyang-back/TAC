import { useCallback, useEffect, useLayoutEffect, useRef, useState } from "react";
import { api, errMsg, parseQuick, sessionTarget, uid, type AppInfo, type SessionInfo, type Target } from "./api";
import { ContextMenuHost, showMenu, type MenuItem } from "./ContextMenu";
import { DialogHost, ToastHost } from "./Dialogs";
import { Icon } from "./icons";
import { ImportDialog } from "./ImportDialog";
import { SessionDialog } from "./SessionDialog";
import { SettingsDialog } from "./SettingsDialog";
import { getSettings, loadSettings, onSettings, updateSettings, type Settings } from "./settings";
import { SftpView } from "./SftpView";
import { Sidebar } from "./Sidebar";
import { getPane, PaneController, registerPane, removePane } from "./terminal";
import { toast, ui } from "./ui";

// ---------------------------------------------------------------- workspace model

type LayoutNode =
  | { kind: "pane"; paneId: string }
  | { kind: "split"; id: string; dir: "row" | "col"; ratio: number; a: LayoutNode; b: LayoutNode };

interface TermTab {
  id: string;
  kind: "term";
  custom?: string;
  root: LayoutNode;
  activePane: string;
}
interface SftpTab {
  id: string;
  kind: "sftp";
  title: string;
  target: Target;
  startPath: string | null;
}
type Tab = TermTab | SftpTab;

type SavedNode = { kind: "pane"; target: Target } | { kind: "split"; dir: "row" | "col"; ratio: number; a: SavedNode; b: SavedNode };

function paneIds(n: LayoutNode): string[] {
  return n.kind === "pane" ? [n.paneId] : [...paneIds(n.a), ...paneIds(n.b)];
}
function replacePane(n: LayoutNode, paneId: string, fn: (p: LayoutNode) => LayoutNode | null): LayoutNode | null {
  if (n.kind === "pane") return n.paneId === paneId ? fn(n) : n;
  const a = replacePane(n.a, paneId, fn);
  const b = replacePane(n.b, paneId, fn);
  if (a && b) return a === n.a && b === n.b ? n : { ...n, a, b };
  return a ?? b;
}
function setRatio(n: LayoutNode, id: string, ratio: number): LayoutNode {
  if (n.kind === "pane") return n;
  if (n.id === id) return { ...n, ratio };
  return { ...n, a: setRatio(n.a, id, ratio), b: setRatio(n.b, id, ratio) };
}
function saveNode(n: LayoutNode): SavedNode | null {
  if (n.kind === "pane") {
    const p = getPane(n.paneId);
    return p ? { kind: "pane", target: p.target } : null;
  }
  const a = saveNode(n.a);
  const b = saveNode(n.b);
  if (a && b) return { kind: "split", dir: n.dir, ratio: n.ratio, a, b };
  return a ?? b;
}

// ---------------------------------------------------------------- app

export function App() {
  const [info, setInfo] = useState<AppInfo | null>(null);
  const [settings, setSettings] = useState<Settings>(getSettings());
  const [sessions, setSessions] = useState<SessionInfo[]>([]);
  const [groups, setGroups] = useState<string[]>([]);
  const [tabs, setTabs] = useState<Tab[]>([]);
  const [activeId, setActiveId] = useState<string | null>(null);
  const [, setTick] = useState(0);
  const [sessionDlg, setSessionDlg] = useState<{ initial?: SessionInfo | null; group?: string } | null>(null);
  const [settingsOpen, setSettingsOpen] = useState(false);
  const [importOpen, setImportOpen] = useState(false);
  const [searchOpen, setSearchOpen] = useState(false);
  const [quick, setQuick] = useState("");
  const [dragTab, setDragTab] = useState<string | null>(null);
  const quickRef = useRef<HTMLInputElement>(null);
  const ready = useRef(false);

  const tabsRef = useRef(tabs);
  tabsRef.current = tabs;
  const activeRef = useRef(activeId);
  activeRef.current = activeId;
  const sessionsRef = useRef(sessions);
  sessionsRef.current = sessions;

  const activeTab = tabs.find((t) => t.id === activeId) ?? null;
  const activePane = activeTab?.kind === "term" ? getPane(activeTab.activePane) ?? null : null;

  const reload = useCallback(async () => {
    try {
      const r = await api.sessionsList();
      setSessions(r.sessions);
      setGroups(r.groups);
      return r.sessions;
    } catch (e) {
      toast(errMsg(e), "error");
      return [];
    }
  }, []);

  // ---------------------------------------------------------------- pane / tab actions

  const actions = useRef({
    shortcut: (_e: KeyboardEvent): boolean => false,
    paneMenu: (_x: number, _y: number, _p: PaneController) => {},
    paneFocus: (_p: PaneController) => {},
  });

  const newPane = useCallback((target: Target): PaneController => {
    const p = new PaneController(uid("pane"), target, {
      onShortcut: (e) => actions.current.shortcut(e),
      onContextMenu: (x, y, pane) => actions.current.paneMenu(x, y, pane),
      onFocus: (pane) => actions.current.paneFocus(pane),
      onChange: () => setTick((t) => t + 1),
    });
    registerPane(p);
    return p;
  }, []);

  const openTerminal = useCallback(
    (target: Target, autoConnect = true) => {
      const p = newPane(target);
      const tab: TermTab = { id: uid("tab"), kind: "term", root: { kind: "pane", paneId: p.id }, activePane: p.id };
      setTabs((ts) => [...ts, tab]);
      setActiveId(tab.id);
      setSearchOpen(false);
      requestAnimationFrame(() => {
        if (autoConnect) p.connect();
        else p.idleHint();
        p.focus();
      });
      return tab;
    },
    [newPane],
  );

  const openSftp = useCallback((target: Target, startPath: string | null) => {
    const tab: SftpTab = { id: uid("tab"), kind: "sftp", title: `SFTP ${target.label}`, target, startPath };
    setTabs((ts) => [...ts, tab]);
    setActiveId(tab.id);
  }, []);

  const closeTab = useCallback((id: string) => {
    const ts = tabsRef.current;
    const idx = ts.findIndex((t) => t.id === id);
    if (idx < 0) return;
    const t = ts[idx];
    if (t.kind === "term") paneIds(t.root).forEach(removePane);
    const rest = ts.filter((x) => x.id !== id);
    setTabs(rest);
    if (activeRef.current === id) {
      const next = rest[Math.min(idx, rest.length - 1)];
      setActiveId(next?.id ?? null);
      if (next?.kind === "term") requestAnimationFrame(() => getPane(next.activePane)?.focus());
    }
  }, []);

  const closePane = useCallback(
    (paneId: string) => {
      const tab = tabsRef.current.find((t) => t.kind === "term" && paneIds(t.root).includes(paneId)) as TermTab | undefined;
      if (!tab) return;
      const root = replacePane(tab.root, paneId, () => null);
      if (!root) return closeTab(tab.id);
      removePane(paneId);
      const nextActive = tab.activePane === paneId ? paneIds(root)[0] : tab.activePane;
      setTabs((ts) => ts.map((t) => (t.id === tab.id ? { ...tab, root, activePane: nextActive } : t)));
      requestAnimationFrame(() => getPane(nextActive)?.focus());
    },
    [closeTab],
  );

  const duplicate = useCallback(
    (pane?: PaneController | null) => {
      const tab = tabsRef.current.find((t) => t.id === activeRef.current);
      const src = pane ?? (tab?.kind === "term" ? getPane(tab.activePane) : null);
      if (src) openTerminal({ ...src.target });
      else if (tab?.kind === "sftp") openTerminal({ ...tab.target });
    },
    [openTerminal],
  );

  const split = useCallback(
    (dir: "row" | "col", pane?: PaneController | null) => {
      const tab = tabsRef.current.find((t) => t.id === activeRef.current);
      if (tab?.kind !== "term") return;
      const src = pane ?? getPane(tab.activePane);
      if (!src) return;
      const p = newPane({ ...src.target });
      const root = replacePane(tab.root, src.id, (old) => ({
        kind: "split",
        id: uid("split"),
        dir,
        ratio: 0.5,
        a: old,
        b: { kind: "pane", paneId: p.id },
      }))!;
      setTabs((ts) => ts.map((t) => (t.id === tab.id ? { ...tab, root, activePane: p.id } : t)));
      requestAnimationFrame(() => {
        p.connect();
        p.focus();
      });
    },
    [newPane],
  );

  const sftpForActive = useCallback(
    (pane?: PaneController | null) => {
      const tab = tabsRef.current.find((t) => t.id === activeRef.current);
      const src = pane ?? (tab?.kind === "term" ? getPane(tab.activePane) : null);
      if (src) openSftp({ ...src.target }, src.status === "connected" ? src.cwd : null);
      else toast("SFTP를 열 터미널 탭을 먼저 선택하세요");
    },
    [openSftp],
  );

  const selectTab = useCallback((id: string) => {
    setActiveId(id);
    setSearchOpen(false);
    const t = tabsRef.current.find((x) => x.id === id);
    if (t?.kind === "term")
      requestAnimationFrame(() => {
        paneIds(t.root).forEach((pid) => getPane(pid)?.refit());
        getPane(t.activePane)?.focus();
      });
  }, []);

  const cycleTab = useCallback(
    (delta: number) => {
      const ts = tabsRef.current;
      if (ts.length < 2) return;
      const i = ts.findIndex((t) => t.id === activeRef.current);
      selectTab(ts[(i + delta + ts.length) % ts.length].id);
    },
    [selectTab],
  );

  const renameTab = useCallback(async (tab: Tab) => {
    const cur = tab.kind === "term" ? tab.custom ?? getPane(tab.activePane)?.label ?? "" : tab.title;
    const n = await ui.askText("탭 이름 바꾸기", "탭 이름", cur, "변경");
    if (n === null) return;
    setTabs((ts) =>
      ts.map((t) => (t.id !== tab.id ? t : t.kind === "term" ? { ...t, custom: n.trim() || undefined } : { ...t, title: n.trim() || t.title })),
    );
  }, []);

  const connectQuick = useCallback(
    (text: string) => {
      const q = parseQuick(text);
      if (!q) return toast("형식: user@host 또는 user@host:port", "error");
      openTerminal({ host: q.host, port: q.port, username: q.username, auth: "auto", label: `${q.username ? q.username + "@" : ""}${q.host}` });
      setQuick("");
    },
    [openTerminal],
  );

  // ---------------------------------------------------------------- shortcuts (shared by terminal + window)

  const handleShortcut = useCallback(
    (e: KeyboardEvent): boolean => {
      const cs = e.ctrlKey && e.shiftKey && !e.altKey;
      if (e.ctrlKey && !e.altKey && e.code === "Tab") {
        cycleTab(e.shiftKey ? -1 : 1);
        return true;
      }
      if (e.altKey && !e.ctrlKey && !e.shiftKey && /^Digit[1-9]$/.test(e.code)) {
        const t = tabsRef.current[Number(e.code.slice(5)) - 1];
        if (t) selectTab(t.id);
        return true;
      }
      if (!cs) return false;
      switch (e.code) {
        case "KeyD":
          duplicate();
          return true;
        case "KeyF":
          setSearchOpen(true);
          return true;
        case "KeyW":
          if (activeRef.current) closeTab(activeRef.current);
          return true;
        case "KeyE":
          split("row");
          return true;
        case "KeyO":
          split("col");
          return true;
        case "KeyB":
          updateSettings({ sidebarVisible: !getSettings().sidebarVisible });
          return true;
        case "KeyN":
          setSessionDlg({});
          return true;
        case "KeyL":
          quickRef.current?.focus();
          return true;
        case "KeyS":
          sftpForActive();
          return true;
        case "KeyR": {
          const t = tabsRef.current.find((x) => x.id === activeRef.current);
          const p = t?.kind === "term" ? getPane(t.activePane) : null;
          if (p) p.disconnect().then(() => p.connect());
          return true;
        }
      }
      return false;
    },
    [cycleTab, selectTab, duplicate, closeTab, split, sftpForActive],
  );

  const paneMenu = useCallback(
    (x: number, y: number, p: PaneController) => {
      const tab = tabsRef.current.find((t) => t.kind === "term" && paneIds(t.root).includes(p.id)) as TermTab | undefined;
      const multi = tab ? paneIds(tab.root).length > 1 : false;
      const items: MenuItem[] = [
        { label: "복사", shortcut: "Ctrl+Shift+C", disabled: !p.term.hasSelection(), onClick: () => p.copySelection() },
        { label: "붙여넣기", shortcut: "Ctrl+Shift+V", onClick: () => p.pasteFromClipboard() },
        { label: "모두 선택", onClick: () => p.term.selectAll() },
        { label: "찾기", shortcut: "Ctrl+Shift+F", onClick: () => setSearchOpen(true) },
        "sep",
        { label: "세션 복제 (새 탭)", shortcut: "Ctrl+Shift+D", onClick: () => duplicate(p) },
        { label: "오른쪽으로 분할", shortcut: "Ctrl+Shift+E", onClick: () => split("row", p) },
        { label: "아래로 분할", shortcut: "Ctrl+Shift+O", onClick: () => split("col", p) },
        { label: "SFTP 열기", shortcut: "Ctrl+Shift+S", onClick: () => sftpForActive(p) },
        "sep",
        { label: "다시 연결", shortcut: "Ctrl+Shift+R", onClick: () => p.disconnect().then(() => p.connect()) },
        { label: "화면 지우기 (스크롤백 포함)", onClick: () => p.term.clear() },
        ...(multi ? [{ label: "이 패널 닫기", danger: true, onClick: () => closePane(p.id) } as MenuItem] : []),
      ];
      showMenu(x, y, items);
    },
    [duplicate, split, sftpForActive, closePane],
  );

  actions.current.shortcut = handleShortcut;
  actions.current.paneMenu = paneMenu;
  actions.current.paneFocus = (p) => {
    setTabs((ts) => {
      const tab = ts.find((t) => t.kind === "term" && paneIds(t.root).includes(p.id)) as TermTab | undefined;
      if (!tab || tab.activePane === p.id) return ts;
      return ts.map((t) => (t.id === tab.id ? { ...tab, activePane: p.id } : t));
    });
  };

  useEffect(() => {
    const k = (e: KeyboardEvent) => {
      // never let the webview reload / print / open its own find bar: that would drop every session
      const block =
        e.key === "F5" || e.key === "F3" || e.key === "F7" || (e.ctrlKey && !e.shiftKey && ["KeyR", "KeyP", "KeyF", "KeyG", "KeyJ", "KeyU"].includes(e.code));
      if (block) e.preventDefault();
      const inTerm = (e.target as HTMLElement)?.classList?.contains("xterm-helper-textarea");
      if (inTerm) return; // the terminal's own key handler already ran the shortcut
      if (document.querySelector(".modal-back")) return;
      if (handleShortcut(e)) e.preventDefault();
    };
    const ctx = (e: MouseEvent) => {
      const t = e.target as HTMLElement;
      if (!(t instanceof HTMLInputElement || t instanceof HTMLTextAreaElement)) e.preventDefault();
    };
    window.addEventListener("keydown", k, true);
    window.addEventListener("contextmenu", ctx);
    return () => {
      window.removeEventListener("keydown", k, true);
      window.removeEventListener("contextmenu", ctx);
    };
  }, [handleShortcut]);

  // ---------------------------------------------------------------- startup + workspace restore

  useEffect(() => {
    const off = onSettings(setSettings);
    (async () => {
      const [i, s, list] = await Promise.all([api.appInfo(), loadSettings(), reload()]);
      setInfo(i);
      setSettings(s);
      if (s.restoreWorkspace) {
        try {
          const raw = await api.settingsGet("workspace");
          const ws = raw ? (JSON.parse(raw) as { tabs: { custom?: string; root: SavedNode }[]; active: number }) : null;
          if (ws?.tabs?.length) {
            const restored: TermTab[] = [];
            const toStart: { p: PaneController; auto: boolean }[] = [];
            const build = (n: SavedNode): LayoutNode => {
              if (n.kind === "split") return { kind: "split", id: uid("split"), dir: n.dir, ratio: n.ratio, a: build(n.a), b: build(n.b) };
              let target = n.target;
              let auto = false;
              if (target.sessionId) {
                const cur = list.find((x) => x.id === target.sessionId);
                if (cur) {
                  target = sessionTarget(cur);
                  auto = cur.auth === "key" || cur.hasPassword;
                } else target = { ...target, sessionId: undefined, auth: "auto" };
              }
              const p = newPane(target);
              toStart.push({ p, auto });
              return { kind: "pane", paneId: p.id };
            };
            for (const t of ws.tabs) {
              const root = build(t.root);
              restored.push({ id: uid("tab"), kind: "term", custom: t.custom, root, activePane: paneIds(root)[0] });
            }
            setTabs(restored);
            const act = restored[Math.min(ws.active ?? 0, restored.length - 1)];
            setActiveId(act.id);
            requestAnimationFrame(() => {
              toStart.forEach(({ p, auto }) => (auto ? p.connect() : p.idleHint()));
              getPane(act.activePane)?.focus();
            });
          }
        } catch {
          /* corrupted workspace: start empty */
        }
      }
      ready.current = true;
    })();
    return () => {
      off();
    };
    // eslint-disable-next-line react-hooks/exhaustive-deps
  }, []);

  // persist workspace (terminal tabs only) whenever tabs change
  useEffect(() => {
    if (!ready.current) return;
    const h = window.setTimeout(() => {
      const term = tabs.filter((t): t is TermTab => t.kind === "term");
      const saved = term.map((t) => ({ custom: t.custom, root: saveNode(t.root) })).filter((t) => t.root);
      const active = Math.max(0, term.findIndex((t) => t.id === activeId));
      api.settingsSet("workspace", JSON.stringify({ tabs: saved, active })).catch(() => {});
    }, 400);
    return () => window.clearTimeout(h);
  }, [tabs, activeId]);

  useEffect(() => {
    document.documentElement.dataset.theme = settings.theme;
  }, [settings.theme]);

  // ---------------------------------------------------------------- derived

  const activeSessionIds = (() => {
    const s = new Set<string>();
    tabs.forEach((t) => {
      if (t.kind === "term")
        paneIds(t.root).forEach((id) => {
          const p = getPane(id);
          if (p?.status === "connected" && p.target.sessionId) s.add(p.target.sessionId);
        });
    });
    return s;
  })();

  const tabStatus = (t: Tab) => {
    if (t.kind === "sftp") return "sftp";
    const st = paneIds(t.root).map((id) => getPane(id)?.status ?? "idle");
    if (st.includes("connecting")) return "connecting";
    if (st.every((s) => s === "connected")) return "connected";
    if (st.includes("connected")) return "partial";
    return "disconnected";
  };
  const tabTitle = (t: Tab) => (t.kind === "sftp" ? t.title : t.custom ?? getPane(t.activePane)?.label ?? "터미널");

  const tabMenu = (e: React.MouseEvent, t: Tab) => {
    e.preventDefault();
    selectTab(t.id);
    const p = t.kind === "term" ? getPane(t.activePane) : null;
    showMenu(e.clientX, e.clientY, [
      ...(t.kind === "term"
        ? ([
            { label: "세션 복제", shortcut: "Ctrl+Shift+D", onClick: () => duplicate(p) },
            { label: "다시 연결", shortcut: "Ctrl+Shift+R", onClick: () => p?.disconnect().then(() => p.connect()) },
            { label: "SFTP 열기", shortcut: "Ctrl+Shift+S", onClick: () => sftpForActive(p) },
            "sep",
            { label: "오른쪽으로 분할", shortcut: "Ctrl+Shift+E", onClick: () => split("row", p) },
            { label: "아래로 분할", shortcut: "Ctrl+Shift+O", onClick: () => split("col", p) },
            "sep",
          ] as MenuItem[])
        : ([{ label: "이 서버에 터미널 열기", onClick: () => openTerminal({ ...t.target }) }, "sep"] as MenuItem[])),
      { label: "탭 이름 바꾸기", onClick: () => renameTab(t) },
      { label: "탭 닫기", shortcut: "Ctrl+Shift+W", onClick: () => closeTab(t.id) },
      {
        label: "다른 탭 모두 닫기",
        disabled: tabs.length < 2,
        onClick: () => tabsRef.current.filter((x) => x.id !== t.id).forEach((x) => closeTab(x.id)),
      },
    ]);
  };

  const moveTab = (from: string, to: string) => {
    if (from === to) return;
    setTabs((ts) => {
      const a = ts.findIndex((t) => t.id === from);
      const b = ts.findIndex((t) => t.id === to);
      if (a < 0 || b < 0) return ts;
      const n = [...ts];
      const [m] = n.splice(a, 1);
      n.splice(b, 0, m);
      return n;
    });
  };

  // sidebar resize
  const startSidebarResize = (e: React.MouseEvent) => {
    e.preventDefault();
    const startX = e.clientX;
    const startW = settings.sidebarWidth;
    const move = (ev: MouseEvent) => updateSettings({ sidebarWidth: Math.min(480, Math.max(160, startW + ev.clientX - startX)) });
    const up = () => {
      window.removeEventListener("mousemove", move);
      window.removeEventListener("mouseup", up);
      document.body.classList.remove("resizing-x");
    };
    document.body.classList.add("resizing-x");
    window.addEventListener("mousemove", move);
    window.addEventListener("mouseup", up);
  };

  const connectSession = (s: SessionInfo) => openTerminal(sessionTarget(s));

  return (
    <div className="app">
      <header className="toolbar">
        <button className={"icon-btn" + (settings.sidebarVisible ? " on" : "")} title="세션 목록 (Ctrl+Shift+B)" onClick={() => updateSettings({ sidebarVisible: !settings.sidebarVisible })}>
          <Icon name="sidebar" />
        </button>
        <button className="icon-btn" title="새 세션 (Ctrl+Shift+N)" onClick={() => setSessionDlg({})}>
          <Icon name="plus" />
        </button>
        <form
          className="quick"
          onSubmit={(e) => {
            e.preventDefault();
            connectQuick(quick);
          }}
        >
          <Icon name="plug" size={14} />
          <input
            ref={quickRef}
            value={quick}
            onChange={(e) => setQuick(e.target.value)}
            placeholder="빠른 연결: user@host 또는 user@host:port 입력 후 Enter  (Ctrl+Shift+L)"
            spellCheck={false}
            onKeyDown={(e) => e.key === "Escape" && activePane?.focus()}
          />
        </form>
        <div className="tb-gap" />
        <button className="tb-btn" title="현재 서버의 SFTP 열기 (Ctrl+Shift+S)" disabled={!activePane} onClick={() => sftpForActive()}>
          <Icon name="transfer" />
          <span>SFTP</span>
        </button>
        <button className="icon-btn" title="세션 복제 (Ctrl+Shift+D)" disabled={!activeTab} onClick={() => duplicate()}>
          <Icon name="copy" />
        </button>
        <button className="icon-btn" title="오른쪽으로 분할 (Ctrl+Shift+E)" disabled={!activePane} onClick={() => split("row")}>
          <Icon name="splitH" />
        </button>
        <button className="icon-btn" title="아래로 분할 (Ctrl+Shift+O)" disabled={!activePane} onClick={() => split("col")}>
          <Icon name="splitV" />
        </button>
        <span className="tb-sep" />
        <button className="icon-btn" title="세션 가져오기 (Xshell / OpenSSH)" onClick={() => setImportOpen(true)}>
          <Icon name="import" />
        </button>
        <button className="icon-btn" title="설정" onClick={() => setSettingsOpen(true)}>
          <Icon name="gear" />
        </button>
      </header>

      <div className="main">
        {settings.sidebarVisible && (
          <>
            <Sidebar
              sessions={sessions}
              groups={groups}
              width={settings.sidebarWidth}
              activeSessionIds={activeSessionIds}
              onConnect={connectSession}
              onSftp={(s) => openSftp(sessionTarget(s), null)}
              onEdit={(s) => setSessionDlg({ initial: s })}
              onNew={(g) => setSessionDlg({ group: g })}
              onImport={() => setImportOpen(true)}
              reload={reload}
            />
            <div className="resizer-x" onMouseDown={startSidebarResize} />
          </>
        )}
        <section className="work">
          {tabs.length > 0 && (
            <div className="tabbar" role="tablist">
              {tabs.map((t, i) => (
                <div
                  key={t.id}
                  role="tab"
                  aria-selected={t.id === activeId}
                  className={"tab" + (t.id === activeId ? " active" : "") + (dragTab && dragTab !== t.id ? " droppable" : "")}
                  title={`${tabTitle(t)}${i < 9 ? `  (Alt+${i + 1})` : ""}`}
                  draggable
                  onDragStart={(e) => {
                    setDragTab(t.id);
                    e.dataTransfer.setData("application/x-tac-tab", t.id);
                    e.dataTransfer.effectAllowed = "move";
                  }}
                  onDragEnd={() => setDragTab(null)}
                  onDragOver={(e) => {
                    if (dragTab) {
                      e.preventDefault();
                      moveTab(dragTab, t.id);
                    }
                  }}
                  onMouseDown={(e) => {
                    if (e.button === 0) selectTab(t.id);
                    if (e.button === 1) {
                      e.preventDefault();
                      closeTab(t.id);
                    }
                  }}
                  onDoubleClick={() => renameTab(t)}
                  onContextMenu={(e) => tabMenu(e, t)}
                >
                  {t.kind === "sftp" ? <Icon name="transfer" size={13} className="tab-ico" /> : <span className={"dot " + tabStatus(t)} />}
                  <span className="tab-title">{tabTitle(t)}</span>
                  <button
                    className="tab-close"
                    aria-label="탭 닫기"
                    onMouseDown={(e) => e.stopPropagation()}
                    onClick={(e) => {
                      e.stopPropagation();
                      closeTab(t.id);
                    }}
                  >
                    <Icon name="x" size={12} />
                  </button>
                </div>
              ))}
            </div>
          )}
          <div className="stage">
            {tabs.length === 0 && <EmptyState onNew={() => setSessionDlg({})} onImport={() => setImportOpen(true)} focusQuick={() => quickRef.current?.focus()} hasSessions={sessions.length > 0} />}
            {tabs.map((t) =>
              t.kind === "term" ? (
                <div key={t.id} className="tab-body" style={{ display: t.id === activeId ? "flex" : "none" }}>
                  <LayoutView
                    node={t.root}
                    activePane={t.activePane}
                    multi={t.root.kind === "split"}
                    onRatio={(id, r) => setTabs((ts) => ts.map((x) => (x.id === t.id && x.kind === "term" ? { ...x, root: setRatio(x.root, id, r) } : x)))}
                  />
                  {searchOpen && t.id === activeId && activePane && <SearchBar pane={activePane} onClose={() => { setSearchOpen(false); activePane.focus(); }} />}
                </div>
              ) : (
                <SftpView
                  key={t.id}
                  target={t.target}
                  startPath={t.startPath}
                  home={info?.home ?? ""}
                  visible={t.id === activeId}
                  onTitle={(title) => setTabs((ts) => ts.map((x) => (x.id === t.id && x.kind === "sftp" ? { ...x, title } : x)))}
                />
              ),
            )}
          </div>
        </section>
      </div>

      <footer className="statusbar">
        {activePane ? (
          <>
            <span className={"dot " + activePane.status} />
            <span>{activePane.status === "connected" ? "연결됨" : activePane.status === "connecting" ? "연결 중" : "끊김"}</span>
            <span className="mono">{activePane.status === "connected" ? activePane.statusText : `${activePane.target.username ? activePane.target.username + "@" : ""}${activePane.target.host}:${activePane.target.port}`}</span>
            {activePane.status === "disconnected" && <span className="muted">Enter로 재접속</span>}
            <span className="sb-gap" />
            {activePane.cwd && <span className="mono muted" title="SFTP를 열면 이 경로에서 시작합니다">{activePane.cwd}</span>}
            <span className="mono">{activePane.term.cols}×{activePane.term.rows}</span>
            <span>UTF-8</span>
          </>
        ) : (
          <>
            <span className="muted">{activeTab?.kind === "sftp" ? activeTab.title : "HackNyang TAC"}</span>
            <span className="sb-gap" />
          </>
        )}
        {info?.portable && <span className="badge">Portable</span>}
      </footer>

      {sessionDlg && (
        <SessionDialog
          initial={sessionDlg.initial}
          defaultGroup={sessionDlg.group}
          groups={groups}
          secretsSupported={info?.secretsSupported ?? false}
          onClose={() => setSessionDlg(null)}
          onSaved={async (id, connect) => {
            setSessionDlg(null);
            const list = await reload();
            const s = list.find((x) => x.id === id);
            if (s && connect) connectSession(s);
          }}
        />
      )}
      {settingsOpen && <SettingsDialog settings={settings} info={info} onClose={() => setSettingsOpen(false)} />}
      {importOpen && (
        <ImportDialog
          onClose={() => setImportOpen(false)}
          onDone={() => {
            setImportOpen(false);
            reload();
          }}
        />
      )}
      <DialogHost />
      <ContextMenuHost />
      <ToastHost />
    </div>
  );
}

// ---------------------------------------------------------------- pieces

function PaneHost({ paneId, active, multi }: { paneId: string; active: boolean; multi: boolean }) {
  const ref = useRef<HTMLDivElement>(null);
  useLayoutEffect(() => {
    if (ref.current) getPane(paneId)?.attach(ref.current);
  }, [paneId]);
  return <div ref={ref} className={"pane" + (multi && active ? " active" : "")} onMouseDown={() => getPane(paneId)?.focus()} />;
}

function LayoutView(props: { node: LayoutNode; activePane: string; multi: boolean; onRatio: (id: string, r: number) => void }) {
  const { node } = props;
  const ref = useRef<HTMLDivElement>(null);
  if (node.kind === "pane") return <PaneHost paneId={node.paneId} active={props.activePane === node.paneId} multi={props.multi} />;
  const row = node.dir === "row";
  const drag = (e: React.MouseEvent) => {
    e.preventDefault();
    const box = ref.current!.getBoundingClientRect();
    const move = (ev: MouseEvent) => {
      const r = row ? (ev.clientX - box.left) / box.width : (ev.clientY - box.top) / box.height;
      props.onRatio(node.id, Math.min(0.9, Math.max(0.1, r)));
    };
    const up = () => {
      window.removeEventListener("mousemove", move);
      window.removeEventListener("mouseup", up);
      document.body.classList.remove(row ? "resizing-x" : "resizing-y");
    };
    document.body.classList.add(row ? "resizing-x" : "resizing-y");
    window.addEventListener("mousemove", move);
    window.addEventListener("mouseup", up);
  };
  return (
    <div ref={ref} className={"split " + node.dir}>
      <div className="split-child" style={{ flex: `${node.ratio} 1 0` }}>
        <LayoutView {...props} node={node.a} />
      </div>
      <div className={"divider " + node.dir} onMouseDown={drag} onDoubleClick={() => props.onRatio(node.id, 0.5)} />
      <div className="split-child" style={{ flex: `${1 - node.ratio} 1 0` }}>
        <LayoutView {...props} node={node.b} />
      </div>
    </div>
  );
}

function SearchBar({ pane, onClose }: { pane: PaneController; onClose: () => void }) {
  const [q, setQ] = useState("");
  const opts = { decorations: { matchOverviewRuler: "#22d3ee", activeMatchColorOverviewRuler: "#facc15", matchBackground: "#22d3ee55", activeMatchBackground: "#facc1599" } };
  useEffect(() => () => pane.search.clearDecorations(), [pane]);
  return (
    <div className="searchbar">
      <Icon name="search" size={14} />
      <input
        autoFocus
        value={q}
        placeholder="터미널에서 찾기"
        onChange={(e) => {
          setQ(e.target.value);
          if (e.target.value) pane.search.findPrevious(e.target.value, { ...opts, incremental: true });
          else pane.search.clearDecorations();
        }}
        onKeyDown={(e) => {
          if (e.key === "Enter") {
            e.preventDefault();
            if (e.shiftKey) pane.search.findNext(q, opts);
            else pane.search.findPrevious(q, opts);
          }
          if (e.key === "Escape") onClose();
        }}
        spellCheck={false}
      />
      <button className="icon-btn" title="이전 (Enter)" onClick={() => pane.search.findPrevious(q, opts)}>
        <Icon name="up" size={14} />
      </button>
      <button className="icon-btn flip" title="다음 (Shift+Enter)" onClick={() => pane.search.findNext(q, opts)}>
        <Icon name="up" size={14} />
      </button>
      <button className="icon-btn" title="닫기 (Esc)" onClick={onClose}>
        <Icon name="x" size={14} />
      </button>
    </div>
  );
}

function EmptyState(props: { onNew: () => void; onImport: () => void; focusQuick: () => void; hasSessions: boolean }) {
  return (
    <div className="empty">
      <img src="/mascot.png" alt="" width={112} />
      <h1>HackNyang <span>TAC</span></h1>
      <p>{props.hasSessions ? "왼쪽 세션을 더블클릭하면 바로 접속합니다." : "서버를 등록하거나 주소를 입력해 바로 접속하세요."}</p>
      <div className="empty-actions">
        <button className="btn primary" onClick={props.onNew}>새 세션</button>
        <button className="btn" onClick={props.focusQuick}>빠른 연결</button>
        <button className="btn" onClick={props.onImport}>Xshell·OpenSSH 가져오기</button>
      </div>
      <div className="keys">
        <span><kbd>Ctrl+Shift+D</kbd> 세션 복제</span>
        <span><kbd>Ctrl+Shift+S</kbd> SFTP</span>
        <span><kbd>Ctrl+Shift+E</kbd> / <kbd>O</kbd> 분할</span>
        <span><kbd>Ctrl+Tab</kbd> 탭 이동</span>
        <span><kbd>Ctrl+휠</kbd> 글자 크기</span>
      </div>
    </div>
  );
}
