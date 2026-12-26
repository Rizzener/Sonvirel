import { useEffect, useRef, useState } from "react";
import {
  Activity, Cable, Check, CircleAlert, Copy, Cpu, Gauge, ListFilter, Logs, MemoryStick,
  Mic, Search, Timer, Trash2, Volume2,
} from "lucide-react";
import { Actions, Button, Segments } from "./ui";
import type { EngineSnapshot, LogEntry } from "./types";

function count(n: number) {
  return n.toLocaleString("ru-RU");
}

export function Monitor({ data }: { data: EngineSnapshot | null }) {
  const d = data;
  const problems = d && (d.droppedCapture + d.droppedOutput + d.underruns + d.overruns
    + d.discontinuities > 0 || !d.captureOnline || !d.renderOnline);
  const metrics = [
    { label: "Очередь вывода", icon: Gauge, value: d && `${d.queueMs.toFixed(1)} мс`,
      note: d && `Цель ${d.targetMs.toFixed(1)} мс`,
      warn: d && d.targetMs > 0 && d.queueMs > d.targetMs * 1.35 },
    { label: "Обработка p99", icon: Timer, value: d && `${d.procP99Ms.toFixed(2)} мс`,
      note: d && `p50 ${d.procP50Ms.toFixed(2)} · max ${d.procMaxMs.toFixed(2)} мс`,
      warn: d && d.procP99Ms > 5 },
    { label: "Загрузка CPU", icon: Cpu, value: d && `${d.cpuPercent.toFixed(2)}%`,
      note: "Процесс Sonvirel", warn: d && d.cpuPercent > 25 },
    { label: "Память", icon: MemoryStick, value: d && `${d.ramMib.toFixed(1)} МиБ`,
      note: "Частный рабочий набор" },
  ];
  const counters = [
    ["Потери на входе", d?.droppedCapture],
    ["Потери на выходе", d?.droppedOutput],
    ["Недозаполнения", d?.underruns],
    ["Переполнения", d?.overruns],
    ["Сбои", d?.discontinuities],
  ] as const;
  const frames = [
    ["Захвачено кадров", d?.capturedFrames],
    ["Обработано кадров", d?.processedFrames],
    ["Выведено кадров", d?.renderedFrames],
    ["Сбросы очереди", d?.flushes],
  ] as const;

  return (
    <div className="monitor">
      <section className="panel metrics">
        {metrics.map(({ label, icon: Icon, value, note, warn }) => (
          <div key={label}>
            <h3><Icon />{label}</h3>
            <strong className={warn ? "warn" : ""}>{value ?? "—"}</strong>
            <small>{note}</small>
          </div>
        ))}
      </section>
      <section className="panel detail">
        <div className="heading">
          <h2><Activity />Состояние тракта</h2>
          <span className={`end inline ${!d ? "" : problems ? "warn" : "good"}`}>
            <i className="dot" />
            {!d ? "Запустите обработку для просмотра данных" : problems ? "Есть замечания" : "Без потерь"}
          </span>
        </div>
        <div className="counter-grid">
          <div>
            {counters.map(([label, value]) => (
              <div key={label} className="row">
                {label}<b className={value ? "bad" : ""}>{value === undefined ? "—" : count(value)}</b>
              </div>
            ))}
          </div>
          <div>
            {frames.map(([label, value]) => (
              <div key={label} className="row">{label}<b>{value === undefined ? "—" : count(value)}</b></div>
            ))}
            <div className="row">Переоткрытия входа / выхода
              <b>{d ? `${d.captureRestarts} / ${d.renderRestarts}` : "—"}</b>
            </div>
          </div>
        </div>
      </section>
      <section className="panel detail">
        <div className="heading">
          <h2><Cable />Устройства</h2>
          <span className="end">Дрейф {d ? `${d.ratioPpm > 0 ? "+" : ""}${d.ratioPpm} ppm` : "—"}</span>
        </div>
        {[
          { label: "Вход", icon: Mic, online: d?.captureOnline, desc: d?.captureDesc },
          { label: "Выход", icon: Volume2, online: d?.renderOnline, desc: d?.renderDesc },
        ].map(({ label, icon: Icon, online, desc }) => (
          <div className="row route-info" key={label}>
            <span className="inline"><Icon />{label}</span>
            <span>{desc || "Не открыт"}</span>
            <span className={!d ? "" : online ? "good" : "warn"}>
              {!d ? "—" : online ? "Подключён" : "Отключён"}
            </span>
          </div>
        ))}
      </section>
    </div>
  );
}

const filters = [
  { id: "all", label: "Все" }, { id: "warning", label: "Предупреждения" }, { id: "error", label: "Ошибки" },
];
const kinds = { info: "Событие", warning: "Внимание", error: "Ошибка" };

export function Journal({ logs, clear, report }: {
  logs: LogEntry[];
  clear: () => void;
  report: (error: unknown) => void;
}) {
  const [filter, setFilter] = useState("all");
  const [query, setQuery] = useState("");
  const [copied, setCopied] = useState(false);
  const ref = useRef<HTMLDivElement>(null);
  const atBottom = useRef(true);
  const entries = logs.filter((log) => (filter === "all" || log.kind === filter)
    && log.text.toLowerCase().includes(query.trim().toLowerCase()));

  useEffect(() => {
    if (atBottom.current && ref.current) ref.current.scrollTop = ref.current.scrollHeight;
  }, [logs, filter, query]);

  useEffect(() => {
    if (!copied) return;
    const timeout = setTimeout(() => setCopied(false), 1600);
    return () => clearTimeout(timeout);
  }, [copied]);

  async function copy(items: LogEntry[]) {
    try {
      await navigator.clipboard.writeText(items.map((item) =>
        `${item.time} [${kinds[item.kind]}] ${item.text}`).join("\n"));
      setCopied(true);
    } catch {
      report("Не удалось скопировать журнал в буфер обмена.");
    }
  }

  return (
    <section className="panel journal">
      <div className="heading">
        <h2><Logs />Журнал событий</h2>
        <span className="count">{logs.length}</span>
        <Button className="end text-button" onClick={() => copy(entries)} disabled={!entries.length}>
          {copied ? <Check /> : <Copy />}{copied ? "Скопировано" : "Копировать"}
        </Button>
        <Button className="text-button" onClick={clear} disabled={!logs.length}><Trash2 />Очистить</Button>
      </div>
      <div className="filters">
        <label className="search"><Search />
          <input type="search" placeholder="Поиск по журналу" aria-label="Поиск по журналу"
            value={query} onChange={(e) => setQuery(e.target.value)} />
        </label>
        <Segments label="Тип события" items={filters} value={filter} onChange={setFilter} />
      </div>
      <div className="entries" ref={ref} role="log" onScroll={(e) => {
        const { scrollHeight, scrollTop, clientHeight } = e.currentTarget;
        atBottom.current = scrollHeight - scrollTop - clientHeight < 16;
      }}>
        {!entries.length && (
          <div className="empty">
            {logs.length ? <ListFilter /> : <Logs />}
            <h3>{logs.length ? "Совпадений нет" : "В журнале пока нет событий"}</h3>
            {logs.length > 0 && <Button variant="outline" onClick={() => { setFilter("all"); setQuery(""); }}>Сбросить фильтры</Button>}
          </div>
        )}
        {entries.map((item) => (
          <Actions key={item.id} items={[
            { label: "Копировать событие", icon: <Copy />, onClick: () => copy([item]) },
            { label: "Копировать видимые события", icon: <Logs />, onClick: () => copy(entries) },
          ]}>
            <div className="entry">
              <time>{item.time}</time>
              <span className={item.kind === "error" ? "bad" : item.kind === "warning" ? "warn" : ""}>
                {item.kind !== "info" && <CircleAlert />}{kinds[item.kind]}
              </span>
              <span>{item.text}</span>
            </div>
          </Actions>
        ))}
      </div>
    </section>
  );
}
