import { memo, useState } from "react";
import {
  Cable, ChevronRight, CircleHelp, LockKeyhole, Mic, RefreshCw, RotateCcw, SlidersHorizontal,
  Timer, Volume2,
} from "lucide-react";
import type { Device } from "./types";
import { defaults, maxQueueMs, modes, virtualMic, type Engine, type Settings } from "./useEngine";
import { Actions, Button, Modal, Picker, Segments, signed, Slider, Switch, Tip } from "./ui";

const channels = [
  { id: "mix", label: "Микс" },
  { id: "left", label: "Левый" },
  { id: "right", label: "Правый" },
];
const latency = [
  { id: "low", label: "Минимальная" },
  { id: "safe", label: "С запасом" },
];
const controls = [
  ["cleanup", "Очистка", "Глубина подавления фонового шума"],
  ["warmth", "Тембр", "От более светлого звучания к более тёплому"],
  ["softness", "Мягкость", "Подавление резких свистящих звуков"],
  ["evenness", "Ровность", "Сглаживание перепадов громкости"],
  ["volumeDb", "Громкость", "Усиление выходного сигнала в децибелах"],
] as const;

function options(devices: Device[] = []) {
  return devices.map((device) => ({
    id: device.id,
    label: device.name,
    hint: [device.isDefault && "По умолчанию", device.isLoopback && "Устройство петли",
      device.isCable && "Виртуальный кабель"].filter(Boolean).join(" · "),
  }));
}

type ProcessingProps = Pick<Engine, "settings" | "update" | "running" | "pending" | "devices"> & {
  refresh: () => void;
  advanced: () => void;
};

export const Processing = memo(function Processing({
  settings, update, running, pending, devices, refresh, advanced,
}: ProcessingProps) {
  const locked = running || !!pending;
  const disabled = locked || settings.mode === "raw";
  const loading = pending === "devices";
  const empty = loading ? "Поиск устройств…" : running ? "Устройство отключено"
    : devices ? "Нет устройств" : "Нет данных";
  const channel = channels.find((item) => item.id === settings.channel)?.label;
  const routeHint = settings.output === virtualMic.id
    ? "После запуска выберите Sonvirel Virtual Microphone в Discord, Telegram или OBS. Windows может назначить его основным входом. Пауза сохраняет подключение, остановка отключает устройство."
    : devices?.outputs.find((device) => device.id === settings.output)?.isCable
      ? "В Discord, Telegram или OBS выберите CABLE Output как микрофон."
      : "Обработанный звук поступит на выбранное устройство воспроизведения.";
  const reset = () => update(defaults);

  return (
    <aside className="panel processing">
      <div className="routing">
        <div className="heading">
          <h2><Cable />Маршрут</h2>
          <Tip text={routeHint}>
            <span className="help" tabIndex={0}><CircleHelp /></span>
          </Tip>
          <Button className="icon end" label="Обновить устройства" shortcut="F5"
            onClick={refresh} disabled={!!pending}>
            <RefreshCw className={loading ? "spin" : ""} />
          </Button>
        </div>
        <Picker label="Вход" icon={<Mic />} options={options(devices?.inputs)}
          disabled={locked} value={settings.input} placeholder={empty}
          onChange={(input) => update({ input })} />
        <Picker label="Выход" icon={<Volume2 />} options={[virtualMic, ...options(devices?.outputs)]}
          disabled={locked} value={settings.output} placeholder={empty}
          onChange={(output) => update({ output, targetMs: Math.min(settings.targetMs, maxQueueMs(output)) })} />
      </div>
      <Actions items={[{ icon: <RotateCcw />, label: "Сбросить обработку", onClick: reset, disabled }]}>
        <section className="adjustments">
          <div className="heading">
            <h2><SlidersHorizontal />Обработка</h2>
            {running ? (
              <Tip text="Остановите обработку, чтобы изменить маршрут и основные параметры.">
                <span tabIndex={0} className="help end"><LockKeyhole /></span>
              </Tip>
            ) : (
              <Button className="icon end" label="Сбросить обработку" disabled={disabled} onClick={reset}>
                <RotateCcw />
              </Button>
            )}
          </div>
          <Segments label="Режим обработки" items={modes} value={settings.mode}
            onChange={(mode) => update({ mode })} disabled={locked} />
          <div className="sliders">
            {controls.map(([key, label, hint]) => {
              const value = settings[key];
              const volume = key === "volumeDb";
              const warmth = key === "warmth";
              return (
                <Slider key={key} label={label} hint={hint} value={value}
                  min={volume ? -24 : warmth ? -1 : 0} max={volume ? 24 : 1}
                  step={volume ? 1 : 0.01} reset={defaults[key]} disabled={disabled}
                  display={volume ? `${signed(value)} дБ` : warmth ? signed(value) : `${Math.round(value * 100)}%`}
                  onChange={(next) => update({ [key]: next })} />
              );
            })}
          </div>
        </section>
      </Actions>
      <Button className="advanced" onClick={advanced} tip="Настройки аудио" shortcut="Ctrl+,">
        <Timer />Задержка и канал
        <span className="end">{settings.targetMs} мс · {channel}</span><ChevronRight />
      </Button>
    </aside>
  );
});

function NumberField({ label, min, max, value, disabled, onChange }: {
  label: string;
  min: number;
  max: number;
  value: number;
  disabled: boolean;
  onChange: (value: number) => void;
}) {
  const [draft, setDraft] = useState<string | null>(null);
  return (
    <label className="row">
      {label}
      <span className="number">
        <input type="number" value={draft ?? value} min={min} max={max} disabled={disabled}
          onChange={(event) => setDraft(event.target.value)}
          onKeyDown={(event) => { if (event.key === "Enter") event.currentTarget.blur(); }}
          onBlur={() => {
            if (draft) onChange(Math.min(max, Math.max(min, Math.round(Number(draft)))));
            setDraft(null);
          }} />
        мс
      </span>
    </label>
  );
}

export function AudioSettings({ open, onClose, settings, update, disabled }: {
  open: boolean;
  onClose: () => void;
  settings: Settings;
  update: Engine["update"];
  disabled: boolean;
}) {
  const { targetMs, periodEnabled, periodMs, force, channel } = settings;
  const low = periodEnabled && targetMs === 5 && periodMs === 1;
  const safe = periodEnabled && targetMs === 37 && periodMs === 10;
  return (
    <Modal title="Настройки аудио" open={open} onClose={onClose}>
      {disabled && <p className="hint warn">Остановите обработку, чтобы изменить настройки.</p>}
      <div className="settings-group">
        <h3>Задержка</h3>
        <Segments label="Задержка" items={latency} value={low ? "low" : safe ? "safe" : ""}
          disabled={disabled} onChange={(id) => update({
            periodEnabled: true, targetMs: id === "low" ? 5 : 37, periodMs: id === "low" ? 1 : 10,
          })} />
        <p className="hint">Драйвер выбирает доступный период. Очередь растёт автоматически, если звук не успевает поступать. При треске выберите «С запасом».</p>
        <NumberField label="Минимум очереди" min={5} max={maxQueueMs(settings.output)} value={targetMs} disabled={disabled}
          onChange={(value) => update({ targetMs: value })} />
        <div className="row">
          Запросить период
          <Switch label="Запросить период" checked={periodEnabled} disabled={disabled}
            onChange={(value) => update({ periodEnabled: value })} />
        </div>
        <NumberField label="Период устройства" min={1} max={100} value={periodMs}
          disabled={disabled || !periodEnabled} onChange={(value) => update({ periodMs: value })} />
      </div>
      <div className="settings-group">
        <h3>Канал входа</h3>
        <Segments label="Канал входа" items={channels} value={channel} disabled={disabled}
          onChange={(value) => update({ channel: value })} />
        <div className="row">
          Небезопасный маршрут
          <Switch label="Небезопасный маршрут" checked={force} disabled={disabled}
            onChange={(value) => update({ force: value })} />
        </div>
        <p className="hint warn">Разрешает вывод на динамики и захват с устройства петли. Возможна обратная связь.</p>
      </div>
      <Button variant="primary" className="end" onClick={onClose}>Готово</Button>
    </Modal>
  );
}
