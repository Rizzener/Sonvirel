import { invoke } from "@tauri-apps/api/core";
import type {
  Devices,
  EngineSnapshot,
  StartRequest,
  Voice,
  VoicePanel,
} from "./types";

async function call<T>(command: string, args?: Record<string, unknown>): Promise<T> {
  try {
    return await invoke<T>(command, args);
  } catch (error) {
    if (error instanceof Error) throw error;
    throw new Error(String(error));
  }
}

export const api = {
  voicePanel: () => call<VoicePanel>("voice_panel"),
  setVoice: (voice: Voice) => call<void>("set_voice", { voice }),
  listDevices: () => call<Devices>("list_devices"),
  installUsbip: () => call<void>("install_usbip"),
  start: (request: StartRequest) => call<EngineSnapshot>("start_engine", { request }),
  stop: () => call<void>("stop_engine"),
  setMuted: (muted: boolean) => call<EngineSnapshot>("set_muted", { muted }),
  setPause: (paused: boolean) => call<EngineSnapshot>("set_pause", { paused }),
  status: () => call<EngineSnapshot | null>("get_status"),
};
