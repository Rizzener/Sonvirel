import { useCallback, useEffect, useRef, useState } from "react";
import { listen } from "@tauri-apps/api/event";
import { isTauri } from "@tauri-apps/api/core";
import { api } from "./api";
import type { Devices, EngineSnapshot, LogEntry, LogEvent, StartRequest, Voice, VoicePanel } from "./types";

export const flat: Voice = { eq: Array(10).fill(0), pitch: 0, robot: false };
export const virtualMic = { id: "sonvirel", label: "Sonvirel Virtual Microphone" };
export const maxQueueMs = (output: string) => output === virtualMic.id ? 70 : 300;
export const defaults = {
  cleanup: 1,
  warmth: 0.32,
  softness: 0.5,
  evenness: 0.5,
  volumeDb: 0,
};

export const modes = [
  { id: "raw", label: "Прямая", hint: "Передача сигнала без обработки" },
  { id: "filters", label: "Фильтры", hint: "Фильтрация, коррекция тембра и компрессия" },
  { id: "rnnoise", label: "RNNoise", hint: "Нейросетевое шумоподавление и фильтры" },
];

export type Settings = Omit<StartRequest, "voice" | "periodMs"> & {
  periodMs: number;
  periodEnabled: boolean;
};

const initial: Settings = {
  ...defaults, input: "", output: virtualMic.id, mode: "filters", channel: "mix",
  targetMs: 5, periodMs: 1, periodEnabled: true, force: false,
};

function errorText(error: unknown) {
  return error instanceof Error ? error.message : String(error);
}

export function useEngine() {
  const [settings, setSettings] = useState(initial);
  const [devices, setDevices] = useState<Devices | null>(null);
  const [panel, setPanel] = useState<VoicePanel | null>(null);
  const [snapshot, setSnapshot] = useState<EngineSnapshot | null>(null);
  const [voice, setVoice] = useState(flat);
  const [bypass, setBypass] = useState(false);
  const [logs, setLogs] = useState<LogEntry[]>([]);
  const [error, setError] = useState<string | null>(null);
  const [pending, setPending] = useState<string | null>("devices");
  const logId = useRef(0);

  const update = useCallback((patch: Partial<Settings>) => {
    setSettings((current) => ({ ...current, ...patch }));
  }, []);

  const pushLog = useCallback((event: LogEvent) => {
    const entry = {
      ...event, id: ++logId.current,
      time: new Date().toLocaleTimeString("ru-RU", { hour12: false }),
    };
    setLogs((current) => [...current.slice(-99), entry]);
  }, []);

  const report = useCallback((reason: unknown) => {
    const text = errorText(reason);
    setError(text);
    pushLog({ kind: "error", text });
  }, [pushLog]);

  const loadDevices = useCallback(async (keepRoute = false) => {
    const data = await api.listDevices();
    setDevices(data);
    if (keepRoute) return;
    const physical = data.inputs.filter((item) => !item.isLoopback);
    setSettings((current) => {
      const output = data.outputs.find((item) => item.id === current.output)?.id ?? virtualMic.id;
      return {
        ...current,
        input: data.inputs.find((item) => item.id === current.input)?.id
          ?? physical.find((item) => item.id === data.defaultInput)?.id ?? physical[0]?.id ?? "",
        output,
        targetMs: Math.min(current.targetMs, maxQueueMs(output)),
      };
    });
  }, []);

  useEffect(() => {
    if (!isTauri()) {
      setPending(null);
      setError("Для доступа к аудиоустройствам откройте приложение Sonvirel.");
      return;
    }
    let alive = true;
    const unsubs: (() => void)[] = [];
    function attach<T>(name: string, handler: (payload: T) => void) {
      void listen<T>(name, ({ payload }) => {
        if (alive) handler(payload);
      }).then((off) => {
        if (alive) unsubs.push(off);
        else off();
      }).catch(report);
    }

    attach<EngineSnapshot>("engine://stats", setSnapshot);
    attach<LogEvent>("engine://log", pushLog);
    void Promise.allSettled([
      api.status().then((data) => { if (alive) setSnapshot(data); }),
      api.voicePanel().then((data) => { if (alive) setPanel(data); }),
      loadDevices(),
    ]).then((results) => {
      if (!alive) return;
      const failure = results.find((result) => result.status === "rejected");
      if (failure) report(failure.reason);
      else pushLog({ kind: "info", text: "Sonvirel готов к работе." });
      setPending(null);
    });
    return () => {
      alive = false;
      unsubs.forEach((off) => off());
    };
  }, [loadDevices, pushLog, report]);

  const running = !!snapshot?.running;
  const busy = pending !== null;
  const native = settings.output === virtualMic.id;
  const needsUsbip = native && devices?.usbipMissing;
  const driverError = needsUsbip
    ? pending === "start" ? "Установка USB/IP… Подтвердите запрос Windows."
      : "При запуске установится USB/IP. Возможны отключение USB и перезагрузка Windows вручную."
    : native ? devices?.virtualMicError : null;
  const canStart = !!devices?.inputs.some((d) => d.id === settings.input)
    && (native ? !!needsUsbip || !driverError : devices.outputs.some((d) => d.id === settings.output));
  const raw = settings.mode === "raw";

  const perform = useCallback(async (action: string, task: () => Promise<void>) => {
    if (busy) return;
    setPending(action);
    setError(null);
    try {
      await task();
    } catch (reason) {
      report(reason);
    } finally {
      setPending(null);
    }
  }, [busy, report]);

  const refresh = useCallback(() => {
    return perform("devices", async () => {
      if (!panel) setPanel(await api.voicePanel());
      await loadDevices(running);
      pushLog({ kind: "info", text: "Список устройств обновлён." });
    });
  }, [perform, panel, loadDevices, running, pushLog]);

  function toggleEngine() {
    if (running) {
      return perform("stop", async () => {
        try {
          await api.stop();
        } finally {
          setSnapshot(await api.status());
        }
        pushLog({ kind: "info", text: "Обработка остановлена." });
      });
    }
    if (!canStart) return;
    return perform("start", async () => {
      if (needsUsbip) {
        try {
          await api.installUsbip();
        } finally {
          await loadDevices();
        }
      }
      const { periodEnabled, periodMs, ...params } = settings;
      const current = await api.start({
        ...params, periodMs: periodEnabled ? periodMs : null, voice: bypass ? flat : voice,
      });
      setSnapshot(current);
      const mode = modes.find((item) => item.id === params.mode);
      pushLog({ kind: "info", text: `Запущен режим «${mode?.label}».` });
    });
  }

  function toggleMute() {
    if (!running) return;
    return perform("mute", async () => {
      const next = await api.setMuted(!snapshot?.muted);
      setSnapshot(next);
      pushLog({ kind: "info", text: next.muted ? "Звук выключен." : "Звук включён." });
    });
  }

  function togglePause() {
    if (!running) return;
    return perform("pause", async () => {
      const next = await api.setPause(!snapshot?.capturePaused);
      setSnapshot(next);
      pushLog(next.capturePaused
        ? { kind: "warning", text: "Захват приостановлен, микрофон закрыт." }
        : { kind: "info", text: "Захват возобновлён." });
    });
  }

  const changeVoice = useCallback((next: Voice, off = false) => {
    if (raw || busy) return;
    setVoice(next);
    setBypass(off);
    if (running) void api.setVoice(off ? flat : next).catch(report);
  }, [busy, raw, running, report]);

  return {
    settings, update, snapshot, running, busy, pending, canStart, devices, refresh, driverError,
    toggleEngine, toggleMute, togglePause, voice, panel, bypass, raw, changeVoice,
    logs, setLogs, error, setError, report,
  };
}

export type Engine = ReturnType<typeof useEngine>;
