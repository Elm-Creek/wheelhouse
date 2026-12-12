import { useCallback, useEffect, useState } from "react";
import { daemon, get, message, post } from "../../shared/api";
import { ago } from "../../shared/format";
import type { Fleet, Job, JobRun } from "../../shared/types";

const RUN_STATE: Record<JobRun["state"], { glyph: string; label: string; tone: string }> = {
  starting: { glyph: "▶", label: "Starting", tone: "working" },
  running: { glyph: "▶", label: "Running", tone: "working" },
  done: { glyph: "✓", label: "Done", tone: "done" },
  stopped: { glyph: "■", label: "Stopped", tone: "waiting" },
  failed: { glyph: "✕", label: "Failed", tone: "failed" },
};

function tokens(n: number): string {
  return n >= 1000 ? `${(n / 1000).toFixed(n >= 100_000 ? 0 : 1)}k` : String(n);
}

function until(ms: number, now: number): string {
  return ms <= now ? "now" : `in ${ago(ms - now)}`;
}

function LastRun({ job, now }: { job: Job; now: number }) {
  const r = job.runs[0];
  if (!r) return <span className="muted">Never run</span>;
  const s = RUN_STATE[r.state];
  return (
    <span>
      <span className={`status state-${s.tone}`}>
        <span aria-hidden="true">{s.glyph}</span> {s.label}
      </span>{" "}
      on {r.machine_name}
      {r.ended_ms ? `, ${ago(now - r.ended_ms)} ago` : ` for ${ago(now - r.started_ms)}`}
      {r.reason && ` (${r.reason})`}
      {r.tokens > 0 && <span className="muted"> · {tokens(r.tokens)} of {tokens(job.budget_tokens)} tokens</span>}
    </span>
  );
}

function JobRow({ job, fleet, onChanged, onError }: { job: Job; fleet: Fleet; onChanged: () => void; onError: (e: string) => void }) {
  const [editing, setEditing] = useState(false);
  const overBudget = /budget/i.test(`${job.runs[0]?.state ?? ""} ${job.runs[0]?.reason ?? ""}`);
  const [confirm, setConfirm] = useState(false);
  const now = fleet.now_ms;
  const running = job.runs[0] && !job.runs[0].ended_ms && job.runs[0].state !== "failed";
  const run = async (machine?: string) => {
    try {
      await post(`/v1/jobs/${job.id}/run`, { machine });
      onChanged();
    } catch (e) {
      onError(`Can't start ${job.name}: ${message(e)}`);
    }
  };
  const others = fleet.machines.filter((m) => !job.machines.includes(m.id) && m.status !== "offline");
  return (
    <li className={job.missed ? "job missed" : "job"}>
      <div className="job-head">
        <strong>{job.name}</strong>
        <span className="muted">
          {job.id} · {job.repo} · {job.agent} · budget {tokens(job.budget_tokens)} tokens
        </span>
      </div>
      <p className="job-what">{job.instructions}</p>
      <dl className="job-facts">
        {job.kind === "schedule" ? (
          <>
            <div>
              <dt>Runs</dt>
              <dd>{job.when}</dd>
            </div>
            <div>
              <dt>Next run</dt>
              <dd>{until(job.next_ms, now)}</dd>
            </div>
          </>
        ) : (
          <>
            <div>
              <dt>Machines</dt>
              <dd>{job.machine_names.length ? job.machine_names.join(", ") : "Any that is idle"}</dd>
            </div>
            <div>
              <dt>May run again</dt>
              <dd>{job.runs.length === 0 ? "when a machine is idle" : until(job.next_ms, now)}</dd>
            </div>
          </>
        )}
        <div>
          <dt>Last run</dt>
          <dd>
            <LastRun job={job} now={now} />
          </dd>
        </div>
      </dl>
      {job.missed && (
        <p className="job-missed">
          <span aria-hidden="true">!</span> Missed its last run: {job.machine_names[0]} was not available.
        </p>
      )}
      {job.runs[0]?.result && <p className="job-result">{job.runs[0].result}</p>}
      <div className="actions">
        <button disabled={!!running} onClick={() => run()}>
          Run now
        </button>
        <button onClick={() => setEditing(true)}>Edit</button>
        {job.kind === "schedule" &&
          others.map((m) => (
            <button key={m.id} disabled={!!running} onClick={() => run(m.id)}>
              Run on {m.name}
            </button>
          ))}
        {confirm ? (
          <>
            <button
              className="danger"
              onClick={async () => {
                try {
                  await daemon("DELETE", `/v1/jobs/${job.id}`);
                  onChanged();
                } catch (e) {
                  onError(`Can't remove ${job.name}: ${message(e)}`);
                }
              }}
            >
              Remove job
            </button>
            <button onClick={() => setConfirm(false)}>Keep job</button>
          </>
        ) : (
          <button className="quiet" onClick={() => setConfirm(true)}>
            Remove…
          </button>
        )}
      </div>
      {overBudget && !editing && (
        <p className="muted small">
          The last run stopped at its token budget of {job.budget_tokens.toLocaleString()}. <button className="quiet" onClick={() => setEditing(true)}>Raise the budget</button> and run it again.
        </p>
      )}
      {editing && <NewJob fleet={fleet} job={job} onCancel={() => setEditing(false)} onDone={() => (setEditing(false), onChanged())} />}
    </li>
  );
}

function NewJob({ fleet, job, onDone, onCancel }: { fleet: Fleet; job?: Job; onDone: () => void; onCancel: () => void }) {
  const [f, setF] = useState(
    job
      ? { kind: job.kind, name: job.name, repo: job.repo, instructions: job.instructions, agent: job.agent, machine: job.machines[0] ?? "", budget: job.budget_tokens / 1000, hours: job.min_interval_s / 3600 || 24, when: job.when || "daily 07:30" }
      : { kind: "idle", name: "", repo: "", instructions: "", agent: "claude-code", machine: "", budget: 200, hours: 24, when: "daily 07:30" },
  );
  const [error, setError] = useState("");
  const set = (k: keyof typeof f, v: string | number) => setF((x) => ({ ...x, [k]: v }));
  const submit = async (e: React.FormEvent) => {
    e.preventDefault();
    if (!f.repo.trim() || !f.instructions.trim()) return setError("Give the job a repository and instructions.");
    if (f.kind === "schedule" && !f.machine) return setError("Choose the machine this schedule belongs to.");
    try {
      await post(job ? `/v1/jobs/${job.id}` : "/v1/jobs", {
        kind: f.kind,
        name: f.name.trim(),
        repo: f.repo.trim(),
        instructions: f.instructions.trim(),
        agent: f.agent,
        machines: f.machine ? [f.machine] : [],
        budget_tokens: Math.round(f.budget * 1000),
        min_interval_s: Math.round(f.hours * 3600),
        when: f.when,
      });
      onDone();
    } catch (err) {
      setError(`Can't ${job ? "save" : "add"} the job: ${message(err)}`);
    }
  };
  const agents = [...new Set(fleet.machines.flatMap((m) => m.agents))];
  return (
    <form className="card new-job" onSubmit={submit}>
      <h2>{job ? `Change ${job.name}` : "New job"}</h2>
      <fieldset hidden={!!job}>
        <legend>When it runs</legend>
        <label className="check">
          <input type="radio" name="kind" checked={f.kind === "idle"} onChange={() => set("kind", "idle")} /> When a machine is idle
        </label>
        <label className="check">
          <input type="radio" name="kind" checked={f.kind === "schedule"} onChange={() => set("kind", "schedule")} /> On one machine's schedule
        </label>
      </fieldset>
      <div className="row">
        <label>
          Name
          <input value={f.name} onChange={(e) => set("name", e.target.value)} placeholder="Dependency check" />
        </label>
        <label>
          Repository
          <input value={f.repo} onChange={(e) => set("repo", e.target.value)} />
        </label>
        <label>
          Agent
          <select value={f.agent} onChange={(e) => set("agent", e.target.value)}>
            {(agents.length ? agents : ["claude-code"]).map((a) => (
              <option key={a}>{a}</option>
            ))}
          </select>
        </label>
      </div>
      <label>
        Instructions for the agent
        <textarea value={f.instructions} onChange={(e) => set("instructions", e.target.value)} />
      </label>
      <div className="row">
        <label>
          {f.kind === "idle" ? "Machine" : "Machine it belongs to"}
          <select value={f.machine} onChange={(e) => set("machine", e.target.value)}>
            <option value="">{f.kind === "idle" ? "Any idle machine" : "Choose a machine"}</option>
            {fleet.machines.map((m) => (
              <option key={m.id} value={m.id}>
                {m.name}
              </option>
            ))}
          </select>
        </label>
        {f.kind === "idle" ? (
          <label>
            Least hours between runs
            <input type="number" min="0.1" step="any" value={f.hours} onChange={(e) => set("hours", Number(e.target.value))} />
          </label>
        ) : (
          <label>
            Schedule, in that machine's local time
            <input value={f.when} onChange={(e) => set("when", e.target.value)} placeholder="daily 07:30, weekdays 07:30, mon,thu 07:30, every 6h" />
          </label>
        )}
        <label>
          Token budget, thousands
          <input type="number" min="1" step="any" value={f.budget} onChange={(e) => set("budget", Number(e.target.value))} />
        </label>
      </div>
      {error && (
        <p className="banner" role="alert">
          <span aria-hidden="true">✕</span> {error}
        </p>
      )}
      <div className="actions">
        <button className="primary">{job ? "Save changes" : "Add job"}</button>
        <button type="button" onClick={onCancel}>
          Cancel
        </button>
      </div>
    </form>
  );
}

export function Jobs({ fleet }: { fleet: Fleet }) {
  const [jobs, setJobs] = useState<Job[] | null>(null);
  const [error, setError] = useState("");
  const [adding, setAdding] = useState(false);
  const load = useCallback(
    () =>
      get<Job[]>("/v1/jobs")
        .then(setJobs)
        .catch((e) => setError(`Can't load jobs: ${message(e)}`)),
    [],
  );
  useEffect(() => {
    load();
    const timer = setInterval(load, 2000);
    return () => clearInterval(timer);
  }, [load]);

  const idle = (jobs ?? []).filter((j) => j.kind === "idle");
  const row = (j: Job) => <JobRow key={j.id} job={j} fleet={fleet} onChanged={load} onError={setError} />;
  return (
    <div className="jobs">
      {error && (
        <p className="banner" role="alert">
          <span aria-hidden="true">✕</span> {error}
          <button className="quiet" onClick={() => setError("")}>
            Dismiss
          </button>
        </p>
      )}
      {adding ? (
        <NewJob fleet={fleet} onCancel={() => setAdding(false)} onDone={() => (setAdding(false), load())} />
      ) : (
        <div className="actions">
          <button className="primary" onClick={() => setAdding(true)}>
            New job
          </button>
        </div>
      )}
      <section className="card" aria-labelledby="idle-title">
        <h2 id="idle-title">Idle queue</h2>
        <p className="sub">Work a machine picks up when it has had no working session and a quiet processor for a while.</p>
        {idle.length === 0 ? <p className="empty">{jobs ? "Nothing in the idle queue." : "Loading…"}</p> : <ul className="job-list">{idle.map(row)}</ul>}
      </section>
      {fleet.machines.map((m) => {
        const mine = (jobs ?? []).filter((j) => j.kind === "schedule" && j.machines[0] === m.id).sort((a, b) => a.next_ms - b.next_ms);
        return (
          <section className="card" key={m.id} aria-label={`Schedule for ${m.name}`}>
            <h2>{m.name}'s schedule</h2>
            {mine.length === 0 ? <p className="empty">Nothing scheduled on {m.name}.</p> : <ul className="job-list">{mine.map(row)}</ul>}
          </section>
        );
      })}
    </div>
  );
}
