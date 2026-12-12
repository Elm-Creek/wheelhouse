import { Fragment, useCallback, useEffect, useMemo, useState } from "react";
import { get, message, post } from "../../shared/api";
import { ago } from "../../shared/format";
import type { DriftRow, DriftView, FileDiff, KeyRow, KeysView, Port, Preview } from "../../shared/types";

function usePoll<T>(path: string, everyMs: number): { data: T | null; error: string; reload: () => void } {
  const [data, setData] = useState<T | null>(null);
  const [error, setError] = useState("");
  const reload = useCallback(() => {
    get<T>(path)
      .then((d) => (setData(d), setError("")))
      .catch((e) => setError(message(e)));
  }, [path]);
  useEffect(() => {
    reload();
    const t = setInterval(reload, everyMs);
    return () => clearInterval(t);
  }, [reload, everyMs]);
  return { data, error, reload };
}

function Problem({ text }: { text: string }) {
  return text ? (
    <p className="banner" role="alert">
      <span aria-hidden="true">✕</span> {text}
    </p>
  ) : null;
}

function Done({ text, onClose }: { text: string; onClose: () => void }) {
  return text ? (
    <p className="notice" role="status">
      <span aria-hidden="true">✓</span> {text}
      <button className="quiet" onClick={onClose}>
        Dismiss
      </button>
    </p>
  ) : null;
}

// What the filter calls each kind, where one item's label would read oddly for many.
const KIND_PLURAL: Record<string, string> = { skill: "Skills", hook: "Hooks", command: "Commands", subagent: "Subagents", mcp: "MCP servers", settings: "Settings", instructions: "Instructions" };
const KIND_LABEL: Record<string, string> = { skill: "Skill", hook: "Hook", command: "Command", subagent: "Subagent", mcp: "MCP server", settings: "Settings", instructions: "Instructions" };

/** Letters for distinct versions: machines showing the same letter hold the same content. */
function letters(row: DriftRow): string[] {
  const seen: string[] = [];
  return row.cells.map((c) => {
    if (!c.hash) return "";
    let i = seen.indexOf(c.hash);
    if (i < 0) i = seen.push(c.hash) - 1;
    return String.fromCharCode(65 + Math.min(i, 25));
  });
}

function DiffView({ row, view, onClose }: { row: DriftRow; view: DriftView; onClose: () => void }) {
  const have = row.cells.filter((c) => c.hash);
  const versions = letters(row);
  const first = have[0]?.machine ?? "";
  const other = row.cells.find((c, i) => c.hash && versions[i] !== versions[row.cells.indexOf(have[0])])?.machine ?? row.cells.find((c) => c.machine !== first)?.machine ?? "";
  const [a, setA] = useState(first);
  const [b, setB] = useState(other);
  const [files, setFiles] = useState<FileDiff[] | null>(null);
  const [error, setError] = useState("");
  const name = (id: string) => view.machines.find((m) => m.id === id)?.name ?? id.slice(0, 8);
  useEffect(() => {
    if (!a || !b || a === b) return;
    setFiles(null);
    get<FileDiff[]>(`/v1/drift/diff?key=${encodeURIComponent(row.key)}&a=${a}&b=${b}`)
      .then((f) => (setFiles(f), setError("")))
      .catch((e) => setError(message(e)));
  }, [row.key, a, b]);
  const pick = (value: string, set: (v: string) => void, label: string) => (
    <label>
      {label}{" "}
      <select value={value} onChange={(e) => set(e.target.value)}>
        {row.cells.map((c) => (
          <option key={c.machine} value={c.machine}>
            {name(c.machine)}
            {c.hash ? "" : " (does not have it)"}
          </option>
        ))}
      </select>
    </label>
  );
  return (
    <div className="diff-panel">
      <div className="filters">
        {pick(a, setA, "Compare")}
        {pick(b, setB, "with")}
        <button onClick={onClose}>Close</button>
      </div>
      <Problem text={error} />
      {a === b && <p className="muted">Pick two different machines.</p>}
      {files?.length === 0 && <p className="muted">These two copies are the same.</p>}
      {files?.map((f) => (
        <div key={f.path}>
          <h4>
            {f.path || row.name} <span className="muted">· {f.state}</span>
          </h4>
          <pre className="diff">
            {f.diff.split("\n").map((l, i) => (
              <span key={i} className={l.startsWith("+") && !l.startsWith("+++") ? "add" : l.startsWith("-") && !l.startsWith("---") ? "del" : l.startsWith("@@") ? "hunk" : ""}>
                {l}
                {"\n"}
              </span>
            ))}
          </pre>
        </div>
      ))}
      {(row.kind === "mcp" || row.kind === "settings") && <p className="muted">Values inside “env” and “headers” are hidden here. A difference in one of them still counts as a difference.</p>}
    </div>
  );
}

export function Drift() {
  const { data, error, reload } = usePoll<DriftView>("/v1/drift", 4000);
  const [all, setAll] = useState(false);
  // Which kind of item the table shows: "" for every kind.
  const [kind, setKind] = useState("");
  const [open, setOpen] = useState("");
  const [confirm, setConfirm] = useState<{ key: string; from: string } | null>(null);
  const [fail, setFail] = useState("");
  const [done, setDone] = useState("");
  const [busy, setBusy] = useState(false);
  if (!data) return <Problem text={error && `Can't load the drift report: ${error}`} />;
  const shown = data.machines.filter((m) => m.reported);
  const name = (id: string) => data.machines.find((m) => m.id === id)?.name ?? id.slice(0, 8);
  const act = (what: string, run: () => Promise<unknown>, ok: string) => {
    setBusy(true);
    run()
      .then(() => (setDone(ok), setFail(""), reload()))
      .catch((e) => setFail(`Can't ${what}: ${message(e)}`))
      .finally(() => (setBusy(false), setConfirm(null)));
  };
  const copy = (key: string, from: string) =>
    act(
      "copy it",
      () =>
        post<{ copied: string[]; failed: string[] }>("/v1/drift/copy", { key, from, to: [] }).then((r) => {
          if (r.failed.length) throw new Error(r.failed.join("; "));
        }),
      `Copied ${name(from)}'s version to the other machines. What it replaced is kept on each machine.`,
    );
  const listed = data.rows.filter((r) => all || r.status !== "same" || r.in_profile || r.conflict);
  const kinds = Object.keys(KIND_PLURAL).filter((k) => data.rows.some((r) => r.kind === k)).concat([...new Set(data.rows.map((r) => r.kind))].filter((k) => !(k in KIND_PLURAL)));
  const only = kinds.includes(kind) ? kind : "";
  const rows = listed.filter((r) => !only || r.kind === only);
  const differing = data.rows.filter((r) => r.status !== "same").length;
  return (
    <>
      <Problem text={error && `Can't refresh: ${error}`} />
      <Problem text={fail} />
      <Done text={done} onClose={() => setDone("")} />
      <div className="section-head">
        <h2>
          {differing === 0 ? "Every machine matches" : `${differing} ${differing === 1 ? "item differs" : "items differ"}`} <span className="muted">of {data.rows.length}</span>
        </h2>
        <label className="check">
          <input type="checkbox" checked={all} onChange={(e) => setAll(e.target.checked)} /> Also show items that match
        </label>
      </div>
      <div className="chips" role="group" aria-label="Show only">
        <button aria-pressed={only === ""} onClick={() => setKind("")}>
          All <span className="muted">{listed.length}</span>
        </button>
        {kinds.map((k) => (
          <button key={k} aria-pressed={only === k} onClick={() => setKind(k)}>
            {KIND_PLURAL[k] ?? k} <span className="muted">{listed.filter((r) => r.kind === k).length}</span>
          </button>
        ))}
      </div>
      {data.machines.some((m) => !m.reported) && <p className="muted">Not reported yet: {data.machines.filter((m) => !m.reported).map((m) => m.name).join(", ")}.</p>}
      <div className="table-wrap card">
        <table className="matrix">
          <thead>
            <tr>
              <th>Item</th>
              <th>State</th>
              {shown.map((m) => (
                <th key={m.id}>
                  {m.name}
                  {!m.online && <span className="muted"> (offline)</span>}
                </th>
              ))}
              <th>
                <span className="visually-hidden">Actions</span>
              </th>
            </tr>
          </thead>
          <tbody>
            {rows.map((r) => {
              const v = letters(r);
              return (
                <Fragment key={r.key}>
                  <tr>
                    <td>
                      <strong>{r.name}</strong>
                      <div className="muted">
                        {KIND_LABEL[r.kind] ?? r.kind} · {r.agent}
                        {r.in_profile && " · kept in step"}
                      </div>
                      {r.conflict && (
                        <div className="status state-failed">
                          <span aria-hidden="true">✕</span> Not synced: {r.conflict}
                        </div>
                      )}
                    </td>
                    <td>
                      {r.status === "differs" ? (
                        <span className="status state-waiting">
                          <span aria-hidden="true">!</span> Differs
                        </span>
                      ) : r.status === "missing" ? (
                        <span className="status state-idle">
                          <span aria-hidden="true">○</span> Missing somewhere
                        </span>
                      ) : (
                        <span className="status state-done">
                          <span aria-hidden="true">✓</span> Same
                        </span>
                      )}
                    </td>
                    {r.cells.map((c, i) => (
                      <td key={c.machine} title={c.hash ? `Content ${c.hash}, changed ${ago(data.now_ms - c.modified_ms)} ago` : "Not on this machine"}>
                        {c.hash ? (
                          <>
                            <span className={`version ${r.status === "differs" ? `v${Math.min(v[i].charCodeAt(0) - 65, 3)}` : ""}`}>{r.status === "differs" ? `Version ${v[i]}` : "Present"}</span>
                            {r.standard === c.machine && <span className="tag">standard</span>}
                            <div className="muted">
                              changed {ago(data.now_ms - c.modified_ms)} ago
                              {r.kind === "skill" && ` · used ${c.uses}× in 30 days`}
                            </div>
                            {r.copyable && r.status !== "same" && (
                              <button disabled={busy} onClick={() => setConfirm({ key: r.key, from: c.machine })}>
                                {r.status === "differs" ? "Copy this version to the others" : "Copy to the others"}
                              </button>
                            )}
                            {r.copyable && r.status === "differs" && r.standard !== c.machine && (
                              <button className="quiet" disabled={busy} onClick={() => act("mark the standard", () => post("/v1/drift/standard", { key: r.key, machine: c.machine }), `${name(c.machine)}'s copy of ${r.name} is marked as the standard.`)}>
                                Mark as the standard
                              </button>
                            )}
                          </>
                        ) : (
                          <span className="muted">– none</span>
                        )}
                      </td>
                    ))}
                    <td className="row-actions">
                      {r.status !== "same" && <button onClick={() => setOpen(open === r.key ? "" : r.key)}>{open === r.key ? "Hide difference" : "See difference"}</button>}
                      {r.copyable && (
                        <button className="quiet" disabled={busy} onClick={() => act("change the sync profile", () => post("/v1/drift/profile", { key: r.key, on: !r.in_profile }), r.in_profile ? `${r.name} is no longer kept in step.` : `${r.name} will be kept identical on every machine.`)}>
                          {r.in_profile ? "Stop keeping in step" : "Keep in step"}
                        </button>
                      )}
                      {!r.copyable && r.status !== "same" && <span className="muted">Change by hand: holds paths or credentials particular to a machine.</span>}
                    </td>
                  </tr>
                  {confirm?.key === r.key && (
                    <tr className="confirm-row">
                      <td colSpan={shown.length + 3}>
                        Copy {r.name} from {name(confirm.from)} to {shown.filter((m) => m.id !== confirm.from).map((m) => m.name).join(" and ")}?
                        {r.status === "differs" && " The copy it replaces is kept in that machine's data folder."}{" "}
                        <button className="primary" disabled={busy} onClick={() => copy(confirm.key, confirm.from)}>
                          Yes
                        </button>{" "}
                        <button onClick={() => setConfirm(null)}>No</button>
                      </td>
                    </tr>
                  )}
                  {open === r.key && (
                    <tr>
                      <td colSpan={shown.length + 3}>
                        <DiffView row={r} view={data} onClose={() => setOpen("")} />
                      </td>
                    </tr>
                  )}
                </Fragment>
              );
            })}
            {rows.length === 0 && (
              <tr>
                <td colSpan={shown.length + 3} className="empty">
                  Skills, hooks, commands, subagents, MCP servers, settings and instruction files are the same on every machine.
                </td>
              </tr>
            )}
          </tbody>
        </table>
      </div>
      <h2>Versions</h2>
      <div className="table-wrap card">
        <table className="matrix">
          <thead>
            <tr>
              <th>Tool</th>
              {shown.map((m) => (
                <th key={m.id}>{m.name}</th>
              ))}
              <th>State</th>
            </tr>
          </thead>
          <tbody>
            {data.versions.map((t) => (
              <tr key={t.tool}>
                <td>{t.tool}</td>
                {t.cells.map((c, i) => (
                  <td key={i}>{c || <span className="muted">– not installed</span>}</td>
                ))}
                <td>
                  {t.differs ? (
                    <span className="status state-waiting">
                      <span aria-hidden="true">!</span> Differs
                    </span>
                  ) : (
                    <span className="status state-done">
                      <span aria-hidden="true">✓</span> Same
                    </span>
                  )}
                </td>
              </tr>
            ))}
          </tbody>
        </table>
      </div>
    </>
  );
}

const KEY_KIND: Record<string, string> = { env: "Shell profile", dotenv: ".env entry", login: "Login", ssh: "SSH key", cloud: "Cloud profile" };

export function Keys() {
  const { data, error, reload } = usePoll<KeysView>("/v1/keys", 6000);
  const [kind, setKind] = useState("");
  const [q, setQ] = useState("");
  const [confirm, setConfirm] = useState<{ row: KeyRow; from: number; to: number } | null>(null);
  const [fail, setFail] = useState("");
  const [done, setDone] = useState("");
  const [busy, setBusy] = useState(false);
  const rows = useMemo(() => (data?.rows ?? []).filter((r) => (!kind || r.kind === kind) && (!q || `${r.name} ${r.location}`.toLowerCase().includes(q.toLowerCase()))), [data, kind, q]);
  if (!data) return <Problem text={error && `Can't load the keys inventory: ${error}`} />;
  const shown = data.machines.filter((m) => m.reported);
  const copy = () => {
    if (!confirm) return;
    const { row, from, to } = confirm;
    setBusy(true);
    post("/v1/keys/copy", { id: row.cells[from].id, from: shown[from].id, to: shown[to].id })
      .then(() => (setDone(`Copied ${row.name} from ${shown[from].name} to ${shown[to].name}. The timeline records that it happened, not the value.`), setFail(""), reload()))
      .catch((e) => setFail(`Can't copy ${row.name}: ${message(e)}`))
      .finally(() => (setBusy(false), setConfirm(null)));
  };
  return (
    <>
      <Problem text={error && `Can't refresh: ${error}`} />
      <Problem text={fail} />
      <Done text={done} onClose={() => setDone("")} />
      <div className="section-head">
        <h2>What exists where</h2>
        <div className="filters">
          <label>
            Kind{" "}
            <select value={kind} onChange={(e) => setKind(e.target.value)}>
              <option value="">All</option>
              {Object.entries(KEY_KIND).map(([k, v]) => (
                <option key={k} value={k}>
                  {v}
                </option>
              ))}
            </select>
          </label>
          <label>
            Find <input type="search" value={q} onChange={(e) => setQ(e.target.value)} placeholder="name or place" />
          </label>
        </div>
      </div>
      <p className="muted">Values are never read into the log, synced or shown. The eight characters are a fingerprint: the same fingerprint on two machines means the same value.</p>
      <div className="table-wrap card">
        <table className="matrix">
          <thead>
            <tr>
              <th>Name</th>
              <th>Where</th>
              {shown.map((m) => (
                <th key={m.id}>{m.name}</th>
              ))}
            </tr>
          </thead>
          <tbody>
            {rows.map((r) => (
              <Fragment key={r.kind + r.location + r.name}>
                <tr>
                  <td>
                    <strong>{r.name}</strong>
                    <div className="muted">{KEY_KIND[r.kind] ?? r.kind}</div>
                  </td>
                  <td>
                    <code>{r.location}</code>
                    {r.status === "differs" && (
                      <div className="status state-waiting">
                        <span aria-hidden="true">!</span> Values differ
                      </div>
                    )}
                  </td>
                  {r.cells.map((c, i) => {
                    const source = r.cells.findIndex((x) => x.present && x.copyable && (!c.present || x.fingerprint !== c.fingerprint));
                    return (
                      <td key={i}>
                        {c.present ? (
                          <>
                            {c.status === "expired" ? (
                              <span className="status state-failed">
                                <span aria-hidden="true">✕</span> Expired
                              </span>
                            ) : c.fingerprint ? (
                              <code className="fingerprint">{c.fingerprint}</code>
                            ) : (
                              <span className="status state-done">
                                <span aria-hidden="true">✓</span> Present
                              </span>
                            )}
                            <div className="muted">
                              {c.status && c.status !== "expired" && `${c.status} · `}
                              changed {ago(data.now_ms - c.modified_ms)} ago
                              {c.expires_ms > data.now_ms && ` · expires in ${ago(c.expires_ms - data.now_ms)}`}
                            </div>
                          </>
                        ) : (
                          <span className="muted">– none</span>
                        )}
                        {source >= 0 && source !== i && (!c.present || r.status === "differs") && (
                          <div>
                            <button className="quiet" disabled={busy} onClick={() => setConfirm({ row: r, from: source, to: i })}>
                              Copy from {shown[source].name}
                            </button>
                          </div>
                        )}
                      </td>
                    );
                  })}
                </tr>
                {confirm?.row === r && (
                  <tr className="confirm-row">
                    <td colSpan={shown.length + 2}>
                      Copy {r.name} from {shown[confirm.from].name} to {shown[confirm.to].name}
                      {r.cells[confirm.to].present ? ", replacing the value there" : ""}? It goes straight between the two machines.{" "}
                      <button className="primary" disabled={busy} onClick={copy}>
                        Yes
                      </button>{" "}
                      <button onClick={() => setConfirm(null)}>No</button>
                    </td>
                  </tr>
                )}
              </Fragment>
            ))}
            {rows.length === 0 && (
              <tr>
                <td colSpan={shown.length + 2} className="empty">
                  Nothing matches.
                </td>
              </tr>
            )}
          </tbody>
        </table>
      </div>
    </>
  );
}

export function Previews() {
  const ports = usePoll<Port[]>("/v1/ports", 3000);
  const links = usePoll<Preview[]>("/v1/previews?all=true", 3000);
  const [form, setForm] = useState<{ port: Port; public: boolean; hours: string; password: string } | null>(null);
  const [fail, setFail] = useState("");
  const [busy, setBusy] = useState(false);
  const [copied, setCopied] = useState("");
  const now = Date.now();
  const live = (links.data ?? []).filter((l) => l.ended_ms === 0);
  const ended = (links.data ?? []).filter((l) => l.ended_ms !== 0);
  const share = () => {
    if (!form) return;
    setBusy(true);
    post<Preview>("/v1/previews", { machine: form.port.machine, port: form.port.port, public: form.public, hours: form.hours ? Number(form.hours) : null, password: form.password || null })
      .then(() => (setForm(null), setFail(""), links.reload()))
      .catch((e) => setFail(`Can't share port ${form.port.port}: ${message(e)}`))
      .finally(() => setBusy(false));
  };
  const revoke = (l: Preview) =>
    post(`/v1/previews/${l.id}/revoke`)
      .then(() => (setFail(""), links.reload()))
      .catch((e) => setFail(`Can't end ${l.id}: ${message(e)}`));
  const clip = (url: string) => navigator.clipboard?.writeText(url).then(() => (setCopied(url), setTimeout(() => setCopied(""), 2000)));
  return (
    <>
      <Problem text={ports.error || links.error ? `Can't load: ${ports.error || links.error}` : ""} />
      <Problem text={fail} />
      <section aria-label="Shared now">
        <h2>Shared now</h2>
        {live.map((l) => (
          <article className={`card link ${l.public ? "is-public" : ""}`} key={l.id}>
            <header>
              <span className={`status ${l.public ? "state-waiting" : "state-done"}`}>
                <span aria-hidden="true">{l.public ? "!" : "✓"}</span> {l.public ? "Public: anyone with the link" : "Private network: your devices only"}
              </span>
              <span className="muted">
                {l.machine_name} port {l.port}
                {l.repo && ` · ${l.repo}`}
                {l.task && ` · ${l.task}`} · shared {ago(now - l.shared_ms)} ago by {l.shared_by}
              </span>
            </header>
            <p className="link-url">
              <a href={l.url} target="_blank" rel="noreferrer">
                {l.url}
              </a>{" "}
              <button className="quiet" onClick={() => clip(l.url)}>
                {copied === l.url ? "Copied" : "Copy link"}
              </button>
            </p>
            <p className="muted">
              {l.password ? "Asks for the password (user name left empty). " : ""}
              {l.expires_ms > 0 ? `Ends in ${ago(l.expires_ms - now)}.` : "Stays until revoked."}{" "}
              {l.opened.length === 0 ? "Not opened yet." : `Opened by ${l.opened.map((o) => `${o.who} (${o.count}×, last ${ago(now - o.last_ms)} ago)`).join(", ")}.`}
            </p>
            <button onClick={() => revoke(l)}>Revoke</button>
          </article>
        ))}
        {links.data && live.length === 0 && <p className="empty">Nothing is shared.</p>}
      </section>
      <section aria-label="Servers that sessions are running">
        <h2>Servers that sessions are running</h2>
        <div className="table-wrap card">
          <table>
            <thead>
              <tr>
                <th>Machine</th>
                <th className="num">Port</th>
                <th>Program</th>
                <th>Repository</th>
                <th>Task</th>
                <th>
                  <span className="visually-hidden">Share</span>
                </th>
              </tr>
            </thead>
            <tbody>
              {(ports.data ?? []).map((p) => (
                <Fragment key={p.machine + p.port}>
                  <tr>
                    <td>{p.machine_name}</td>
                    <td className="num">{p.port}</td>
                    <td>{p.command}</td>
                    <td>{p.repo || "–"}</td>
                    <td className="task-id">{p.task || "–"}</td>
                    <td className="send">
                      <button onClick={() => setForm({ port: p, public: false, hours: "", password: "" })}>Share on private network</button>
                      <button onClick={() => setForm({ port: p, public: true, hours: "24", password: "" })}>Share publicly</button>
                    </td>
                  </tr>
                  {form?.port === p && (
                    <tr className="confirm-row">
                      <td colSpan={6}>
                        <form
                          className="filters"
                          onSubmit={(e) => {
                            e.preventDefault();
                            share();
                          }}
                        >
                          <strong>{form.public ? "An internet link anyone can open" : "A link for your own devices"}</strong>
                          <label>
                            Ends after (hours){" "}
                            <input type="number" min="0.1" step="any" value={form.hours} placeholder={form.public ? "24" : "never"} onChange={(e) => setForm({ ...form, hours: e.target.value })} />
                          </label>
                          <label>
                            Password (optional){" "}
                            <input type="password" autoComplete="new-password" value={form.password} onChange={(e) => setForm({ ...form, password: e.target.value })} />
                          </label>
                          <button className="primary" disabled={busy}>
                            {form.public ? "Share publicly" : "Share"}
                          </button>
                          <button type="button" onClick={() => setForm(null)}>
                            Cancel
                          </button>
                        </form>
                      </td>
                    </tr>
                  )}
                </Fragment>
              ))}
              {ports.data?.length === 0 && (
                <tr>
                  <td colSpan={6} className="empty">
                    No session is running a server right now. A dev server started by an agent, or in its terminal, appears here within ten seconds.
                  </td>
                </tr>
              )}
            </tbody>
          </table>
        </div>
      </section>
      {ended.length > 0 && (
        <section aria-label="Ended in the last day">
          <h2>Ended in the last day</h2>
          <ul className="past-alerts">
            {ended.map((l) => (
              <li key={l.id}>
                <span className="muted">{new Date(l.ended_ms).toLocaleTimeString([], { hour: "2-digit", minute: "2-digit" })}</span> {l.machine_name} port {l.port}, {l.public ? "public" : "private"}{" "}
                <span className="muted">
                  · {l.ended_why || "revoked"} · opened by {l.opened.length || "no one"}
                </span>
              </li>
            ))}
          </ul>
        </section>
      )}
    </>
  );
}
