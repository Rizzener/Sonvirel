import { useCallback, useEffect, useEffectEvent, useState } from "react";
import { Tooltip } from "@base-ui/react/tooltip";
import { AlertTriangle, CircleAlert, X } from "lucide-react";
import { Button } from "./ui";
import { useEngine } from "./useEngine";
import { Journal, Monitor } from "./Diagnostics";
import { AudioSettings, Processing } from "./Processing";
import { StatusBar, Transport } from "./Transport";
import { VoiceControls } from "./VoiceControls";
import { pages, Shortcuts, TitleBar, type Page } from "./Window";

export default function App() {
  const engine = useEngine();
  const { running, devices, error, settings, busy, pending, report, panel, voice, bypass, raw, changeVoice } = engine;
  const [page, setPage] = useState<Page>("studio");
  const [dialog, setDialog] = useState<"settings" | "help" | null>(null);
  const close = () => setDialog(null);
  const advanced = useCallback(() => setDialog("settings"), []);

  const shortcuts = useEffectEvent((event: KeyboardEvent) => {
    if (event.defaultPrevented || event.altKey || event.shiftKey || event.metaKey) return;
    const key = (event.ctrlKey ? "Ctrl+" : "") + event.code;
    const actions: Record<string, () => void> = {
      "Ctrl+Enter": engine.toggleEngine,
      "Ctrl+KeyM": engine.toggleMute,
      "Ctrl+KeyP": engine.togglePause,
      "Ctrl+KeyB": () => changeVoice(voice, !bypass),
      "Ctrl+Comma": advanced,
      F1: () => setDialog("help"),
      F5: engine.refresh,
    };
    pages.forEach(({ id }, index) => {
      actions[`Ctrl+Digit${index + 1}`] = () => setPage(id);
    });
    if (!actions[key]) return;
    event.preventDefault();
    // A closed picker can keep its listbox mounted for type-ahead navigation.
    const overlay = document.querySelector(".dialog[data-open], .popup[data-open]");
    if (!event.repeat && !overlay) actions[key]();
  });

  useEffect(() => {
    window.addEventListener("keydown", shortcuts);
    return () => window.removeEventListener("keydown", shortcuts);
  }, []);

  const missing = devices && (!devices.inputs.length || !devices.outputs.length);
  const warning = missing ? "Подключите устройства записи и воспроизведения, затем обновите список."
    : settings.force ? "Разрешён небезопасный маршрут. Возможна обратная связь."
    : devices && !devices.hasCable ? "VB-CABLE не найден. Установите драйвер с vb-audio.com/Cable, перезагрузите компьютер и обновите список."
    : null;

  return (
    <Tooltip.Provider delay={480}>
      <div className="app">
        <TitleBar page={page} navigate={setPage} help={() => setDialog("help")} report={report} />
        <Transport engine={engine} />
        {(error || warning) && (
          <div className={`notice ${error ? "bad" : "warn"}`} role="alert">
            {error ? <CircleAlert /> : <AlertTriangle />}
            <span>{error || warning}</span>
            {error ? (
              <Button className="icon end" label="Закрыть сообщение" onClick={() => engine.setError(null)}><X /></Button>
            ) : settings.force && !missing ? (
              <Button className="end" onClick={() => setDialog("settings")}>Настройки</Button>
            ) : (
              <Button className="end" disabled={busy} onClick={engine.refresh}>Обновить</Button>
            )}
          </div>
        )}
        <main key={page}>
          {page === "studio" && (
            <div className="studio">
              <Processing settings={settings} update={engine.update} running={running} pending={pending}
                devices={devices} refresh={engine.refresh} advanced={advanced} />
              <VoiceControls {...{ voice, panel, bypass, raw, busy, changeVoice, report }} />
            </div>
          )}
          {page === "monitor" && <Monitor data={engine.snapshot} />}
          {page === "log" && <Journal logs={engine.logs} clear={() => engine.setLogs([])} report={report} />}
        </main>
        <StatusBar data={engine.snapshot} onMonitor={() => setPage("monitor")} />
        <Shortcuts open={dialog === "help"} onClose={close} />
        <AudioSettings open={dialog === "settings"} onClose={close} settings={settings}
          update={engine.update} disabled={running || busy} />
      </div>
    </Tooltip.Provider>
  );
}
