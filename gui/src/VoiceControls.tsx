import { useEffect, useState } from "react";
import { api } from "./api";
import type { Voice, VoicePanel } from "./types";

export const flat: Voice = { eq: Array(10).fill(0), pitch: 0, robot: false };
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

type Props = {
  voice: Voice;
  raw: boolean;
  running: boolean;
  busy: boolean;
  bypass: boolean;
  onChange: (voice: Voice, bypass: boolean) => void;
  onError: (message: string) => void;
};

const signed = (n: number) => (n > 0 ? "+" : "") + n;

export function VoiceControls({ voice, raw, running, busy, bypass, onChange, onError }: Props) {
  const [panel, setPanel] = useState<VoicePanel | null>(null);
  const [saved, setSaved] = useState(readSaved);
  useEffect(() => {
    void api.voicePanel().then(setPanel).catch((e) => onError(String(e)));
  }, [onError]);

  const presets: VoicePanel["presets"] = [...(panel?.presets ?? [])];
  if (saved) presets.push(["Мой пресет", saved]);
  const selected = presets.findIndex(([, v]) =>
    v.pitch === voice.pitch && v.robot === voice.robot &&
    v.eq.every((db, i) => db === voice.eq[i]),
  );

  function save() {
    try {
      localStorage.setItem(storageKey, JSON.stringify(voice));
      setSaved(voice);
    } catch {
      onError("Не удалось сохранить пресет на этом компьютере.");
    }
  }

  function adjust(index: number, db: number) {
    const eq = [...voice.eq];
    eq[index] = db;
    onChange({ ...voice, eq }, false);
  }

  return (
    <section className="panel voice">
      <div className="voice-head">
        <h2>Эквалайзер и голос</h2>
        <button type="button" className="btn" aria-pressed={bypass}
          disabled={busy || raw} onClick={() => onChange(voice, !bypass)}>
          {bypass ? "Вернуть эффекты" : "Сравнить без эффектов"}
        </button>
      </div>
      <fieldset disabled={busy || raw || bypass || !panel}>
        <div className="voice-row">
          <select aria-label="Пресет голоса" value={selected}
            onChange={(e) => onChange(presets[Number(e.target.value)][1], false)}>
            <option value={-1} disabled>Вручную</option>
            {presets.map(([label], i) => <option key={label} value={i}>{label}</option>)}
          </select>
          <button type="button" className="btn" onClick={save} disabled={voice === saved}>
            {saved ? "Обновить мой пресет" : "Сохранить как мой"}
          </button>
        </div>
        <div className="eq-bands">
          {panel?.bands.map((hz, i) => (
            <label key={hz} title={hz + " Гц · Двойной щелчок для сброса"}>
              <b>{signed(voice.eq[i])}</b>
              <input type="range" min={-12} max={12} step={0.5}
                aria-label={hz + " Гц"} aria-valuetext={signed(voice.eq[i]) + " дБ"}
                value={voice.eq[i]} onDoubleClick={() => adjust(i, 0)}
                onChange={(e) => adjust(i, Number(e.target.value))} />
              <span>{hz >= 1000 ? hz / 1000 + "к" : hz}</span>
            </label>
          ))}
        </div>
        <div className="voice-row">
          <span>Гц · ±12 дБ</span>
          <button type="button" className="link" onClick={() => onChange({ ...voice, eq: flat.eq }, false)}>
            Сбросить полосы
          </button>
        </div>
        <div className="voice-row effects">
          <label className="knob">
            <span className="knob-head">Высота в полутонах <b>{signed(voice.pitch)}</b></span>
            <input type="range" min={-12} max={12} value={voice.pitch}
              onDoubleClick={() => onChange({ ...voice, pitch: 0 }, false)}
              onChange={(e) => onChange({ ...voice, pitch: Number(e.target.value) }, false)} />
          </label>
          <label><input type="checkbox" checked={voice.robot}
            onChange={(e) => onChange({ ...voice, robot: e.target.checked }, false)} /> Робот</label>
        </div>
      </fieldset>
      <p className="hint">
        {raw ? "Для эффектов выберите «Фильтры» или RNNoise."
          : bypass ? "Эквалайзер и эффекты отключены. Базовая обработка сохранена."
          : running ? "Изменения слышны сразу." : "Настройки можно менять во время работы."}
        {!raw && !bypass && voice.pitch !== 0 && " Сдвиг высоты добавляет задержку до 40 мс."}
      </p>
    </section>
  );
}
