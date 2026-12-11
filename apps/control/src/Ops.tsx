import { useCallback, useEffect, useMemo, useState } from "react";
import { get, message, post } from "../../shared/api";
import { ago } from "../../shared/format";
import type { Alert, Approval, AuditEntry, Fleet, Quota, Tokens, UsageView } from "../../shared/types";

export function count(n: number): string {
  if (n >= 10_000_000) return `${(n / 1e6).toFixed(0)}M`;
  if (n >= 1_000_000) return `${(n / 1e6).toFixed(1)}M`;
  if (n >= 10_000) return `${(n / 1e3).toFixed(0)}k`;
  if (n >= 1_000) return `${(n / 1e3).toFixed(1)}k`;
  return String(n);
}

export const total = (t?: Tokens) => (t ? t.input + t.output + t.cache_write + t.cache_read : 0);

function money(c: number | null): string {
  if (c === null || c === undefined) return "–";
  return c >= 100 ? `$${c.toFixed(0)}` : `$${c.toFixed(2)}`;
}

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

function Failed({ what, error }: { what: string; error: string }) {
  return error ? (
    <p className="banner" role="alert">
      <span aria-hidden="true">✕</span> Can't load {what}: {error}
    </p>
  ) : null;
}

// ---- tokens and quota ----

function QuotaCard({ q, now }: { q: Quota; now: number }) {
  return (
    <article className="card quota">
      <header>
        <h3>
          {q.agent} on {q.machine_name}
        </h3>
        <span className="muted">{q.plan || (q.source === "estimate" ? "no limit reported" : "")}</span>
      </header>
      {q.login === "expired" && (
        <p className="status state-failed">
          <span aria-hidden="true">✕</span> Login expired. Sign in again on {q.machine_name}.
        </p>
      )}
      {q.limited && (
        <p className="status state-failed">
          <span aria-hidden="true">✕</span> Rate limited now
        </p>
      )}
      {q.windows.map((w) => {
        const v = Math.max(0, Math.min(100, Math.round(w.used_pct)));
        const tone = v >= 100 ? "full" : v >= 80 ? "warn" : "";
        return (
          <div className={`meter ${tone}`} key={w.name}>
            <span className="meter-label">{w.name}</span>
            <div className="meter-track" role="meter" aria-label={`${w.name} limit used`} aria-valuemin={0} aria-valuemax={100} aria-valuenow={v}>
              <div className="meter-fill" style={{ width: `${v}%` }} />
            </div>
            <span className="meter-value">
              {v >= 80 && <span aria-hidden="true">! </span>}
              {v}%
            </span>
            <span className="meter-detail">{w.resets_ms > now ? `resets in ${ago(w.resets_ms - now)}` : ""}</span>
          </div>
        );
      })}
      {q.windows.length === 0 && (
        <p className="muted">
          Estimate from observed use: {count(q.recent_5h)} tokens in the last 5 hours, {count(q.recent_7d)} in 7 days. The provider has not reported a limit to this machine.
        </p>
      )}
    </article>
  );
}

type Group = "day" | "machine_name" | "repo" | "agent" | "model";
const GROUPS: { key: Group; label: string }[] = [
  { key: "day", label: "Day" },
  { key: "machine_name", label: "Machine" },
  { key: "repo", label: "Repository" },
  { key: "agent", label: "Agent" },
  { key: "model", label: "Model" },
];

export function Usage() {
  const { data, error } = usePoll<UsageView>("/v1/usage", 5000);
  const [group, setGroup] = useState<Group>("day");
  const [days, setDays] = useState(7);
  const rows = useMemo(() => {
    if (!data) return [];
    const dates = [...new Set(data.days.map((d) => d.day))].sort().reverse().slice(0, days);
    const by = new Map<string, { tokens: Tokens; cost: number | null }>();
    for (const d of data.days.filter((d) => dates.includes(d.day))) {
      const key = d[group] || (group === "repo" ? "(no repository)" : "(unknown)");
      const e = by.get(key) ?? { tokens: { input: 0, output: 0, cache_write: 0, cache_read: 0 }, cost: 0 };
      (["input", "output", "cache_write", "cache_read"] as const).forEach((k) => (e.tokens[k] += d.tokens[k]));
      e.cost = e.cost === null || d.cost_usd === null ? null : e.cost + d.cost_usd;
      by.set(key, e);
    }
    const list = [...by.entries()].map(([key, v]) => ({ key, ...v }));
    return group === "day" ? list.sort((a, b) => b.key.localeCompare(a.key)) : list.sort((a, b) => total(b.tokens) - total(a.tokens));
  }, [data, group, days]);
  const most = Math.max(1, ...rows.map((r) => total(r.tokens)));
  if (!data) return <Failed what="usage" error={error} />;
  return (
    <>
      <Failed what="usage" error={error} />
      <section aria-label="Limits">
        <h2>Limits</h2>
        <div className="quotas">
          {data.quota.map((q) => (
            <QuotaCard key={q.machine + q.agent} q={q} now={data.now_ms} />
          ))}
          {data.quota.length === 0 && <p className="empty">No machine has reported yet. This fills in within a minute of the daemons starting.</p>}
        </div>
      </section>
      <section aria-label="Tokens">
        <div className="section-head">
          <h2>Tokens</h2>
          <div className="filters">
            <label>
              Group by{" "}
              <select value={group} onChange={(e) => setGroup(e.target.value as Group)}>
                {GROUPS.map((g) => (
                  <option key={g.key} value={g.key}>
                    {g.label}
                  </option>
                ))}
              </select>
            </label>
            <label>
              Period{" "}
              <select value={days} onChange={(e) => setDays(Number(e.target.value))}>
                <option value={1}>Latest day</option>
                <option value={7}>Last 7 days with use</option>
                <option value={30}>Last 30 days</option>
              </select>
            </label>
          </div>
        </div>
        <div className="table-wrap card">
          <table>
            <thead>
              <tr>
                <th>{GROUPS.find((g) => g.key === group)!.label}</th>
                <th className="num">Total</th>
                <th aria-hidden="true"></th>
                <th className="num">In</th>
                <th className="num">Out</th>
                <th className="num">Cache written</th>
                <th className="num">Cache read</th>
                <th className="num" title="What this use would cost at API list prices. Subscription plans are not billed this way.">
                  API-price estimate
                </th>
              </tr>
            </thead>
            <tbody>
              {rows.map((r) => (
                <tr key={r.key}>
                  <td>{r.key}</td>
                  <td className="num">{count(total(r.tokens))}</td>
                  <td className="bar-cell" aria-hidden="true">
                    <div className="bar" style={{ width: `${(total(r.tokens) * 100) / most}%` }} />
                  </td>
                  <td className="num">{count(r.tokens.input)}</td>
                  <td className="num">{count(r.tokens.output)}</td>
                  <td className="num">{count(r.tokens.cache_write)}</td>
                  <td className="num">{count(r.tokens.cache_read)}</td>
                  <td className="num">{money(r.cost)}</td>
                </tr>
              ))}
              {rows.length === 0 && (
                <tr>
                  <td colSpan={8} className="empty">
                    No token use recorded in this period.
                  </td>
                </tr>
              )}
            </tbody>
          </table>
        </div>
      </section>
      {data.tasks.length > 0 && (
        <section aria-label="Tokens by task">
          <h2>By task</h2>
          <div className="table-wrap card">
            <table>
              <thead>
                <tr>
                  <th>Task</th>
                  <th className="num">Sessions</th>
                  <th className="num">Total</th>
                  <th className="num">API-price estimate</th>
                </tr>
              </thead>
              <tbody>
                {data.tasks.map((t) => (
                  <tr key={t.task}>
                    <td>
                      <span className="task-id">{t.task}</span> {t.title}
                    </td>
                    <td className="num">{t.sessions}</td>
                    <td className="num">{count(total(t.tokens))}</td>
                    <td className="num">{money(t.cost_usd)}</td>
                  </tr>
                ))}
              </tbody>
            </table>
          </div>
        </section>
      )}
      <section aria-label="Tokens by session">
        <h2>Recent sessions</h2>
        <div className="table-wrap card">
          <table>
            <thead>
              <tr>
                <th>Machine</th>
                <th>Agent</th>
                <th>Repository</th>
                <th>Task</th>
                <th>Model</th>
                <th className="num">Total</th>
                <th className="num">In</th>
                <th className="num">Out</th>
                <th className="num">API-price estimate</th>
                <th className="num">Last used</th>
              </tr>
            </thead>
            <tbody>
              {data.sessions.slice(0, 40).map((s) => (
                <tr key={s.machine + s.agent_session}>
                  <td>{s.machine_name}</td>
                  <td>{s.agent}</td>
                  <td>{s.repo || "–"}</td>
                  <td className="task-id">{s.task || "–"}</td>
                  <td className="muted">{s.model}</td>
                  <td className="num">{count(total(s.tokens))}</td>
                  <td className="num">{count(s.tokens.input)}</td>
                  <td className="num">{count(s.tokens.output)}</td>
                  <td className="num">{money(s.cost_usd)}</td>
                  <td className="num">{ago(data.now_ms - s.last_ms)} ago</td>
                </tr>
              ))}
            </tbody>
          </table>
        </div>
      </section>
    </>
  );
}

// ---- alerts and approvals ----

const TIER: Record<number, { label: string; tone: string }> = {
  1: { label: "Tier 1 · routine, inside the repository", tone: "done" },
  2: { label: "Tier 2 · outside the repository or on the network", tone: "waiting" },
  3: { label: "Tier 3 · irreversible or sensitive", tone: "failed" },
};

function ApprovalCard({ a, now, onDone }: { a: Approval; now: number; onDone: (err?: string) => void }) {
  const [busy, setBusy] = useState(false);
  const answer = (what: string) => {
    setBusy(true);
    post<Approval>(`/v1/approvals/${encodeURIComponent(a.id)}`, { answer: what })
      .then(() => onDone())
      .catch((e) => onDone(`Can't answer ${a.id}: ${message(e)}`))
      .finally(() => setBusy(false));
  };
  const t = TIER[a.tier];
  return (
    <article className={`card approval tier-${a.tier}`}>
      <header>
        <span className={`status state-${t.tone}`}>
          <span aria-hidden="true">{a.tier === 3 ? "✕" : a.tier === 2 ? "!" : "✓"}</span> {t.label}
        </span>
        <span className="muted">
          {a.agent} on {a.machine_name}
          {a.repo && ` · ${a.repo}`}
          {a.task && ` · ${a.task}`} · asked {ago(now - a.asked_ms)} ago
        </span>
      </header>
      <p className="muted">
        {a.tool}: {a.why}
      </p>
      <pre className="command">{a.action}</pre>
      <div className="actions">
        <button className="primary" disabled={busy} onClick={() => answer("allow")}>
          Allow once
        </button>
        {a.tier === 1 && (
          <button disabled={busy} onClick={() => answer("allow_task")}>
            Allow, and stop asking about routine work{a.task ? ` for the rest of ${a.task}` : " in this session"}
          </button>
        )}
        <button disabled={busy} onClick={() => answer("deny")}>
          Deny
        </button>
      </div>
    </article>
  );
}

export function Alerts() {
  const alerts = usePoll<Alert[]>("/v1/alerts?all=true", 3000);
  const approvals = usePoll<Approval[]>("/v1/approvals", 2000);
  const [error, setError] = useState("");
  const now = Date.now();
  const ack = (key: string) =>
    post("/v1/alerts/ack", { key })
      .then(alerts.reload)
      .catch((e) => setError(`Can't acknowledge: ${message(e)}`));
  const open = (alerts.data ?? []).filter((a) => a.cleared_ms === 0);
  const past = (alerts.data ?? []).filter((a) => a.cleared_ms !== 0);
  return (
    <>
      <Failed what="alerts" error={alerts.error || approvals.error} />
      {error && (
        <p className="banner" role="alert">
          <span aria-hidden="true">✕</span> {error}
        </p>
      )}
      <section aria-label="Permission requests">
        <h2>Waiting for your approval</h2>
        {(approvals.data ?? []).map((a) => (
          <ApprovalCard key={a.id} a={a} now={now} onDone={(e) => (setError(e ?? ""), approvals.reload())} />
        ))}
        {approvals.data?.length === 0 && <p className="empty">No agent is waiting for permission.</p>}
      </section>
      <section aria-label="Open alerts">
        <div className="section-head">
          <h2>Open alerts</h2>
          {open.some((a) => a.acked_ms === 0) && <button onClick={() => ack("all")}>Acknowledge all</button>}
        </div>
        {open.map((a) => (
          <article className={`card alert ${a.acked_ms ? "is-seen" : ""}`} key={a.id}>
            <header>
              <strong>
                <span aria-hidden="true">{a.kind === "reassigned" ? "✓ " : "! "}</span>
                {a.title}
              </strong>
              <span className="muted">
                {ago(now - a.raised_ms)} ago{a.acked_ms ? " · acknowledged" : ""}
              </span>
            </header>
            {a.detail && <p>{a.detail}</p>}
            {a.acked_ms === 0 && <button onClick={() => ack(a.key)}>Acknowledge</button>}
          </article>
        ))}
        {alerts.data && open.length === 0 && <p className="empty">Nothing needs your attention.</p>}
      </section>
      {past.length > 0 && (
        <section aria-label="Alerts that ended in the last day">
          <h2>Ended in the last day</h2>
          <ul className="past-alerts">
            {past.map((a) => (
              <li key={a.id}>
                <span className="muted">{new Date(a.raised_ms).toLocaleTimeString([], { hour: "2-digit", minute: "2-digit" })}</span> {a.title}{" "}
                <span className="muted">· lasted {ago(a.cleared_ms - a.raised_ms)}</span>
              </li>
            ))}
          </ul>
        </section>
      )}
    </>
  );
}

// ---- timeline ----

const CATEGORIES = ["session", "command", "file", "commit", "task", "handoff", "chat", "job", "alert", "approval", "memory", "fleet"];

export function Timeline({ fleet }: { fleet: Fleet }) {
  const [f, setF] = useState({ q: "", machine: "", category: "", task: "", repo: "", session: "", hours: "24" });
  const set = (k: keyof typeof f, v: string) => setF((x) => ({ ...x, [k]: v }));
  const path = useMemo(() => {
    const p = new URLSearchParams({ limit: "300" });
    (["q", "machine", "category", "task", "repo", "session"] as const).forEach((k) => f[k].trim() && p.set(k, f[k].trim()));
    // Rounded to the minute so the address stays the same between refreshes.
    if (f.hours) p.set("since_ms", String(Math.floor(Date.now() / 60000) * 60000 - Number(f.hours) * 3600_000));
    return `/v1/audit?${p}`;
  }, [f]);
  const { data, error } = usePoll<AuditEntry[]>(path, 4000);
  const repos = useMemo(() => [...new Set(fleet.sessions.map((s) => s.repo).filter(Boolean))].sort(), [fleet]);
  let lastDay = "";
  return (
    <>
      <Failed what="the timeline" error={error} />
      <form className="card filters timeline-filters" onSubmit={(e) => e.preventDefault()}>
        <label>
          Search
          <input type="search" value={f.q} onChange={(e) => set("q", e.target.value)} placeholder="words in the entry" />
        </label>
        <label>
          Machine
          <select value={f.machine} onChange={(e) => set("machine", e.target.value)}>
            <option value="">All</option>
            {fleet.machines.map((m) => (
              <option key={m.id} value={m.name}>
                {m.name}
              </option>
            ))}
          </select>
        </label>
        <label>
          Kind
          <select value={f.category} onChange={(e) => set("category", e.target.value)}>
            <option value="">All</option>
            {CATEGORIES.map((c) => (
              <option key={c} value={c}>
                {c}
              </option>
            ))}
          </select>
        </label>
        <label>
          Repository
          <input list="timeline-repos" value={f.repo} onChange={(e) => set("repo", e.target.value)} />
          <datalist id="timeline-repos">
            {repos.map((r) => (
              <option key={r} value={r} />
            ))}
          </datalist>
        </label>
        <label>
          Task
          <input value={f.task} onChange={(e) => set("task", e.target.value)} placeholder="T-…" />
        </label>
        <label>
          Session
          <input value={f.session} onChange={(e) => set("session", e.target.value)} placeholder="short name" />
        </label>
        <label>
          Time
          <select value={f.hours} onChange={(e) => set("hours", e.target.value)}>
            <option value="1">Last hour</option>
            <option value="24">Last 24 hours</option>
            <option value="168">Last 7 days</option>
            <option value="">All time</option>
          </select>
        </label>
      </form>
      <p className="muted">Every entry is an event signed by its machine and chained by hash to the one before. Check the chain with “wheelhouse log verify”. Newest first, up to 300.</p>
      <ol className="timeline card">
        {(data ?? []).map((e) => {
          const d = new Date(e.ts_ms);
          const day = d.toLocaleDateString([], { weekday: "long", month: "long", day: "numeric" });
          const head = day !== lastDay;
          lastDay = day;
          return (
            <li key={e.id} className={`cat-${e.category}`}>
              {head && <h3>{day}</h3>}
              <div className="entry">
                <time dateTime={d.toISOString()}>{d.toLocaleTimeString([], { hour: "2-digit", minute: "2-digit", second: "2-digit" })}</time>
                <span className="who">
                  {e.machine_name} <span className="muted">{e.by}</span>
                </span>
                <span className="what">{e.text}</span>
                <span className="ctx muted">{[e.task, e.repo].filter(Boolean).join(" · ")}</span>
              </div>
            </li>
          );
        })}
        {data?.length === 0 && <li className="empty">Nothing matches these filters.</li>}
      </ol>
    </>
  );
}
