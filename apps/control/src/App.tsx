import { useEffect, useState } from "react";
import { fetchFleet } from "./api";
import { ago, bytes, pct } from "./format";
import type { Fleet, Machine, MachineStatus, Session, SessionState } from "./types";

// Status is never colour alone: every state has a glyph and a word.
const MACHINE_STATUS: Record<MachineStatus, { glyph: string; label: string }> = {
  online: { glyph: "●", label: "Online" },
  degraded: { glyph: "◐", label: "Degraded" },
  offline: { glyph: "○", label: "Offline" },
};

const SESSION_STATE: Record<SessionState, { glyph: string; label: string }> = {
  waiting: { glyph: "!", label: "Waiting on you" },
  failed: { glyph: "✕", label: "Failed" },
  working: { glyph: "▶", label: "Working" },
  idle: { glyph: "·", label: "Idle" },
  done: { glyph: "✓", label: "Done" },
};

const STATE_ORDER: SessionState[] = ["working", "waiting", "done", "failed", "idle"];

function Mark() {
  // A ship's wheel: rim, hub, eight spokes with handles.
  const spokes = Array.from({ length: 8 }, (_, i) => (i * Math.PI) / 4);
  return (
    <svg className="mark" viewBox="0 0 48 48" aria-hidden="true">
      <circle cx="24" cy="24" r="13" fill="none" stroke="currentColor" strokeWidth="3.2" />
      <circle cx="24" cy="24" r="4" fill="currentColor" />
      {spokes.map((a) => (
        <line key={a} x1={24 + 4 * Math.cos(a)} y1={24 + 4 * Math.sin(a)} x2={24 + 21 * Math.cos(a)} y2={24 + 21 * Math.sin(a)} stroke="currentColor" strokeWidth="2.6" strokeLinecap="round" />
      ))}
    </svg>
  );
}

function Meter({ label, value, detail }: { label: string; value: number; detail: string }) {
  const v = Math.max(0, Math.min(100, value));
  return (
    <div className="meter">
      <span className="meter-label">{label}</span>
      <div className="meter-track" role="meter" aria-label={label} aria-valuemin={0} aria-valuemax={100} aria-valuenow={v}>
        <div className="meter-fill" style={{ width: `${v}%` }} />
      </div>
      <span className="meter-value">{v}%</span>
      <span className="meter-detail">{detail}</span>
    </div>
  );
}

function Sparkline({ machine }: { machine: Machine }) {
  const points = machine.day;
  if (points.length < 2) {
    return <div className="spark spark-empty">CPU over 24 hours appears here after the first ten minutes.</div>;
  }
  const w = 288;
  const h = 36;
  // Place points by time so gaps while the machine was off stay visible as gaps.
  const end = points[points.length - 1].ts_ms;
  const start = end - 24 * 3600 * 1000;
  const x = (t: number) => ((t - start) / (end - start)) * w;
  const y = (c: number) => h - (Math.min(100, c) / 100) * (h - 2) - 1;
  const line = points.map((p) => `${x(p.ts_ms).toFixed(1)},${y(p.cpu_pct).toFixed(1)}`).join(" ");
  const peak = Math.round(Math.max(...points.map((p) => p.cpu_pct)));
  return (
    <figure className="spark">
      <figcaption>
        <span>CPU, last 24 hours</span>
        <span>peak {peak}%</span>
      </figcaption>
      <svg viewBox={`0 0 ${w} ${h}`} preserveAspectRatio="none" role="img" aria-label={`CPU over the last 24 hours, peak ${peak} percent`}>
        <polygon className="spark-area" points={`${x(points[0].ts_ms).toFixed(1)},${h} ${line} ${w},${h}`} />
        <polyline className="spark-line" points={line} />
      </svg>
    </figure>
  );
}

function MachineCard({ machine: m }: { machine: Machine }) {
  const status = MACHINE_STATUS[m.status];
  const seen = m.is_self ? "This machine" : m.last_seen_ago_ms == null ? "Never heard from" : `Heartbeat ${ago(m.last_seen_ago_ms)} ago`;
  const counts = STATE_ORDER.filter((s) => (m.session_counts[s] ?? 0) > 0);
  return (
    <article className={`card machine is-${m.status}`}>
      <header>
        <h2>{m.name}</h2>
        <span className={`status status-${m.status}`}>
          <span aria-hidden="true">{status.glyph}</span> {status.label}
        </span>
      </header>
      <p className="sub">
        {[m.hardware, m.status_reason || seen].filter(Boolean).join(" · ")}
      </p>

      {m.metrics ? (
        <div className="meters">
          <Meter label="CPU" value={Math.round(m.metrics.cpu_pct)} detail={`load ${m.metrics.load1.toFixed(1)}`} />
          <Meter label="Memory" value={pct(m.metrics.mem_used, m.metrics.mem_total)} detail={`of ${bytes(m.metrics.mem_total)}`} />
          <Meter label="Disk" value={pct(m.metrics.disk_used, m.metrics.disk_total)} detail={`${bytes(m.metrics.disk_total - m.metrics.disk_used)} free`} />
          <div className="meter">
            <span className="meter-label">Thermal</span>
            <span className="thermal">{m.metrics.thermal === "throttled" ? "Throttling for heat" : m.metrics.thermal === "nominal" ? "Nominal" : "Unknown"}</span>
          </div>
        </div>
      ) : (
        <p className="empty">No metrics while the machine is out of contact.</p>
      )}

      {m.metrics && m.metrics.models.length > 0 && (
        <ul className="models">
          {m.metrics.models.map((model) => (
            <li key={model.name}>
              <span>{model.name}</span>
              <span>{bytes(model.bytes)}</span>
            </li>
          ))}
        </ul>
      )}

      <Sparkline machine={m} />

      <footer>
        <div className="counts">
          {counts.length === 0 ? (
            <span className="muted">No sessions</span>
          ) : (
            counts.map((s) => (
              <span key={s} className={`count state-${s}`}>
                <span aria-hidden="true">{SESSION_STATE[s].glyph}</span> {m.session_counts[s]} {s}
              </span>
            ))
          )}
        </div>
        {m.tags.length > 0 && (
          <div className="tags">
            {m.tags.map((t) => (
              <span key={t} className="tag">
                {t}
              </span>
            ))}
          </div>
        )}
      </footer>
    </article>
  );
}

function SessionRow({ s, now }: { s: Session; now: number }) {
  const state = SESSION_STATE[s.state] ?? SESSION_STATE.idle;
  const where = s.repo ? s.repo : s.cwd.split("/").pop() ?? "";
  return (
    <tr className={`row-${s.state}`}>
      <td>
        <span className={`status state-${s.state}`}>
          <span aria-hidden="true">{state.glyph}</span> {state.label}
          {s.state === "waiting" && s.waiting_on ? `: ${s.waiting_on}` : ""}
        </span>
      </td>
      <td>{s.machine_name}</td>
      <td>{s.agent}</td>
      <td>
        {where}
        {s.branch && <span className="branch">{s.branch}</span>}
      </td>
      <td className="num">{s.last_activity_ms > 0 ? `${ago(now - s.last_activity_ms)} ago` : "–"}</td>
      <td className="doing" title={s.msg || s.title}>
        <div>{s.msg || s.title}</div>
      </td>
    </tr>
  );
}

export function App() {
  const [fleet, setFleet] = useState<Fleet | null>(null);
  const [error, setError] = useState<string | null>(null);

  useEffect(() => {
    let live = true;
    const tick = () =>
      fetchFleet()
        .then((f) => live && (setFleet(f), setError(null)))
        .catch((e) => live && setError(e instanceof Error ? e.message : String(e)));
    tick();
    const timer = setInterval(tick, 1000);
    return () => {
      live = false;
      clearInterval(timer);
    };
  }, []);

  const machines = fleet?.machines ?? [];
  const sessions = fleet?.sessions ?? [];
  const up = machines.filter((m) => m.status !== "offline").length;
  const waiting = sessions.filter((s) => s.state === "waiting").length;

  return (
    <div className="app">
      <header className="top">
        <div className="brand">
          <Mark />
          <div>
            <h1>Wheelhouse Control</h1>
            {fleet?.fleet_name && <p>{fleet.fleet_name}</p>}
          </div>
        </div>
        {fleet && machines.length > 0 && (
          <dl className="summary">
            <div>
              <dt>Machines up</dt>
              <dd>
                {up} of {machines.length}
              </dd>
            </div>
            <div>
              <dt>Sessions</dt>
              <dd>{sessions.length}</dd>
            </div>
            <div className={waiting > 0 ? "attention" : ""}>
              <dt>Waiting on you</dt>
              <dd>
                {waiting > 0 && <span aria-hidden="true">! </span>}
                {waiting}
              </dd>
            </div>
          </dl>
        )}
      </header>

      {error && (
        <p className="banner" role="alert">
          <span aria-hidden="true">✕</span> Can't reach the daemon: {error}.{fleet ? " Showing the last view received." : " Start it with “wheelhouse install”."}
        </p>
      )}

      {fleet && machines.length === 0 && !error && (
        <section className="card onboarding">
          <h2>This machine isn't in a fleet yet</h2>
          <p>
            Start a fleet here with <code>wheelhouse init</code>, or join an existing one: run <code>wheelhouse pair</code> on a machine that's already in it, then <code>wheelhouse join &lt;code&gt;</code> here.
          </p>
        </section>
      )}

      {machines.length > 0 && (
        <>
          <section aria-label="Machines" className="machines">
            {machines.map((m) => (
              <MachineCard key={m.id} machine={m} />
            ))}
          </section>

          <section className="card sessions" aria-labelledby="sessions-title">
            <h2 id="sessions-title">Sessions</h2>
            {sessions.length === 0 ? (
              <p className="empty">No agent sessions are running. Start Claude Code or Codex in a Rex pane on any machine and it appears here.</p>
            ) : (
              <div className="table-wrap">
                <table>
                  <thead>
                    <tr>
                      <th>State</th>
                      <th>Machine</th>
                      <th>Agent</th>
                      <th>Repository</th>
                      <th className="num">Last active</th>
                      <th>Doing</th>
                    </tr>
                  </thead>
                  <tbody>
                    {sessions.map((s) => (
                      <SessionRow key={`${s.machine_id}/${s.id}`} s={s} now={fleet!.now_ms} />
                    ))}
                  </tbody>
                </table>
              </div>
            )}
          </section>
        </>
      )}
    </div>
  );
}
