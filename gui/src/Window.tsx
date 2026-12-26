import usbipLicense from "./USBip-LICENSE.txt?raw";
import { useEffect, useState } from "react";
import { getCurrentWindow } from "@tauri-apps/api/window";
import { isTauri } from "@tauri-apps/api/core";
import {
  Activity, Copy, Keyboard, Logs, Minus, Moon, SlidersHorizontal, Square, Sun, X,
} from "lucide-react";
import { Button, Modal } from "./ui";

export const pages = [
  { id: "studio", name: "Студия", icon: SlidersHorizontal },
  { id: "monitor", name: "Мониторинг", icon: Activity },
  { id: "log", name: "Журнал", icon: Logs },
] as const;
export type Page = (typeof pages)[number]["id"];

const desktop = isTauri() ? getCurrentWindow() : null;
const themeKey = "sonvirel.theme";
const keys = [
  ["Запустить или остановить обработку", "Ctrl + Enter"],
  ["Выключить или вернуть звук", "Ctrl + M"],
  ["Приостановить или продолжить захват", "Ctrl + P"],
  ["Сравнить голос с эффектами и без", "Ctrl + B"],
  ["Обновить список устройств", "F5"],
  ["Открыть настройки аудио", "Ctrl + ,"],
  ["Студия, мониторинг, журнал", "Ctrl + 1 / 2 / 3"],
  ["Показать горячие клавиши", "F1"],
];

function initialTheme(): "dark" | "light" {
  try {
    return localStorage.getItem(themeKey) === "light" ? "light" : "dark";
  } catch {
    return "dark";
  }
}

export function TitleBar({ page, navigate, help, report }: {
  page: Page;
  navigate: (next: Page) => void;
  help: () => void;
  report: (error: unknown) => void;
}) {
  const [maximized, setMaximized] = useState(false);
  const [theme, setTheme] = useState(initialTheme);

  useEffect(() => {
    document.documentElement.dataset.theme = theme;
    void desktop?.setTheme(theme).catch(report);
    try {
      localStorage.setItem(themeKey, theme);
    } catch {
      // The selected theme still works for this session.
    }
  }, [theme, report]);

  useEffect(() => {
    if (!desktop) return;
    const sync = () => { void desktop.isMaximized().then(setMaximized).catch(report); };
    sync();
    const subscription = desktop.onResized(sync);
    return () => { void subscription.then((off) => off()).catch(report); };
  }, [report]);

  return (
    <header className="titlebar" data-tauri-drag-region="deep">
      <div className="brand">
        <svg viewBox="0 0 32 32" width="30" height="30" fill="none" aria-hidden="true">
          <path d="M3 13v6M9.5 8v16M16 3v26M22.5 8v16M29 13v6"
            stroke="currentColor" strokeWidth="3.8" strokeLinecap="round" />
          <circle cx="16" cy="17" r="3.5" fill="var(--bar)" stroke="currentColor" strokeWidth="2.5" />
        </svg>
        Sonvirel
      </div>
      <nav aria-label="Разделы">
        {pages.map(({ id, icon: Icon, name }, index) => (
          <Button key={id} aria-current={page === id ? "page" : undefined}
            tip={name} shortcut={`Ctrl+${index + 1}`} onClick={() => navigate(id)}>
            <Icon />{name}
          </Button>
        ))}
      </nav>
      <div className="window-tools">
        <Button className="icon" label="Горячие клавиши" shortcut="F1" onClick={help}><Keyboard /></Button>
        <Button className="icon" label={theme === "dark" ? "Светлая тема" : "Тёмная тема"}
          onClick={() => setTheme(theme === "dark" ? "light" : "dark")}>
          {theme === "dark" ? <Sun /> : <Moon />}
        </Button>
        <span className="divider" />
        <Button className="window-button" label="Свернуть"
          onClick={() => void desktop?.minimize().catch(report)}><Minus /></Button>
        <Button className="window-button" label={maximized ? "Восстановить" : "Развернуть"}
          onClick={() => void desktop?.toggleMaximize().catch(report)}>
          {maximized ? <Copy className="restore" /> : <Square />}
        </Button>
        <Button className="window-button close" label="Закрыть окно" shortcut="Alt+F4"
          onClick={() => void desktop?.close().catch(report)}><X /></Button>
      </div>
    </header>
  );
}

export function Shortcuts({ open, onClose }: { open: boolean; onClose: () => void }) {
  return (
    <Modal title="Горячие клавиши" open={open} onClose={onClose}>
      <div className="shortcuts">
        {keys.map(([action, key]) => (
          <div className="row" key={key}><span>{action}</span><kbd>{key}</kbd></div>
        ))}
      </div>
      <p className="hint">Клавиши работают в окне Sonvirel. Двойной щелчок по регулятору сбрасывает его значение.</p>
      <details className="hint">
        <summary>Лицензия usbip-win2 0.9.8.1</summary>
        <div style={{ whiteSpace: "pre-wrap", maxHeight: 160, overflowY: "auto" }}>{usbipLicense}</div>
      </details>
    </Modal>
  );
}
