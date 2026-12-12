import { useEffect, useRef, useState } from "react";
import { get, message, post } from "../../shared/api";
import type { Fleet, Session } from "../../shared/types";

/** Start an agent on a machine, optionally on a task. */
export function StartSession({ fleet, task, repo, onDone, onCancel }: { fleet: Fleet; task?: string; repo?: string; onDone: (text: string) => void; onCancel: () => void }) {
  const able = fleet.machines.filter((m) => m.status !== "offline" && m.agents.length > 0 && m.session_adapter && m.session_adapter !== "none");
  const [machine, setMachine] = useState(able.find((m) => m.is_self)?.id ?? able[0]?.id ?? "");
  const m = able.find((x) => x.id === machine);
  const [agent, setAgent] = useState("");
  const [where, setWhere] = useState(repo ?? "");
  const [prompt, setPrompt] = useState("");
  const [worktree, setWorktree] = useState(false);
  const [busy, setBusy] = useState(false);
  const [fail, setFail] = useState("");
  const repos = [...new Set(fleet.sessions.map((s) => s.repo).filter(Boolean))].sort();
  if (able.length === 0) return <p className="muted">No machine can start a session right now: one must be online with Rex and an agent installed.</p>;
  return (
    <form
      className="start-session"
      onSubmit={(e) => {
        e.preventDefault();
        setBusy(true);
        setFail("");
        post("/v1/sessions/start", { machine, repo: where.trim(), agent: m?.agents.includes(agent) ? agent : "", task: task ?? "", prompt, worktree })
          .then(() => onDone(`Started ${agent || m?.agents[0] || "an agent"} in ${where.trim()} on ${m?.name}. It appears under Sessions in a few seconds.`))
          .catch((e) => setFail(`Can't start it: ${message(e)}`))
          .finally(() => setBusy(false));
      }}
    >
      {fail && (
        <p className="banner" role="alert">
          <span aria-hidden="true">✕</span> {fail}
        </p>
      )}
      <div className="filters">
        <label>
          Machine
          <select value={machine} onChange={(e) => setMachine(e.target.value)}>
            {able.map((x) => (
              <option key={x.id} value={x.id}>
                {x.name}
              </option>
            ))}
          </select>
        </label>
        <label>
          Agent
          <select value={m?.agents.includes(agent) ? agent : (m?.agents[0] ?? "")} onChange={(e) => setAgent(e.target.value)}>
            {(m?.agents ?? []).map((a) => (
              <option key={a}>{a}</option>
            ))}
          </select>
        </label>
        <label>
          Repository on {m?.name}
          <input list="start-repos" value={where} onChange={(e) => setWhere(e.target.value)} required placeholder="its folder name" />
          <datalist id="start-repos">
            {repos.map((r) => (
              <option key={r} value={r} />
            ))}
          </datalist>
        </label>
      </div>
      <label>
        {task ? `What to tell it, beyond “work on ${task}” (optional)` : "What to tell it first (optional: with nothing, it waits for you)"}
        <textarea rows={2} value={prompt} onChange={(e) => setPrompt(e.target.value)} />
      </label>
      <label className="check">
        <input type="checkbox" checked={worktree} onChange={(e) => setWorktree(e.target.checked)} /> Work in a fresh worktree, leaving the repository's own checkout alone
      </label>
      <div className="actions">
        <button type="submit" disabled={busy || !where.trim()}>
          {busy ? "Starting…" : "Start session"}
        </button>
        <button type="button" onClick={onCancel}>
          Cancel
        </button>
      </div>
    </form>
  );
}

/** What a session's terminal shows now, with a way to answer it or stop it. */
export function SessionView({ s, onClose, onChat }: { s: Session; onClose: () => void; onChat: () => void }) {
  const [text, setText] = useState<string | null>(null);
  const [fail, setFail] = useState("");
  const [sure, setSure] = useState(false);
  const box = useRef<HTMLPreElement>(null);
  const q = `machine=${s.machine_id}&session=${encodeURIComponent(s.id)}&lines=300`;
  useEffect(() => {
    let live = true;
    const tick = () =>
      get<{ text: string }>(`/v1/sessions/screen?${q}`)
        .then((r) => live && (setText(r.text), setFail("")))
        .catch((e) => live && setFail(message(e)));
    tick();
    const t = setInterval(tick, 2000);
    return () => {
      live = false;
      clearInterval(t);
    };
  }, [q]);
  useEffect(() => {
    if (box.current) box.current.scrollTop = box.current.scrollHeight;
  }, [text]);
  return (
    <section className="card session-view" aria-label={`Terminal of ${s.agent} on ${s.machine_name}`}>
      <header>
        <h2>
          {s.repo || "Session"} <span className="muted small">{s.agent} on {s.machine_name}</span>
        </h2>
        <div className="actions">
          <button onClick={onChat}>Message it</button>
          {sure ? (
            <>
              <span>Ask this agent to exit?</span>
              <button
                className="danger"
                onClick={() =>
                  post("/v1/sessions/stop", { machine: s.machine_id, session: s.id })
                    .then(onClose)
                    .catch((e) => (setFail(message(e)), setSure(false)))
                }
              >
                Yes, stop it
              </button>
              <button onClick={() => setSure(false)}>No</button>
            </>
          ) : (
            <button className="danger" onClick={() => setSure(true)}>
              Stop…
            </button>
          )}
          <button onClick={onClose}>Close</button>
        </div>
      </header>
      {fail && (
        <p className="banner" role="alert">
          <span aria-hidden="true">✕</span> Can't read its terminal: {fail}
        </p>
      )}
      <pre className="screen" ref={box} tabIndex={0} aria-label="Terminal text">
        {text ?? "Reading…"}
      </pre>
      <p className="muted small">The last 300 lines, refreshed every two seconds. Anything that looks like a secret is masked.</p>
    </section>
  );
}
