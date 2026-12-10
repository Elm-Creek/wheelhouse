// How a page reaches the local daemon. In the desktop apps every call goes
// through one Tauri command, which talks to the daemon's Unix socket. Under
// `pnpm dev` in a plain browser the dev server forwards /daemon/* instead.

const inTauri = "__TAURI_INTERNALS__" in window;

export async function daemon<T>(method: "GET" | "POST" | "DELETE", path: string, body?: unknown): Promise<T> {
  if (inTauri) {
    const { invoke } = await import("@tauri-apps/api/core");
    return invoke<T>("daemon", { method, path, body: body ?? null });
  }
  const res = await fetch(`/daemon${path}`, {
    method,
    headers: { "content-type": "application/json" },
    body: body === undefined ? undefined : JSON.stringify(body),
  });
  const data = await res.json();
  if (!res.ok) throw new Error(data.error ?? `daemon answered ${res.status}`);
  return data as T;
}

export const get = <T,>(path: string) => daemon<T>("GET", path);
export const post = <T,>(path: string, body: unknown = {}) => daemon<T>("POST", path, body);

export function message(e: unknown): string {
  return e instanceof Error ? e.message : String(e);
}
