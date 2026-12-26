import { memo, useState, type CSSProperties } from "react";
import {
  AudioLines, Bookmark, BookmarkPlus, Bot, Check, CircleHelp, Layers3, RotateCcw, SlidersVertical,
} from "lucide-react";
import { Actions, Button, Modal, signed, Slider, Switch, Tip } from "./ui";
import { flat, type Engine } from "./useEngine";
import type { Voice } from "./types";

const storageKey = "sonvirel.voice.v1";

function readSaved(): Voice | null {
  try {
    const v = JSON.parse(localStorage.getItem(storageKey) ?? "null");
    if (Array.isArray(v?.eq) && v.eq.length === 10 &&
        v.eq.every((db: number) => Number.isFinite(db) && Math.abs(db) <= 12) &&
        Number.isInteger(v.pitch) && Math.abs(v.pitch) <= 12 && typeof v.robot === "boolean") {
      return v;
    }
  } catch {
    // Invalid local settings must not block startup.
  }
  return null;
}

function matches(a: Voice, b: Voice) {
  return a.pitch === b.pitch && a.robot === b.robot && a.eq.every((gain, i) => gain === b.eq[i]);
}

function semitones(pitch: number) {
  const n = Math.abs(pitch);
  if (n === 1) return "полутон";
  return n >= 2 && n <= 4 ? "полутона" : "полутонов";
}

// Band centres are evenly spaced, matching the ten controls of the graphic EQ.
// Keep each Bézier segment inside its two gains, including at the ±12 dB limits.
function curve(eq: number[]) {
  const y = (i: number) => 12 - eq[i];
  let path = `M0 ${y(0)} H5`;
  for (let i = 1; i < eq.length; i++) {
    const x = i * 10;
    path += ` C${x} ${y(i - 1)} ${x} ${y(i)} ${x + 5} ${y(i)}`;
  }
  return path + " H100";
}

function Preview({ voice }: { voice: Voice }) {
  const path = curve(voice.eq);
  return (
    <svg className="preview" viewBox="0 0 100 24" preserveAspectRatio="none" aria-hidden="true">
      <path d={path + " V24 H0Z"} fill="currentColor" opacity=".09" />
      <path d={path} fill="none" stroke="currentColor" strokeWidth="1.5" vectorEffect="non-scaling-stroke" />
    </svg>
  );
}

function Equalizer({ bands, eq, disabled, onChange }: {
  bands: number[];
  eq: number[];
  disabled: boolean;
  onChange: (eq: number[]) => void;
}) {
  const path = curve(eq);
  const reset = () => onChange(flat.eq);
  const adjust = (index: number, gain: number) => {
    onChange(eq.map((value, i) => i === index ? gain : value));
  };

  return (
    <section className="equalizer">
      <div className="heading">
        <h2><SlidersVertical />Эквалайзер</h2>
        <Tip text="Перетаскивайте точки вверх или вниз с шагом 0,5 дБ. Двойной щелчок сбрасывает полосу.">
          <span className="help" tabIndex={0}><CircleHelp /></span>
        </Tip>
        <Button className="end text-button" onClick={reset} disabled={disabled}>
          <RotateCcw />Сбросить
        </Button>
      </div>
      <div className={`chart ${disabled ? "inactive" : ""}`}>
        <div className="plot">
          {[12, 6, 0, -6, -12].map((gain) => (
            <div className="grid-line" key={gain} style={{ top: `${(12 - gain) / 24 * 100}%` }}>
              <span>{signed(gain)}</span>
            </div>
          ))}
          <svg className="curve" viewBox="0 0 100 24" preserveAspectRatio="none" aria-hidden="true">
            <defs>
              <linearGradient id="shade" x2="0" y2="1">
                <stop offset="0%" stopColor="currentColor" stopOpacity=".23" />
                <stop offset="100%" stopColor="currentColor" stopOpacity=".015" />
              </linearGradient>
            </defs>
            <path d={path + " V24 H0Z"} fill="url(#shade)" />
            <path d={path} fill="none" stroke="currentColor" strokeWidth="2" vectorEffect="non-scaling-stroke" />
          </svg>
          {bands.map((hz, i) => (
            <Actions key={hz} items={[
              { icon: <RotateCcw />, label: `Сбросить ${hz} Гц`, onClick: () => adjust(i, 0), disabled },
              { icon: <SlidersVertical />, label: "Сбросить все полосы", onClick: reset, disabled },
            ]}>
              <div className="band" style={{ "--position": `${(12 - eq[i]) / 24 * 100}%` } as CSSProperties}>
                <span className="handle" />
                <input type="range" min={-12} max={12} step={0.5} value={eq[i]}
                  aria-label={`${hz} Гц`} aria-valuetext={`${signed(eq[i])} дБ`}
                  aria-orientation="vertical" disabled={disabled}
                  onDoubleClick={() => adjust(i, 0)}
                  onChange={(event) => adjust(i, event.currentTarget.valueAsNumber)} />
                <span className="freq">{hz >= 1000 ? `${hz / 1000}к` : hz}</span>
                <span className="gain">{signed(eq[i])}</span>
              </div>
            </Actions>
          ))}
          <span className="unit freq">Гц</span>
          <span className="unit gain">дБ</span>
        </div>
      </div>
    </section>
  );
}

type Props = Pick<Engine, "voice" | "panel" | "bypass" | "raw" | "busy" | "changeVoice" | "report">;

export const VoiceControls = memo(function VoiceControls({
  voice, panel, bypass, raw, busy, changeVoice, report,
}: Props) {
  const [saved, setSaved] = useState(readSaved);
  const [confirm, setConfirm] = useState(false);
  const disabled = busy || raw || bypass || !panel;
  const isSaved = !!saved && matches(saved, voice);

  function save() {
    try {
      localStorage.setItem(storageKey, JSON.stringify(voice));
      setSaved(voice);
    } catch {
      report("Не удалось сохранить пресет на этом компьютере.");
    }
    setConfirm(false);
  }

  return (
    <div className="panel voice">
      <section className="presets">
        <div className="heading">
          <h2><Layers3 />Пресеты голоса</h2>
          <div className="end inline">
            {saved && (
              <Button className="text-button" disabled={disabled} aria-pressed={isSaved}
                onClick={() => changeVoice(saved)}>
                <Bookmark />Мой пресет
              </Button>
            )}
            <Button className="text-button" disabled={disabled || isSaved}
              tip={saved ? "Обновить мой пресет" : "Сохранить полосы, высоту и эффект «Робот»"}
              onClick={() => saved ? setConfirm(true) : save()}>
              {isSaved ? <Check /> : <BookmarkPlus />}
              {isSaved ? "Сохранено" : saved ? "Обновить" : "Сохранить"}
            </Button>
          </div>
        </div>
        {panel ? (
          <div className="preset-list" role="group" aria-label="Пресет голоса">
            {panel.presets.map(([label, preset]) => (
              <Button key={label} className="preset" aria-pressed={matches(preset, voice)}
                label={label} tip={`${label} · Высота ${signed(preset.pitch)}${preset.robot ? " · Робот" : ""}`}
                disabled={disabled} onClick={() => changeVoice(preset)}>
                <Preview voice={preset} />
                {label === "Без изменений" ? "Ровный" : label === "Чёткая речь" ? "Речь" : label}
              </Button>
            ))}
          </div>
        ) : (
          <div className="placeholder" role="status">{busy ? "Загрузка пресетов…" : "Пресеты недоступны"}</div>
        )}
      </section>

      {panel ? (
        <Equalizer bands={panel.bands} eq={voice.eq} disabled={disabled}
          onChange={(eq) => changeVoice({ ...voice, eq })} />
      ) : <div className="chart placeholder">{busy ? "Загрузка эквалайзера…" : "Обновите список устройств, чтобы повторить загрузку."}</div>}

      <section className="effects">
        <div className="heading">
          <h2><AudioLines />Эффекты голоса</h2>
          <Tip text="Сравнить с исходным голосом без эквалайзера, сдвига высоты и робота" shortcut="Ctrl+B">
            <span className="end inline">
              <span className="effect-state">{!bypass && !raw ? "Включены" : "Выключены"}</span>
              <Switch label="Эквалайзер и эффекты" checked={!bypass && !raw}
                disabled={busy || raw} onChange={(on) => changeVoice(voice, !on)} />
            </span>
          </Tip>
        </div>
        <div className="effect-controls">
          <Slider label="Высота голоса" hint="Сдвиг в полутонах от −12 до +12" value={voice.pitch}
            display={`${signed(voice.pitch)} ${semitones(voice.pitch)}`} min={-12} max={12} reset={0} disabled={disabled}
            onChange={(pitch) => changeVoice({ ...voice, pitch })} />
          <div className="robot">
            <Bot />Робот
            <Switch label="Робот" checked={voice.robot} disabled={disabled}
              onChange={(robot) => changeVoice({ ...voice, robot })} />
          </div>
        </div>
        <p className="hint">
          {raw ? "Для эффектов выберите «Фильтры» или RNNoise."
            : bypass ? "Эквалайзер и эффекты отключены. Базовая обработка сохранена."
            : voice.pitch !== 0 ? "Сдвиг высоты добавляет до 40 мс задержки."
            : "Эквалайзер и эффекты можно менять во время работы."}
        </p>
      </section>
      <Modal open={confirm} onClose={() => setConfirm(false)} title="Обновить мой пресет?">
        <p>Текущие настройки эквалайзера, высоты и эффекта «Робот» заменят сохранённые на этом компьютере.</p>
        <div className="inline end">
          <Button variant="outline" onClick={() => setConfirm(false)}>Отмена</Button>
          <Button variant="primary" onClick={save}>Обновить</Button>
        </div>
      </Modal>
    </div>
  );
});
