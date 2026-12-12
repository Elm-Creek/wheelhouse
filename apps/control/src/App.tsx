import { Fragment, useEffect, useState } from "react";
import { AppIcon, Wordmark } from "../../shared/Brand";
import { Avatar, shrink } from "./Avatar";
import { get, message, post } from "../../shared/api";
import { ago, bytes, pct } from "../../shared/format";
import { Chat } from "./Chat";
import { Join, Network, Reset } from "./Network";
import { SetupChecks } from "./Setup";
import { Memory } from "./Memory";
import { Inbox, useInbox } from "./Inbox";
import { SessionView, StartSession } from "./Sessions";
import { Settings } from "./Settings";
import { Search } from "./Search";
import { Jobs } from "./Jobs";
import { Tasks } from "./Tasks";
import { Alerts, Timeline, Usage, count, total } from "./Ops";
import { Drift, Keys, Previews } from "./Config";
import type { Alert } from "../../shared/types";
import type { ChatRoom, Fleet, Handoff, Machine, MachineStatus, Session, SessionState } from "../../shared/types";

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

// Pages in three groups: the machines, the work they do, and how they are set up.
const GROUPS = [
  { name: "Fleet", tabs: [["fleet", "Machines"], ["usage", "Tokens and quota"], ["alerts", "Alerts"], ["timeline", "Timeline"]] },
  { name: "Work", tabs: [["tasks", "Tasks"], ["chat", "Chat"], ["memory", "Memory"], ["jobs", "Queue and schedules"]] },
  { name: "Setup", tabs: [["drift", "Drift"], ["keys", "Keys"], ["previews", "Preview links"], ["settings", "Settings"]] },
] as const;
type Tab = (typeof GROUPS)[number]["tabs"][number][0] | "needs" | "search";
const TABS: readonly string[] = ["needs", ...GROUPS.flatMap((g) => g.tabs.map((t) => t[0]))];
// A window opened only for the task board.
const SOLO_TASKS = location.hash === "#tasks-window";

const SUBTITLE: Partial<Record<Tab, string>> = {
  needs: "Everything waiting on you, from every page",
  search: "Tasks, chat, memory, jobs and the timeline at once",
  settings: "This machine, notifications, updates and backups",
  usage: "What the agents have used, what it would cost, and how close each account is to its limit",
  tasks: "Work waiting to be picked up. Work that starts by itself is under Queue and schedules",
  chat: "Messages between you and agents",
  alerts: "Problems with machines, limits and jobs. Requests from agents are under Needs you",
  fleet: "Every machine, and the sessions running on them",
  memory: "Facts and rules every later session is given",
  drift: "Where the machines' agent setup differs",
  keys: "Which credentials each machine holds, never their values",
  previews: "Dev servers shared from a session",
  timeline: "The record of what agents and you have done. Nothing here needs an answer",
  jobs: "Work that starts by itself, when a machine is idle or at a set time. Work you hand out is under Tasks",
};

type Theme = "dark" | "light";
function startTheme(): Theme {
  const saved = localStorage.getItem("wh-theme");
  if (saved === "dark" || saved === "light") return saved;
  return matchMedia("(prefers-color-scheme: light)").matches ? "light" : "dark";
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

function MachineCard({ machine: m, onError }: { machine: Machine; onError: (text: string) => void }) {
  const status = MACHINE_STATUS[m.status];
  const seen = m.is_self ? "This machine" : m.last_seen_ago_ms == null ? "Never heard from" : `Heartbeat ${ago(m.last_seen_ago_ms)} ago`;
  const counts = STATE_ORDER.filter((s) => (m.session_counts[s] ?? 0) > 0);
  const setPicture = (image: Promise<string>) =>
    image.then((i) => post(`/v1/machines/${m.id}/picture`, { image: i })).catch((e) => onError(`Can't change ${m.name}'s picture: ${message(e)}`));
  return (
    <article className={`card machine is-${m.status}`}>
      <header>
        <label className="picture" title={`Choose a picture for ${m.name}`}>
          <Avatar machine={m} size={52} />
          <span className="picture-hint" aria-hidden="true">
            {m.picture ? "Change" : "Add picture"}
          </span>
          <span className="visually-hidden">Choose a picture for {m.name}</span>
          <input
            type="file"
            accept="image/png,image/jpeg,image/webp"
            onChange={(e) => {
              const f = e.target.files?.[0];
              e.target.value = "";
              if (f) setPicture(shrink(f));
            }}
          />
        </label>
        <div className="who">
          <h2>{m.name}</h2>
          <p className="sub">{[m.hardware, m.status_reason || seen].filter(Boolean).join(" · ")}</p>
          {m.picture && (
            <p className="picture-actions">
              <button className="quiet" onClick={() => setPicture(Promise.resolve(""))}>
                Remove picture
              </button>
            </p>
          )}
        </div>
        <span className={`status status-${m.status}`}>
          <span aria-hidden="true">{status.glyph}</span> {status.label}
        </span>
      </header>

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

/** Why a session cannot be sent to a machine, or "" if it can. */
function blocked(s: Session, m: Machine): string {
  if (m.status === "offline") return `${m.name} is offline`;
  if (!m.session_adapter || m.session_adapter === "none") return `${m.name} has no session layer`;
  if (!m.agents.includes(s.agent)) return `${m.name} does not have ${s.agent} installed`;
  return "";
}

function SessionRow({ s, now, targets, sending, onSend, onView }: { s: Session; now: number; targets: Machine[]; sending: Handoff | undefined; onSend: (s: Session, to: Machine) => void; onView: () => void }) {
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
      <td className="task" title={s.task_title}>
        {s.task_id ? (
          <>
            <span className="task-id">{s.task_id}</span> {s.task_title}
          </>
        ) : (
          <span className="muted">–</span>
        )}
      </td>
      <td className="num" title={s.tokens ? `${count(s.tokens.input)} in, ${count(s.tokens.output)} out, ${count(s.tokens.cache_write)} cache written, ${count(s.tokens.cache_read)} cache read${s.model ? ` · ${s.model}` : ""}` : "No usage record found for this session yet"}>
        {total(s.tokens) > 0 ? count(total(s.tokens)) : "–"}
      </td>
      <td className="num">{s.last_activity_ms > 0 ? `${ago(now - s.last_activity_ms)} ago` : "–"}</td>
      <td className="doing" title={s.msg || s.title}>
        <div>{s.msg || s.title}</div>
      </td>
      <td className="send">
        <button onClick={onView}>View</button>
        {sending ? (
          <span className="muted" role="status">
            {sending.steps[sending.steps.length - 1] ?? `sending to ${sending.to}`}…
          </span>
        ) : (
          targets.map((m) => {
            const why = blocked(s, m);
            return (
              <button key={m.id} disabled={why !== ""} title={why || `Move this session${s.task_id ? " and its task" : ""} to ${m.name}`} onClick={() => onSend(s, m)}>
                Send to {m.name}
              </button>
            );
          })
        )}
      </td>
    </tr>
  );
}

export function App() {
  const [fleet, setFleet] = useState<Fleet | null>(null);
  const [error, setError] = useState<string | null>(null);

  // Handoffs started here, by the session they move, and the last outcome.
  const [sending, setSending] = useState<Record<string, Handoff>>({});
  const [notice, setNotice] = useState<{ ok: boolean; text: string } | null>(null);

  const send = async (s: Session, to: Machine) => {
    const key = `${s.machine_id}/${s.id}`;
    const stub: Handoff = { id: "", state: "running", steps: [], error: "", from: s.machine_name, to: to.name, session: s.id, task: s.task_id, worktree: "" };
    setNotice(null);
    setSending((m) => ({ ...m, [key]: stub }));
    const finish = (ok: boolean, text: string) => {
      setSending((m) => Object.fromEntries(Object.entries(m).filter(([k]) => k !== key)));
      setNotice({ ok, text });
    };
    try {
      const { id } = await post<{ id: string }>("/v1/send", { session: s.id, to: to.id });
      for (;;) {
        await new Promise((r) => setTimeout(r, 700));
        // The record arrives by sync when another machine runs the handoff.
        const h = await get<Handoff>(`/v1/handoffs/${id}`).catch(() => null);
        if (!h) continue;
        if (h.state === "done") return finish(true, `Sent to ${h.to}. The new session is working in ${h.worktree}.`);
        if (h.state === "failed") return finish(false, `Sending to ${h.to} failed and the work stays on ${h.from}: ${h.error}`);
        setSending((m) => ({ ...m, [key]: h }));
      }
    } catch (e) {
      finish(false, `Can't send to ${to.name}: ${message(e)}`);
    }
  };

  const [tab, setTabState] = useState<Tab>(() => (SOLO_TASKS ? "tasks" : (TABS.includes(location.hash.slice(1)) ? (location.hash.slice(1) as Tab) : "needs")));
  // The address remembers the tab, so a reload comes back to it.
  const setTab = (t: Tab) => {
    history.replaceState(null, "", `#${t}`);
    setTabState(t);
  };
  const [theme, setTheme] = useState<Theme>(startTheme);
  useEffect(() => {
    document.documentElement.dataset.theme = theme;
    localStorage.setItem("wh-theme", theme);
  }, [theme]);
  const [attention, setAttention] = useState(0);
  const inbox = useInbox(fleet);
  const [chatRoom, setChatRoom] = useState("");
  const [starting, setStarting] = useState(false);
  // What the search box holds, and what a result asked a page to show.
  const [query, setQuery] = useState("");
  const [show, setShow] = useState({ task: "", note: "", timeline: "" });
  // The session whose terminal is open, as "machine/session".
  const [viewing, setViewing] = useState("");
  const [shared, setShared] = useState(0);
  const [unread, setUnread] = useState(0);
  const [proposed, setProposed] = useState(0);

  useEffect(() => {
    let live = true;
    const tick = () => {
      get<Fleet>("/v1/fleet")
        .then((f) => live && (setFleet(f), setError(null)))
        .catch((e) => live && setError(message(e)));
      get<ChatRoom[]>("/v1/chat/rooms")
        .then((r) => live && setUnread(r.reduce((n, x) => n + x.unread, 0)))
        .catch(() => {});
      get<{ status: string }[]>("/v1/memory?status=all")
        .then((m) => live && (setProposed(m.filter((x) => x.status === "held").length), setShared(m.filter((x) => x.status === "approved").length)))
        .catch(() => {});
      get<Alert[]>("/v1/alerts")
        .then((a) => live && setAttention(a.filter((x) => x.acked_ms === 0 && x.kind !== "waiting").length))
        .catch(() => {});
    };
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

  const joined = machines.length > 0;
  const badge = (id: Tab) => (id === "chat" ? unread : id === "memory" ? proposed : id === "alerts" ? attention : 0);
  const needs = inbox.count;
  const title = SOLO_TASKS ? "Tasks" : !joined ? "Wheelhouse" : tab === "needs" ? "Needs you" : tab === "search" ? "Search" : (GROUPS.flatMap((g) => g.tabs as readonly (readonly [string, string])[]).find((t) => t[0] === tab)?.[1] ?? "");

  return (
    <div className={SOLO_TASKS ? "app solo" : "app"}>
      {!SOLO_TASKS && (
        <nav className="side" aria-label="Main">
          <div className="brand">
            <AppIcon app="control" />
            <Wordmark />
          </div>
          {joined && (
            <input
              className="side-search"
              type="search"
              aria-label="Search tasks, chat, memory, jobs and the timeline"
              placeholder="Search everything"
              value={query}
              onChange={(e) => (setQuery(e.target.value), setTab("search"))}
              onFocus={() => query && setTab("search")}
            />
          )}
          {joined && (
            <button className="nav-item nav-needs" aria-current={tab === "needs" ? "page" : undefined} onClick={() => setTab("needs")}>
              Needs you
              {needs > 0 && <span className="badge">{needs}</span>}
            </button>
          )}
          {joined &&
            GROUPS.map((g) => (
              <Fragment key={g.name}>
                <div className="nav-group">{g.name}</div>
                {g.tabs.map(([id, label]) => (
                  <button className="nav-item" key={id} aria-current={tab === id ? "page" : undefined} onClick={() => setTab(id)}>
                    {label}
                    {badge(id) > 0 && (
                      <span className="badge">
                        {badge(id)}
                        <span className="visually-hidden">{id === "chat" ? " new" : id === "memory" ? " to review" : " need attention"}</span>
                      </span>
                    )}
                  </button>
                ))}
              </Fragment>
            ))}
          <div className="side-foot">
            {machines.map((m) => {
              const n = Object.values(m.session_counts).reduce((a, b) => a + b, 0);
              return (
                <div className="side-machine" key={m.id}>
                  <span className={`dot is-${m.status}`} aria-hidden="true" />
                  <Avatar machine={m} size={22} />
                  <span className="side-name">{m.name}</span>
                  <span className="muted">
                    {m.status === "offline" ? "down" : m.status === "degraded" ? "degraded" : "up"} · {n === 0 ? "idle" : `${n} ${n === 1 ? "session" : "sessions"}`}
                  </span>
                </div>
              );
            })}
            <div className="theme-toggle" role="group" aria-label="Colours">
              <button aria-pressed={theme === "dark"} onClick={() => setTheme("dark")}>
                Dark
              </button>
              <button aria-pressed={theme === "light"} onClick={() => setTheme("light")}>
                Light
              </button>
            </div>
          </div>
        </nav>
      )}
      <main className="main">
        <header className="page-head">
          <h1>{title}</h1>
          {joined && SUBTITLE[tab] && !SOLO_TASKS && <span className="sub">{SUBTITLE[tab]}</span>}
          {joined && (
            <div className="pills">
              {tab === "memory" ? (
                <>
                  <span className="pill">{shared} shared</span>
                  <span className={proposed > 0 ? "pill attention" : "pill"}>{proposed} to review</span>
                </>
              ) : (
                <>
                  <span className="pill">
                    {up} of {machines.length} machines up
                  </span>
                  <span className="pill">
                    {sessions.length} {sessions.length === 1 ? "session" : "sessions"}
                  </span>
                  {needs > 0 && tab !== "needs" && (
                    <button className="pill attention" onClick={() => setTab("needs")}>
                      {needs} waiting on you
                    </button>
                  )}
                </>
              )}
            </div>
          )}
        </header>
        <div className={joined && tab === "chat" && !SOLO_TASKS ? "content flush" : "content"}>
      {error && (
        <p className="banner" role="alert">
          <span aria-hidden="true">✕</span> Can't reach the daemon: {error}.{fleet ? " Showing the last view received." : " Start it with “wheelhouse install”."}
        </p>
      )}

      {notice && (
        <p className={notice.ok ? "notice" : "banner"} role="status">
          <span aria-hidden="true">{notice.ok ? "✓" : "✕"}</span> {notice.text}
          <button className="quiet" onClick={() => setNotice(null)}>
            Dismiss
          </button>
        </p>
      )}

      {fleet && machines.length === 0 && !error && (
        <>
          <Join />
          <SetupChecks heading="Before you start" />
        </>
      )}

      {machines.length > 0 && tab === "search" && (
        <Search
          q={query}
          onOpen={(h) => {
            if (h.kind === "task") (setShow({ ...show, task: h.id }), setTab("tasks"));
            else if (h.kind === "chat") (setChatRoom(h.id), setTab("chat"));
            else if (h.kind === "memory") (setShow({ ...show, note: h.id }), setTab("memory"));
            else if (h.kind === "job") setTab("jobs");
            else (setShow({ ...show, timeline: query.trim() }), setTab("timeline"));
          }}
        />
      )}
      {machines.length > 0 && tab === "tasks" && <Tasks fleet={fleet} solo={SOLO_TASKS} openId={show.task} />}
      {machines.length > 0 && tab === "drift" && <Drift />}
      {machines.length > 0 && tab === "keys" && <Keys />}
      {machines.length > 0 && tab === "previews" && <Previews />}
      {machines.length > 0 && tab === "usage" && <Usage />}
      {machines.length > 0 && tab === "alerts" && <Alerts />}
      {machines.length > 0 && tab === "timeline" && <Timeline fleet={fleet!} q={show.timeline} />}
      {machines.length > 0 && tab === "chat" && <Chat fleet={fleet!} room={chatRoom} />}
      {machines.length > 0 && tab === "needs" && !SOLO_TASKS && <Inbox fleet={fleet!} inbox={inbox} go={(t, room) => (room && setChatRoom(room), setTab(t))} />}
      {fleet?.removed && <Reset name="This machine" removed />}
      {machines.length > 0 && tab === "settings" && <Settings fleet={fleet!} />}
      {machines.length > 0 && tab === "settings" && !fleet?.removed && <Reset name={machines.find((m) => m.is_self)?.name ?? "this machine"} removed={false} />}
      {machines.length > 0 && tab === "memory" && <Memory fleet={fleet!} find={show.note} />}
      {machines.length > 0 && tab === "jobs" && <Jobs fleet={fleet!} />}

      {machines.length > 0 && tab === "fleet" && (
        <>
          <section aria-label="Machines" className="machines">
            {machines.map((m) => (
              <MachineCard key={m.id} machine={m} onError={(text) => setNotice({ ok: false, text })} />
            ))}
          </section>

          <Network fleet={fleet!} />

          <section className="card sessions" aria-labelledby="sessions-title">
            <div className="section-head">
              <h2 id="sessions-title">Sessions</h2>
              {!starting && (
                <button className="strong" onClick={() => setStarting(true)}>
                  Start a session
                </button>
              )}
            </div>
            {starting && <StartSession fleet={fleet!} onCancel={() => setStarting(false)} onDone={(text) => (setStarting(false), setNotice({ ok: true, text }))} />}
            {sessions.length === 0 ? (
              <p className="empty">No agent sessions are running. Start one here, or run Claude Code or Codex in a Rex pane on any machine and it appears.</p>
            ) : (
              <div className="table-wrap">
                <table>
                  <thead>
                    <tr>
                      <th>State</th>
                      <th>Machine</th>
                      <th>Agent</th>
                      <th>Repository</th>
                      <th>Task</th>
                      <th className="num">Tokens</th>
                      <th className="num">Last active</th>
                      <th>Doing</th>
                      <th>
                        <span className="visually-hidden">Send to another machine</span>
                      </th>
                    </tr>
                  </thead>
                  <tbody>
                    {sessions.map((s) => (
                      <SessionRow
                        key={`${s.machine_id}/${s.id}`}
                        s={s}
                        now={fleet!.now_ms}
                        targets={machines.filter((m) => m.id !== s.machine_id)}
                        sending={sending[`${s.machine_id}/${s.id}`]}
                        onSend={send}
                        onView={() => setViewing(`${s.machine_id}/${s.id}`)}
                      />
                    ))}
                  </tbody>
                </table>
              </div>
            )}
          </section>
          {(() => {
            const v = sessions.find((x) => `${x.machine_id}/${x.id}` === viewing);
            return v ? <SessionView key={viewing} s={v} onClose={() => setViewing("")} onChat={() => (setChatRoom(`dm:${v.machine_id}/${v.id.split("#")[0]}`), setTab("chat"))} /> : null;
          })()}
        </>
      )}
        </div>
      </main>
    </div>
  );
}
