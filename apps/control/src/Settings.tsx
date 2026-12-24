import { useCallback, useEffect, useState } from "react";
import { SetupChecks } from "./Setup";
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
  update_check: boolean;
  tags: string[];
  machine: string;
  file: string;
};
type Asked = { machine: string; name: string; at: string; at_name: string };
type Backup = { path: string; fleet_name: string; machine: string; made_ms: number; events: number; bytes: number };

type Updated = { machine: string; name: string; ok: boolean; detail: string };

/** Which build each machine runs, and a way to bring the others to this one's. */
function Versions({ fleet }: { fleet: Fleet }) {
  const me = fleet.machines.find((m) => m.is_self);
  const [busy, setBusy] = useState(false);
  const [sure, setSure] = useState(false);
  const [rows, setRows] = useState<Updated[] | null>(null);
  const [fail, setFail] = useState("");
  if (!me) return null;
  const behind = fleet.machines.filter((m) => !m.is_self && m.version !== me.version);
  const go = () => {
    setBusy(true);
    setSure(false);
    setFail("");
    post<Updated[]>("/v1/update", { machines: behind.map((m) => m.id) })
      .then(setRows)
      .catch((e) => setFail("Can't update: " + message(e)))
      .finally(() => setBusy(false));
  };
  return (
    <section className="card settings" aria-labelledby="set-version">
      <h2 id="set-version">Wheelhouse version</h2>
      <div className="table-wrap">
        <table>
          <thead>
            <tr>
              <th>Machine</th>
              <th>Build</th>
              <th></th>
            </tr>
          </thead>
          <tbody>
            {fleet.machines.map((m) => (
              <tr key={m.id}>
                <td>{m.name}</td>
                <td>
                  <code>{m.version || "unknown"}</code>
                </td>
                <td>{m.is_self ? "This machine" : m.version === me.version ? "✓ Same as this machine" : m.status === "offline" ? "Differs; offline" : "! Differs from this machine"}</td>
              </tr>
            ))}
          </tbody>
        </table>
      </div>
      {fail && (
        <p className="banner" role="alert">
          <span aria-hidden="true">✕</span> {fail}
        </p>
      )}
      {rows && (
        <ul className="plain">
          {rows.map((r) => (
            <li key={r.machine}>
              <span aria-hidden="true">{r.ok ? "✓" : "✕"}</span> <strong>{r.name}</strong>: {r.detail}
            </li>
          ))}
        </ul>
      )}
      {behind.length === 0 ? (
        <p className="muted">Every machine runs the same build.</p>
      ) : sure ? (
        <p className="actions" role="alertdialog" aria-label="Update the other machines">
          <span>
            Install {me.name}'s build on {behind.map((m) => m.name).join(", ")} and restart their daemons?
          </span>
          <button className="primary" onClick={go}>
            Yes, update
          </button>
          <button onClick={() => setSure(false)}>No</button>
        </p>
      ) : (
        <p className="actions">
          <button className="strong" disabled={busy} onClick={() => setSure(true)}>
            {busy ? "Sending…" : "Update " + behind.map((m) => m.name).join(", ") + " to this machine's build…"}
          </button>
        </p>
      )}
      <p className="muted small">
        This sends {me.name}'s daemon and command-line programs to the other machines, which check them and restart. Agent sessions keep running. It works between machines of the same kind, and it does not replace this desktop app on the other machines: that still needs a rebuild there. After an update a Mac may ask once more to let the daemon use its keychain.
      </p>
    </section>
  );
}

/** Copies of the log on this machine, and a way to make one or read one back. */
function Backups({ machine, act }: { machine: string; act: (what: string, p: Promise<unknown>, ok: string) => Promise<void> }) {
  const [list, setList] = useState<{ folder: string; backups: Backup[] } | null>(null);
  const [dir, setDir] = useState("");
  const [file, setFile] = useState("");
  const [busy, setBusy] = useState(false);
  const load = useCallback(() => {
    get<{ folder: string; backups: Backup[] }>("/v1/backups").then(setList).catch(() => {});
  }, []);
  useEffect(load, [load]);
  const run = (what: string, p: Promise<string>) => {
    setBusy(true);
    let said = "";
    return act(what, p.then((t) => void (said = t)), "").then(() => (setBusy(false), load(), said));
  };
  const [done, setDone] = useState("");
  return (
    <section className="card settings" aria-labelledby="set-backup">
      <h2 id="set-backup">Backups of the log</h2>
      <p className="muted">
        Every machine in the fleet already holds the whole log, so losing one machine loses nothing. A backup file protects against losing all of them, and lets you keep or read the record elsewhere. The file is not encrypted: it holds task, chat and memory text, and no secret values.
      </p>
      {done && (
        <p className="notice" role="status">
          <span aria-hidden="true">✓</span> {done}
        </p>
      )}
      <div className="filters">
        <label className="grow">
          Folder on {machine} to write in
          <input value={dir} onChange={(e) => setDir(e.target.value)} placeholder={list?.folder ?? ""} />
        </label>
        <button
          disabled={busy}
          onClick={() =>
            run("make the backup", post<Backup>("/v1/backups", { path: dir.trim() }).then((b) => "Wrote " + b.events.toLocaleString() + " entries to " + b.path)).then(setDone)
          }
        >
          {busy ? "Working…" : "Back up now"}
        </button>
      </div>
      {list && list.backups.length > 0 && (
        <div className="table-wrap">
          <table>
            <thead>
              <tr>
                <th>Made</th>
                <th className="num">Entries</th>
                <th className="num">Size</th>
                <th>File</th>
                <th></th>
              </tr>
            </thead>
            <tbody>
              {list.backups.map((b) => (
                <tr key={b.path}>
                  <td>{new Date(b.made_ms).toLocaleString()}</td>
                  <td className="num">{b.events.toLocaleString()}</td>
                  <td className="num">{(b.bytes / 1e6).toFixed(1)} MB</td>
                  <td>
                    <code>{b.path}</code>
                  </td>
                  <td>
                    <button onClick={() => setFile(b.path)}>Restore from this</button>
                  </td>
                </tr>
              ))}
            </tbody>
          </table>
        </div>
      )}
      <form
        className="filters"
        onSubmit={(e) => {
          e.preventDefault();
          run(
            "restore",
            post<{ read: number; added: number; rejected: string[] }>("/v1/backups/restore", { path: file.trim() }).then(
              (r) => "Read " + r.read.toLocaleString() + " entries; " + r.added.toLocaleString() + " were missing here and have been added." + (r.rejected.length ? " Refused: " + r.rejected.join("; ") : ""),
            ),
          ).then(setDone);
        }}
      >
        <label className="grow">
          Backup file on {machine} to restore from
          <input value={file} onChange={(e) => setFile(e.target.value)} placeholder="/path/to/wheelhouse-….whlog" />
        </label>
        <button type="submit" disabled={busy || !file.trim()}>
          Restore missing entries
        </button>
      </form>
      <p className="muted small">Restoring only adds entries this machine lacks, and checks each one as if it came from another machine. It never replaces or removes anything. From a terminal: wheelhouse backup, wheelhouse restore FILE.</p>
    </section>
  );
}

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
    return p.then(() => setDone(ok)).catch((e) => setFail(`Can't ${what}: ${message(e)}`)) as Promise<void>;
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

      <SetupChecks />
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
        <h3>New releases</h3>
        <label className="check">
          <input type="checkbox" checked={s.update_check} onChange={(e) => set({ update_check: e.target.checked })} /> Ask GitHub once a day whether a newer Wheelhouse is out
        </label>
        <p className="muted">One request for a public address; nothing about {s.machine} or your fleet is sent, and nothing is installed. When a release is out and a machine runs something older, you get one alert.</p>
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

      <Versions fleet={fleet} />

      <Backups machine={s.machine} act={act} />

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
