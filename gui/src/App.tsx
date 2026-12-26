import { useCallback, useEffect, useRef, useState } from "react";
import { listen } from "@tauri-apps/api/event";
import { VoiceControls, flat } from "./VoiceControls";
import { api } from "./api";
import type {
  Devices,
  EngineSnapshot,
  LogEntry,
  LogEvent,
  Voice,
} from "./types";

const MODES = [
  { id: "raw", label: "Прямая", hint: "Без обработки, baseline" },
  { id: "filters", label: "Фильтры", hint: "HPF, EQ, компрессор" },
  { id: "rnnoise", label: "RNNoise", hint: "Нейросетевой шумодав" },
] as const;

const CHANNELS = [
  { id: "mix", label: "Микс" },
  { id: "left", label: "Левый" },
  { id: "right", label: "Правый" },
] as const;

function errorText(error: unknown): string {
  return error instanceof Error ? error.message : String(error);
}

function formatElapsed(seconds: number): string {
  const total = Math.max(0, Math.floor(seconds));
  const h = Math.floor(total / 3600);
  const m = Math.floor(total / 60) % 60;
  const s = total % 60;
  return [h, m, s].map((value) => String(value).padStart(2, "0")).join(":");
}

function formatDb(value: number): string {
  return value <= -119.5 ? "-∞ dB" : `${value.toFixed(1)} dB`;
}

function dbPercent(value: number): number {
  return Math.max(0, Math.min(100, ((value + 60) / 60) * 100));
}

function formatCount(value: number): string {
  return value.toLocaleString("ru-RU");
}

type KnobProps = {
  label: string;
  value: number;
  min: number;
  max: number;
  step: number;
  disabled?: boolean;
  display: string;
  onChange: (value: number) => void;
};

function Knob({ label, value, min, max, step, disabled, display, onChange }: KnobProps) {
  return (
    <label className={`knob${disabled ? " disabled" : ""}`}>
      <span className="knob-head">
        <span>{label}</span>
        <b>{display}</b>
      </span>
      <input
        type="range"
        min={min}
        max={max}
        step={step}
        value={value}
        disabled={disabled}
        onChange={(event) => onChange(Number(event.target.value))}
      />
    </label>
  );
}

type MeterProps = {
  label: string;
  rms: number;
  peak: number;
};

function Meter({ label, rms, peak }: MeterProps) {
  return (
    <div className="meter">
      <div className="meter-head">
        <span>{label}</span>
        <span>
          {formatDb(rms)} <em>пик {formatDb(peak)}</em>
        </span>
      </div>
      <div className="meter-track">
        <div className="meter-fill" style={{ width: `${dbPercent(rms)}%` }} />
        <div className="meter-peak" style={{ left: `${dbPercent(peak)}%` }} />
      </div>
    </div>
  );
}

type MetricProps = {
  label: string;
  value: string;
  note?: string;
  tone?: "normal" | "good" | "warn" | "bad";
};

function Metric({ label, value, note, tone = "normal" }: MetricProps) {
  return (
    <div className={`metric ${tone}`}>
      <span className="metric-label">{label}</span>
      <strong>{value}</strong>
      {note && <span className="metric-note">{note}</span>}
    </div>
  );
}

export default function App() {
  const [devices, setDevices] = useState<Devices | null>(null);
  const [snapshot, setSnapshot] = useState<EngineSnapshot | null>(null);
  const [logs, setLogs] = useState<LogEntry[]>([]);
  const [error, setError] = useState<string | null>(null);
  const [busy, setBusy] = useState(false);

  const [inputId, setInputId] = useState("");
  const [outputId, setOutputId] = useState("sonvirel");
  const [mode, setMode] = useState<string>("filters");
  const [voice, setVoice] = useState<Voice>(flat);
  const [bypass, setBypass] = useState(false);
  const [cleanup, setCleanup] = useState(1);
  const [warmth, setWarmth] = useState(0.32);
  const [softness, setSoftness] = useState(0.5);
  const [evenness, setEvenness] = useState(0.5);
  const [volumeDb, setVolumeDb] = useState(0);
  const [targetMs, setTargetMs] = useState(5);
  const [periodEnabled, setPeriodEnabled] = useState(true);
  const [periodMs, setPeriodMs] = useState(1);
  const [channel, setChannel] = useState("mix");
  const [force, setForce] = useState(false);

  const logId = useRef(0);
  const booted = useRef(false);
  const logRef = useRef<HTMLDivElement | null>(null);

  const pushLog = useCallback((event: LogEvent) => {
    const entry: LogEntry = {
      ...event,
      id: ++logId.current,
      time: new Date().toLocaleTimeString("ru-RU", { hour12: false }),
    };
    setLogs((current) => [...current.slice(-99), entry]);
  }, []);

  const loadDevices = useCallback(async () => {
    setBusy(true);
    setError(null);
    try {
      const data = await api.listDevices();
      setDevices(data);
      const physical = data.inputs.filter((device) => !device.isLoopback);
      setInputId((current) =>
        data.inputs.find((device) => device.id === current)?.id ??
        physical.find((device) => device.id === data.defaultInput)?.id ??
        physical[0]?.id ?? "",
      );
      setOutputId((current) =>
        data.outputs.some((device) => device.id === current) ? current : "sonvirel",
      );
    } catch (reason) {
      setError(errorText(reason));
    } finally {
      setBusy(false);
    }
  }, []);

  useEffect(() => {
    void loadDevices();
    void api
      .status()
      .then((current) => {
        if (current) {
          setSnapshot(current);
        }
      })
      .catch(() => undefined);

    let alive = true;
    const unsubs: Array<() => void> = [];
    const attach = <T,>(name: string, handler: (payload: T) => void) => {
      void listen<T>(name, (event) => handler(event.payload)).then((off) => {
        if (alive) {
          unsubs.push(off);
        } else {
          off();
        }
      });
    };

    attach<EngineSnapshot>("engine://stats", setSnapshot);
    attach<LogEvent>("engine://log", pushLog);

    if (!booted.current) {
      booted.current = true;
      pushLog({
        kind: "info",
        text: "Sonvirel готов. Выберите устройства и нажмите «Запустить».",
      });
    }

    return () => {
      alive = false;
      unsubs.forEach((off) => off());
    };
  }, [loadDevices, pushLog]);

  useEffect(() => {
    const element = logRef.current;
    if (element) {
      element.scrollTop = element.scrollHeight;
    }
  }, [logs]);

  const running = snapshot?.running ?? false;
  const muted = snapshot?.muted ?? false;
  const paused = snapshot?.capturePaused ?? false;
  const native = outputId === "sonvirel";
  const driverError = native ? devices?.virtualMicError : null;

  const perform = async (action: () => Promise<void>) => {
    setBusy(true);
    setError(null);
    try {
      await action();
    } catch (reason) {
      setError(errorText(reason));
    } finally {
      setBusy(false);
    }
  };

  const start = () =>
    perform(async () => {
      if (!inputId || !outputId) {
        throw new Error("Выберите вход и выход");
      }
      const current = await api.start({
        input: inputId,
        output: outputId,
        mode,
        targetMs,
        periodMs: periodEnabled ? periodMs : null,
        volumeDb,
        voice: bypass ? flat : voice,
        cleanup,
        warmth,
        softness,
        evenness,
        channel,
        force,
      });
      setSnapshot(current);
      pushLog({
        kind: "info",
        text: `Запуск: ${MODES.find((item) => item.id === mode)?.label ?? mode}`,
      });
    });

  const stop = () =>
    perform(async () => {
      await api.stop();
      setSnapshot(null);
      pushLog({ kind: "info", text: "Обработка остановлена" });
    });

  const toggleMute = () =>
    perform(async () => {
      const next = await api.setMuted(!muted);
      setSnapshot(next);
      pushLog({
        kind: "info",
        text: next.muted ? "Звук выключен" : "Звук включён",
      });
    });

  const togglePause = () =>
    perform(async () => {
      const next = await api.setPause(!paused);
      setSnapshot(next);
      pushLog(
        next.capturePaused
          ? { kind: "warning", text: "Захват приостановлен, микрофон закрыт" }
          : { kind: "info", text: "Захват возобновлён" },
      );
    });

  const statusLabel = running
    ? paused
      ? "Пауза захвата"
      : muted
        ? "Тишина"
        : "Работает"
    : "Остановлено";
  const statusClass = running ? (paused || muted ? "paused" : "live") : "idle";

  const queueTone =
    snapshot && snapshot.targetMs > 0 && snapshot.queueMs > snapshot.targetMs * 1.35
      ? "warn"
      : "good";
  const p99Tone = snapshot && snapshot.procP99Ms > 5 ? "warn" : "good";
  const cpuTone = snapshot && snapshot.cpuPercent > 25 ? "warn" : "normal";
  const lossCount = snapshot
    ? snapshot.droppedCapture +
      snapshot.droppedOutput +
      snapshot.underruns +
      snapshot.overruns +
      snapshot.discontinuities
    : 0;

  return (
    <div className="app">
      <header className="topbar">
        <div className="brand">
          <div className="logo">S</div>
          <div>
            <h1>Sonvirel</h1>
            <p>микрофон → обработка → выход</p>
          </div>
        </div>
        <div className={`status ${statusClass}`}>
          <span className="status-dot" />
          <span>{statusLabel}</span>
          {running && snapshot && (
            <span className="status-time">{formatElapsed(snapshot.elapsedSecs)}</span>
          )}
        </div>
      </header>

      {driverError && (
        <div className="notice warn">
          {driverError}
        </div>
      )}

      {error && (
        <div className="notice error">
          <span>{error}</span>
          <button type="button" onClick={() => setError(null)} aria-label="Закрыть">
            ×
          </button>
        </div>
      )}

      <section className="actions">
        <button
          type="button"
          className={`btn primary${running ? " danger" : ""}`}
          disabled={busy || (!running && (!inputId || !outputId || !!driverError))}
          onClick={() => void (running ? stop() : start())}
        >
          {running ? "Остановить" : "Запустить"}
        </button>
        <button
          type="button"
          className={`btn${muted ? " active" : ""}`}
          disabled={!running || busy}
          onClick={() => void toggleMute()}
        >
          {muted ? "Вернуть звук" : "Без звука"}
        </button>
        <button
          type="button"
          className={`btn${paused ? " active warn" : ""}`}
          disabled={!running || busy}
          onClick={() => void togglePause()}
        >
          {paused ? "Продолжить захват" : "Пауза захвата"}
        </button>
        <span className="spacer" />
        <button
          type="button"
          className="btn ghost"
          disabled={busy}
          onClick={() => void loadDevices()}
        >
          Обновить устройства
        </button>
      </section>

      <main className="layout">
        <section className="panel">
          <h2>Маршрут</h2>
          <label className="field">
            <span>Вход</span>
            <select
              value={inputId}
              disabled={running || busy}
              onChange={(event) => setInputId(event.target.value)}
            >
              {devices?.inputs.map((device) => (
                <option key={device.id} value={device.id}>
                  {device.name}
                  {device.isDefault ? " • по умолчанию" : ""}
                  {device.isLoopback ? " • петля" : ""}
                </option>
              ))}
            </select>
          </label>
          <label className="field">
            <span>Выход</span>
            <select
              value={outputId}
              disabled={running || busy}
              onChange={(event) => {
                setOutputId(event.target.value);
                if (event.target.value === "sonvirel") setTargetMs((value) => Math.min(value, 70));
              }}
            >
              <option value="sonvirel">Sonvirel Virtual Microphone</option>
              {devices?.outputs.map((device) => (
                <option key={device.id} value={device.id}>
                  {device.name}
                  {device.isCable ? " • кабель" : ""}
                  {device.isDefault ? " • по умолчанию" : ""}
                </option>
              ))}
            </select>
          </label>
          <p className="hint">
            {native
              ? "После запуска выберите Sonvirel Virtual Microphone в Discord. Windows может назначить его основным входом. «Пауза захвата» сохраняет подключение, «Остановить» отключает устройство."
              : devices?.outputs.find((device) => device.id === outputId)?.isCable
                ? "В Discord / Telegram / OBS выберите CABLE Output."
                : "Обработанный звук поступит на выбранное устройство воспроизведения."}
          </p>

          <h2>Обработка</h2>
          <div className="segmented" role="group" aria-label="Режим обработки">
            {MODES.map((item) => (
              <button
                key={item.id}
                type="button"
                className={mode === item.id ? "selected" : ""}
                disabled={running || busy}
                onClick={() => setMode(item.id)}
                title={item.hint}
              >
                {item.label}
              </button>
            ))}
          </div>

          <Knob
            label="Очистка"
            value={cleanup}
            min={0}
            max={1}
            step={0.01}
            disabled={running || mode === "raw"}
            display={`${Math.round(cleanup * 100)}%`}
            onChange={setCleanup}
          />
          <Knob
            label="Тембр"
            value={warmth}
            min={-1}
            max={1}
            step={0.01}
            disabled={running || mode === "raw"}
            display={warmth.toFixed(2)}
            onChange={setWarmth}
          />
          <Knob
            label="Мягкость"
            value={softness}
            min={0}
            max={1}
            step={0.01}
            disabled={running || mode === "raw"}
            display={`${Math.round(softness * 100)}%`}
            onChange={setSoftness}
          />
          <Knob
            label="Ровность"
            value={evenness}
            min={0}
            max={1}
            step={0.01}
            disabled={running || mode === "raw"}
            display={`${Math.round(evenness * 100)}%`}
            onChange={setEvenness}
          />
          <Knob
            label="Громкость"
            value={volumeDb}
            disabled={running || mode === "raw"}
            min={-24}
            max={24}
            step={1}
            display={`${volumeDb > 0 ? "+" : ""}${volumeDb.toFixed(0)} дБ`}
            onChange={setVolumeDb}
          />

          <details className="advanced">
            <summary>Задержка и дополнительные настройки</summary>
            <div className="segmented latency" role="group" aria-label="Задержка">
              <button type="button" disabled={running || busy}
                className={periodEnabled && periodMs === 1 && targetMs === 5 ? "selected" : ""}
                onClick={() => { setPeriodEnabled(true); setPeriodMs(1); setTargetMs(5); }}>
                Минимальная
              </button>
              <button type="button" disabled={running || busy}
                className={periodEnabled && periodMs === 10 && targetMs === 37 ? "selected" : ""}
                onClick={() => { setPeriodEnabled(true); setPeriodMs(10); setTargetMs(37); }}>
                С запасом
              </button>
            </div>
            <p className="hint">
              Драйвер выбирает доступный период. Очередь растёт автоматически, если
              звук не успевает поступать. При треске попробуйте «С запасом».
            </p>
            <div className="advanced-grid">
              <label className="field compact">
                <span>Минимум очереди, мс</span>
                <input
                  type="number"
                  min={5}
                  max={native ? 70 : 300}
                  value={targetMs}
                  disabled={running || busy}
                  onChange={(event) => setTargetMs(Number(event.target.value))}
                />
              </label>
              <label className="field compact checkbox">
                <input
                  type="checkbox"
                  checked={periodEnabled}
                  disabled={running || busy}
                  onChange={(event) => setPeriodEnabled(event.target.checked)}
                />
                <span>Запросить период</span>
              </label>
              <label className="field compact">
                <span>Запрос периода, мс</span>
                <input
                  type="number"
                  min={1}
                  max={100}
                  value={periodMs}
                  disabled={running || busy || !periodEnabled}
                  onChange={(event) => setPeriodMs(Number(event.target.value))}
                />
              </label>
              <label className="field compact">
                <span>Канал входа</span>
                <select
                  value={channel}
                  disabled={running || busy}
                  onChange={(event) => setChannel(event.target.value)}
                >
                  {CHANNELS.map((item) => (
                    <option key={item.id} value={item.id}>
                      {item.label}
                    </option>
                  ))}
                </select>
              </label>
            </div>
            <label className="field checkbox safety">
              <input
                type="checkbox"
                checked={force}
                disabled={running || busy}
                onChange={(event) => setForce(event.target.checked)}
              />
              <span>
                Небезопасный маршрут
                <small>
                  Разрешить вывод на колонки и вход с устройства петли. Возможна
                  обратная связь.
                </small>
              </span>
            </label>
          </details>

          {running && (
            <p className="hint sticky-hint">
              Для изменения маршрута и основных параметров остановите обработку.
            </p>
          )}
        </section>

        <div className="monitor">
          <VoiceControls
            voice={voice}
            bypass={bypass}
            running={running}
            busy={busy}
            raw={mode === "raw"}
            onChange={(next, off) => {
              setVoice(next);
              setBypass(off);
              if (running) {
                void api.setVoice(off ? flat : next).catch((e) => setError(errorText(e)));
              }
            }}
            onError={setError}
          />
          <section className="panel metrics">
            <h2>Телеметрия</h2>
            <div className="metric-grid">
              <Metric
                label="Очередь вывода"
                value={
                  snapshot
                    ? `${snapshot.queueMs.toFixed(1)} мс`
                    : "—"
                }
                note={
                  snapshot
                    ? `цель ${snapshot.targetMs.toFixed(1)} мс`
                    : "нет данных"
                }
                tone={snapshot ? queueTone : "normal"}
              />
              <Metric
                label="Обработка p99"
                value={snapshot ? `${snapshot.procP99Ms.toFixed(2)} мс` : "—"}
                note={
                  snapshot
                    ? `p50 ${snapshot.procP50Ms.toFixed(2)} · max ${snapshot.procMaxMs.toFixed(2)}`
                    : "нет данных"
                }
                tone={snapshot ? p99Tone : "normal"}
              />
              <Metric
                label="CPU"
                value={snapshot ? `${snapshot.cpuPercent.toFixed(2)}%` : "—"}
                note={snapshot ? "всего процесса" : "нет данных"}
                tone={snapshot ? cpuTone : "normal"}
              />
              <Metric
                label="Память"
                value={snapshot ? `${snapshot.ramMib.toFixed(1)} МиБ` : "—"}
                note="private working set"
              />
            </div>

            <div className="meters">
              <Meter
                label="Вход"
                rms={snapshot?.inputRmsDb ?? -120}
                peak={snapshot?.inputPeakDb ?? -120}
              />
              <Meter
                label="Выход"
                rms={snapshot?.outputRmsDb ?? -120}
                peak={snapshot?.outputPeakDb ?? -120}
              />
            </div>

            <div className="state-pills">
              <span className={snapshot?.captureOnline ? "pill ok" : "pill"}>
                вход {snapshot ? (snapshot.captureOnline ? "ок" : "нет") : "—"}
              </span>
              <span className={snapshot?.renderOnline ? "pill ok" : "pill"}>
                выход {snapshot ? (snapshot.renderOnline ? "ок" : "нет") : "—"}
              </span>
              <span className="pill">дрейф {snapshot ? `${snapshot.ratioPpm > 0 ? "+" : ""}${snapshot.ratioPpm} ppm` : "—"}</span>
            </div>

            <div className="counters">
              <div>
                <span>Потери</span>
                <b className={snapshot && snapshot.droppedCapture + snapshot.droppedOutput > 0 ? "bad" : ""}>
                  {formatCount((snapshot?.droppedCapture ?? 0) + (snapshot?.droppedOutput ?? 0))}
                </b>
              </div>
              <div>
                <span>Недозаполнения</span>
                <b className={snapshot && snapshot.underruns > 0 ? "bad" : ""}>
                  {formatCount(snapshot?.underruns ?? 0)}
                </b>
              </div>
              <div>
                <span>Переполнения</span>
                <b className={snapshot && snapshot.overruns > 0 ? "bad" : ""}>
                  {formatCount(snapshot?.overruns ?? 0)}
                </b>
              </div>
              <div>
                <span>Сбои</span>
                <b className={snapshot && snapshot.discontinuities > 0 ? "bad" : ""}>
                  {formatCount(snapshot?.discontinuities ?? 0)}
                </b>
              </div>
              <div>
                <span>Переоткрытия</span>
                <b>
                  {snapshot
                    ? `${snapshot.captureRestarts} / ${snapshot.renderRestarts}`
                    : "0 / 0"}
                </b>
              </div>
              <div>
                <span>Сбросы очереди</span>
                <b>{formatCount(snapshot?.flushes ?? 0)}</b>
              </div>
            </div>

            <Metric
              label="Состояние тракта"
              value={lossCount === 0 && snapshot ? "чисто" : running ? "есть замечания" : "—"}
              note={
                snapshot
                  ? `кадры: ${formatCount(snapshot.capturedFrames)} / ${formatCount(snapshot.processedFrames)} / ${formatCount(snapshot.renderedFrames)}`
                  : "запустите обработку"
              }
              tone={snapshot && lossCount > 0 ? "warn" : snapshot ? "good" : "normal"}
            />
            <div className="route-info">
              <p>
                <span>вход</span> {snapshot?.captureDesc ?? "не открыт"}
              </p>
              <p>
                <span>выход</span> {snapshot?.renderDesc ?? "не открыт"}
              </p>
            </div>
          </section>
        </div>
      </main>

      <section className="panel log-panel">
        <div className="log-head">
          <h2>Журнал</h2>
          <button type="button" className="link" onClick={() => setLogs([])}>
            очистить
          </button>
        </div>
        <div className="log" ref={logRef}>
          {logs.length === 0 && <p className="log-empty">Пока пусто.</p>}
          {logs.map((entry) => (
            <p key={entry.id} className={`log-line ${entry.kind}`}>
              <time>{entry.time}</time>
              <span>{entry.text}</span>
            </p>
          ))}
        </div>
      </section>
    </div>
  );
}
