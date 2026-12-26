import {
  AudioLines, Cpu, Gauge, LoaderCircle, MemoryStick, Mic, MicOff, Pause, Play, Square, Volume2,
} from "lucide-react";
import { Button, Tip } from "./ui";
import type { Engine } from "./useEngine";
import type { EngineSnapshot } from "./types";

function clock(seconds: number) {
  const total = Math.max(0, Math.floor(seconds));
  return [Math.floor(total / 3600), Math.floor(total / 60) % 60, total % 60]
    .map((part) => String(part).padStart(2, "0")).join(":");
}

const percent = (db: number) => Math.min(100, Math.max(0, (db + 60) / 60 * 100));
const level = (db: number) => db <= -119.5 ? "−∞" : db.toFixed(1).replace("-", "−");

function Meter({ input, rms = -120, peak = -120 }: {
  input?: boolean;
  rms?: number;
  peak?: number;
}) {
  const name = input ? "Вход" : "Выход";
  return (
    <Tip text={`${name} · RMS ${level(rms)} дБ · Пик ${level(peak)} дБ`}>
      <div className="meter" role="meter" aria-label={name} aria-valuenow={Math.max(-120, Math.min(0, rms))}
        aria-valuetext={`RMS ${level(rms)} дБ, пик ${level(peak)} дБ`} aria-valuemin={-120} aria-valuemax={0}>
        <span>{input ? <Mic /> : <Volume2 />}{name}</span>
        <div className="level">
          <div className="signal" style={{ clipPath: `inset(0 ${100 - percent(rms)}% 0 0)` }} />
          {peak > -60 && <div className="peak" style={{ left: `${percent(peak)}%` }} />}
        </div>
        <span className="reading">{level(rms)} дБ<small>пик {level(peak)} дБ</small></span>
      </div>
    </Tip>
  );
}

export function Transport({ engine }: { engine: Engine }) {
  const { snapshot, running, canStart, pending, busy } = engine;
  const paused = snapshot?.capturePaused;
  const muted = snapshot?.muted;
  const live = running && !paused && !muted;
  const status = !running ? "Остановлено" : paused ? "Пауза захвата" : muted ? "Без звука" : "Работает";
  const progress = pending === "start" || pending === "stop";
  return (
    <div className="transport">
      <div className="controls">
        <Button className="engine" variant={running ? "stop" : "primary"}
          disabled={busy || (!running && !canStart)} onClick={engine.toggleEngine}
          tip={running ? "Остановить обработку" : "Запустить обработку"} shortcut="Ctrl+Enter">
          {progress ? <LoaderCircle className="spin" /> : running ? <Square /> : <Play />}
          {running ? "Остановить" : "Запустить"}
        </Button>
        <Button variant="outline" aria-pressed={!!muted} label={muted ? "Вернуть звук" : "Без звука"}
          shortcut="Ctrl+M" disabled={!running || busy} onClick={engine.toggleMute}>
          <MicOff />
        </Button>
        <Button variant="outline" aria-pressed={!!paused} shortcut="Ctrl+P"
          label={paused ? "Продолжить захват" : "Пауза захвата"}
          disabled={!running || busy} onClick={engine.togglePause}>
          {paused ? <Mic /> : <Pause />}
        </Button>
      </div>
      <div className={`status ${running ? live ? "good" : "warn" : ""}`}>
        <span role="status"><i className="dot" />{status}</span>
        <time>{clock(snapshot?.elapsedSecs ?? 0)}</time>
      </div>
      <div className="meters">
        <Meter input rms={snapshot?.inputRmsDb} peak={snapshot?.inputPeakDb} />
        <Meter rms={snapshot?.outputRmsDb} peak={snapshot?.outputPeakDb} />
        <div className="scale">
          {[-60, -48, -36, -24, -12, -6, 0].map((db) => (
            <span key={db} style={{ left: `${percent(db)}%` }}>{db}</span>
          ))}
        </div>
      </div>
    </div>
  );
}

export function StatusBar({ data, onMonitor }: {
  data: EngineSnapshot | null;
  onMonitor: () => void;
}) {
  return (
    <footer>
      <div><AudioLines />WASAPI<span className="divider" />48 кГц</div>
      <button type="button" onClick={onMonitor} aria-label="Открыть мониторинг">
        <span><Gauge />Очередь <b>{data ? `${data.queueMs.toFixed(1)} мс` : "—"}</b></span>
        <span><Cpu />CPU <b>{data ? `${data.cpuPercent.toFixed(1)}%` : "—"}</b></span>
        <span><MemoryStick />RAM <b>{data ? `${data.ramMib.toFixed(1)} МиБ` : "—"}</b></span>
      </button>
    </footer>
  );
}
