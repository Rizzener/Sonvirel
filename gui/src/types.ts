export type Device = {
  id: string;
  name: string;
  isDefault: boolean;
  isCable: boolean;
  isPrimaryCable: boolean;
  isLoopback: boolean;
};

export type Devices = {
  inputs: Device[];
  outputs: Device[];
  hasCable: boolean;
  defaultInput: string | null;
  defaultOutput: string | null;
};

export type EngineSnapshot = {
  running: boolean;
  muted: boolean;
  capturePaused: boolean;
  captureOnline: boolean;
  renderOnline: boolean;
  captureDesc: string;
  renderDesc: string;
  inputRmsDb: number;
  inputPeakDb: number;
  outputRmsDb: number;
  outputPeakDb: number;
  queueMs: number;
  targetMs: number;
  ratioPpm: number;
  procP50Ms: number;
  procP99Ms: number;
  procMaxMs: number;
  capturedFrames: number;
  processedFrames: number;
  renderedFrames: number;
  droppedCapture: number;
  droppedOutput: number;
  underruns: number;
  overruns: number;
  discontinuities: number;
  captureRestarts: number;
  renderRestarts: number;
  flushes: number;
  elapsedSecs: number;
  cpuPercent: number;
  ramMib: number;
};

export type LogKind = "info" | "warning" | "error";

export type LogEvent = {
  kind: LogKind;
  text: string;
};

export type LogEntry = LogEvent & {
  id: number;
  time: string;
};

export type Voice = {
  eq: number[];
  pitch: number;
  robot: boolean;
};

export type VoicePanel = {
  bands: number[];
  presets: [string, Voice][];
};

export type StartRequest = {
  voice: Voice;
  input: string;
  output: string;
  mode: string;
  targetMs: number;
  periodMs: number | null;
  volumeDb: number;
  cleanup: number;
  warmth: number;
  softness: number;
  evenness: number;
  channel: string;
  force: boolean;
};
