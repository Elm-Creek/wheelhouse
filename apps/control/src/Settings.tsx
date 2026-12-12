import { useCallback, useEffect, useState } from "react";
import { get, message, post } from "../../shared/api";
import type { Fleet } from "../../shared/types";

type Machine = {
  repos_dir: string;
  idle_minutes: number;
  idle_cpu: number;
  alert_waiting_minutes: number;
  desktop_notify: boolean;
  notify_kind: string;
  notify_url: string;
  tags: string[];
  machine: string;
  file: string;
};
type Asked = { machine: string; name: string; at: string; at_name: string };

export function Settings({ fleet }: { fleet: Fleet }) {
  const [s, setS] = useState<Machine | null>(null);
  const [asked, setAsked] = useState<Asked[]>([]);
  const [fail, setFail] = useState("");
  const [done, setDone] = useState("");
  const [tag, setTag] = useState("");
  const [push, setPush] = useState({ token: "", user: "" });
  const me = fleet.machines.find((m) => m.is_self);

  const load = useCallback(() => {
    get<Machine>("/v1/settings").then(setS).catch((e) => setFail(message(e)));
    get<Asked[]>("/v1/presence").then(setAsked).catch(() => {});
  }, []);
  useEffect(load, [load]);

  const act = (what: string, p: Promise<unknown>, ok: string) => {
    setFail("");
    setDone("");
    return p.then(() => setDone(ok)).catch((e) => setFail(`Can't ${what}: ${message(e)}`));
  };
  if (!s) return <p className="empty">{fail ? `Can't load the settings: ${fail}` : "Loading…"}</p>;
  const set = (patch: Partial<Machine>) => setS({ ...s, ...patch });
  const tags = (add: string[], remove: string[]) =>
    act("change the tags", post<{ tags: string[] }>("/v1/machine/tags", { add, remove }).then((r) => set({ tags: r.tags })), "Tags changed.");

  return (
    <>
      {fail && (
        <p className="banner" role="alert">
          <span aria-hidden="true">✕</span> {fail}
        </p>
      )}
      {done && (
        <p className="notice" role="status">
          <span aria-hidden="true">✓</span> {done}
        </p>
      )}

      <section className="card settings" aria-labelledby="set-confirm">
        <h2 id="set-confirm">Where you confirm it is you</h2>
        <p className="muted">Deleting a task, approving a note, copying a key and other actions only you may take ask for your fingerprint or password. A machine you never sit at can ask on this one instead.</p>
        {asked.map((a) => (
          <div className="settings-row" key={a.machine}>
            <span>
              <strong>{a.name}</strong> asks on {a.at === a.machine ? "its own screen" : a.at_name}
            </span>
            {a.machine !== fleet.self_id &&
              (a.at === fleet.self_id ? (
                <button onClick={() => act(`change where ${a.name} asks`, post("/v1/presence", { machine: a.machine, here: false }).then(load), `${a.name} asks on its own screen again.`)}>Ask on {a.name} again</button>
              ) : (
                <button onClick={() => act(`change where ${a.name} asks`, post("/v1/presence", { machine: a.machine, here: true }).then(load), `${a.name}'s questions are now asked here, on ${me?.name}.`)}>Ask here, on {me?.name}</button>
              ))}
          </div>
        ))}
      </section>

      <form
        className="card settings"
        aria-labelledby="set-machine"
        onSubmit={(e) => {
          e.preventDefault();
          act("save the settings", post("/v1/settings", s), `Saved. The daemon on ${s.machine} is restarting to use them; this page reconnects in a few seconds.`);
        }}
      >
        <h2 id="set-machine">This machine, {s.machine}</h2>
        <p className="muted">
          These apply to {s.machine} only; open Wheelhouse on another machine to change its own. They are kept in <code>{s.file}</code>.
        </p>
        <label>
          Folder that holds your repositories
          <input value={s.repos_dir} onChange={(e) => set({ repos_dir: e.target.value })} required />
        </label>
        <div className="filters">
          <label>
            Take idle work after this many quiet minutes
            <input type="number" min={1} value={s.idle_minutes} onChange={(e) => set({ idle_minutes: Number(e.target.value) })} />
          </label>
          <label>
            …and only below this processor use (%)
            <input type="number" min={1} max={100} value={s.idle_cpu} onChange={(e) => set({ idle_cpu: Number(e.target.value) })} />
          </label>
          <label>
            Alert when a session has waited on you this many minutes
            <input type="number" min={1} value={s.alert_waiting_minutes} onChange={(e) => set({ alert_waiting_minutes: Number(e.target.value) })} />
          </label>
        </div>
        <h3>Notifications</h3>
        <label className="check">
          <input type="checkbox" checked={s.desktop_notify} onChange={(e) => set({ desktop_notify: e.target.checked })} /> Show alerts as notifications on {s.machine}'s screen
        </label>
        <div className="filters">
          <label>
            Also send alerts to
            <select value={s.notify_kind} onChange={(e) => set({ notify_kind: e.target.value })}>
              <option value="">Nowhere else</option>
              <option value="ntfy">ntfy</option>
              <option value="pushover">Pushover</option>
              <option value="webhook">A webhook</option>
            </select>
          </label>
          {(s.notify_kind === "ntfy" || s.notify_kind === "webhook") && (
            <label className="grow">
              Address (https)
              <input type="url" value={s.notify_url} onChange={(e) => set({ notify_url: e.target.value })} placeholder="https://ntfy.sh/your-topic" required />
            </label>
          )}
        </div>
        <div className="actions">
          <button type="submit">Save and restart the daemon</button>
          <button type="button" onClick={() => act("send a test", post<{ sent: boolean }>("/v1/notify/test").then((r) => { if (!r.sent) throw new Error("no channel is set up; save one first"); }), "Test notification sent.")}>
            Send a test notification
          </button>
        </div>
      </form>

      {s.notify_kind === "pushover" && (
        <form
          className="card settings"
          aria-labelledby="set-push"
          onSubmit={(e) => {
            e.preventDefault();
            act("store the keys", post("/v1/notify/pushover", push).then(() => setPush({ token: "", user: "" })), "Pushover keys stored in this machine's keychain.");
          }}
        >
          <h2 id="set-push">Pushover keys</h2>
          <p className="muted">Kept in this machine's keychain, never in the log and never shown again.</p>
          <div className="filters">
            <label>
              Application token
              <input type="password" value={push.token} onChange={(e) => setPush({ ...push, token: e.target.value })} required autoComplete="off" />
            </label>
            <label>
              User key
              <input type="password" value={push.user} onChange={(e) => setPush({ ...push, user: e.target.value })} required autoComplete="off" />
            </label>
            <button type="submit">Store keys</button>
          </div>
        </form>
      )}

      <section className="card settings" aria-labelledby="set-tags">
        <h2 id="set-tags">Role tags for {s.machine}</h2>
        <p className="muted">A tag says what this machine is for, such as local-llm or preview-host. Tasks and jobs can ask for a tag.</p>
        <div className="tags">
          {s.tags.map((t) => (
            <span className="tag" key={t}>
              {t}{" "}
              <button className="quiet" aria-label={`Remove the tag ${t}`} onClick={() => tags([], [t])}>
                ✕
              </button>
            </span>
          ))}
          {s.tags.length === 0 && <span className="muted">No tags.</span>}
        </div>
        <form
          className="filters"
          onSubmit={(e) => {
            e.preventDefault();
            if (tag.trim()) tags([tag.trim()], []).then(() => setTag(""));
          }}
        >
          <label>
            New tag
            <input value={tag} onChange={(e) => setTag(e.target.value)} />
          </label>
          <button type="submit" disabled={!tag.trim()}>
            Add tag
          </button>
        </form>
      </section>
    </>
  );
}
