import type { Fleet } from "./types";

const inTauri = "__TAURI_INTERNALS__" in window;

/** The whole fleet as the local daemon sees it. */
export async function fetchFleet(): Promise<Fleet> {
  if (inTauri) {
    const { invoke } = await import("@tauri-apps/api/core");
    return invoke<Fleet>("fleet");
  }
  const res = await fetch("/daemon/v1/fleet");
  const body = await res.json();
  if (!res.ok) throw new Error(body.error ?? `daemon answered ${res.status}`);
  return body as Fleet;
}
