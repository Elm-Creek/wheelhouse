import { useCallback, useEffect, useMemo, useState } from "react";
import { daemon, get, message, post } from "../../shared/api";
import { ago } from "../../shared/format";
import { StartSession } from "./Sessions";
import type { Fleet, Task, TaskStatus } from "../../shared/types";

const COLUMNS: { status: TaskStatus; label: string; glyph: string }[] = [
  { status: "backlog", label: "Backlog", glyph: "○" },
  { status: "ready", label: "Ready", glyph: "◇" },
  { status: "claimed", label: "Claimed", glyph: "◆" },
  { status: "in_progress", label: "In progress", glyph: "▶" },
  { status: "needs_review", label: "Needs review", glyph: "◐" },
  { status: "done", label: "Done", glyph: "✓" },
  { status: "failed", label: "Failed", glyph: "✕" },
];

const PRIORITY = ["Urgent", "High", "Normal", "Low"];

type Names = Record<string, string>;

function ownerText(t: Task, names: Names): string {
  if (!t.owner) return "";
  if (t.owner.kind === "human") return "You";
  return `${t.owner.agent || "session"} on ${names[t.owner.machine] ?? t.owner.machine.slice(0, 8)}`;
}

function dueText(due: string): string {
  const d = new Date(`${due}T12:00:00`);
  return Number.isNaN(d.getTime()) ? due : d.toLocaleDateString(undefined, { month: "short", day: "numeric" });
}

function Card({ t, names, now, onOpen, picked, onPick }: { t: Task; names: Names; now: number; onOpen: () => void; picked?: boolean; onPick?: (on: boolean) => void }) {
  const closed = t.status === "done" || t.status === "failed";
  return (
    <li className={onPick ? "pickable" : undefined}>
      {onPick && <input type="checkbox" aria-label={`Select ${t.id} ${t.title}`} checked={!!picked} onChange={(e) => onPick(e.target.checked)} />}
      <button
        className={`task-card p${t.priority}`}
        onClick={onOpen}
        draggable={!closed}
        onDragStart={(e) => {
          e.dataTransfer.setData("text/wheelhouse-task", t.id);
          e.dataTransfer.effectAllowed = "move";
        }}
      >
        <span className="task-title">{t.title}</span>
        <span className="task-meta">
          <span className="task-id">{t.id}</span>
          <span>{PRIORITY[t.priority] ?? "Normal"}</span>
          {t.repo && <span>{t.repo}</span>}
          <span>{ago(now - t.updated_ms)} ago</span>
        </span>
        {t.owner && <span className="task-owner">{ownerText(t, names)}</span>}
        {t.due && !closed && (
          <span className={t.overdue ? "task-warn" : "task-link"}>
            {t.overdue && <span aria-hidden="true">! </span>}
            {t.overdue ? "Was due" : "Due"} {dueText(t.due)}
          </span>
        )}
        {t.blocked_by.length > 0 && <span className="task-link">Waits for {t.blocked_by.join(", ")}</span>}
        {t.tags.length > 0 && (
          <span className="tags">
            {t.tags.map((tag) => (
              <span className="tag" key={tag}>
                {tag}
              </span>
            ))}
          </span>
        )}
        {t.links
          .filter((l) => l.provider !== "url")
          .map((l) => (
            <span className="task-link" key={l.url}>
              {l.provider} {l.reference}
              {l.status && ` · ${l.status}`}
            </span>
          ))}
        {t.mismatch && (
          <span className="task-warn">
            <span aria-hidden="true">!</span> Outside ticket closed
          </span>
        )}
      </button>
    </li>
  );
}

const ids = (text: string) => text.split(/[\s,]+/).map((s) => s.trim()).filter(Boolean);

function NewTask({ onDone, onCancel }: { onDone: (t: Task) => void; onCancel: () => void }) {
  const [form, setForm] = useState({ title: "", url: "", description: "", repo: "", priority: 2, tags: "", due: "", after: "", backlog: false, auto_reassign: false });
  const [busy, setBusy] = useState(false);
  const [error, setError] = useState("");
  const set = (k: keyof typeof form, v: string | number | boolean) => setForm((f) => ({ ...f, [k]: v }));
  const submit = async (e: React.FormEvent) => {
    e.preventDefault();
    if (!form.title.trim() && !form.url.trim()) return setError("Give the task a title, or paste a ticket link to create it from.");
    setBusy(true);
    setError("");
    try {
      const tags = form.tags.split(",").map((s) => s.trim()).filter(Boolean);
      onDone(
        await post<Task>("/v1/tasks", {
          title: form.title.trim(),
          url: form.url.trim() || undefined,
          description: form.description.trim() || undefined,
          repo: form.repo.trim() || undefined,
          priority: form.priority,
          tags: tags.length ? tags : undefined,
          due: form.due || undefined,
          after: ids(form.after).length ? ids(form.after) : undefined,
          status: form.backlog ? "backlog" : undefined,
          auto_reassign: form.auto_reassign || undefined,
        }),
      );
    } catch (err) {
      setError(`Can't create the task: ${message(err)}`);
      setBusy(false);
    }
  };
  return (
    <form className="card new-task" onSubmit={submit}>
      <h2>New task</h2>
      <label>
        Title
        <input value={form.title} onChange={(e) => set("title", e.target.value)} autoFocus />
      </label>
      <label>
        Ticket link (optional). A GitHub, Linear, Jira, GitLab or Sentry link fills in the title and a summary.
        <input value={form.url} onChange={(e) => set("url", e.target.value)} placeholder="https://github.com/owner/repo/issues/12" />
      </label>
      <label>
        Description
        <textarea value={form.description} onChange={(e) => set("description", e.target.value)} />
      </label>
      <div className="row">
        <label>
          Repository
          <input value={form.repo} onChange={(e) => set("repo", e.target.value)} />
        </label>
        <label>
          Priority
          <select value={form.priority} onChange={(e) => set("priority", Number(e.target.value))}>
            {PRIORITY.map((p, i) => (
              <option key={p} value={i}>
                {p}
              </option>
            ))}
          </select>
        </label>
        <label>
          Required machine tags, comma separated
          <input value={form.tags} onChange={(e) => set("tags", e.target.value)} placeholder="local-llm" />
        </label>
      </div>
      <div className="row">
        <label>
          Due (optional)
          <input type="date" value={form.due} onChange={(e) => set("due", e.target.value)} />
        </label>
        <label>
          Waits for these tasks to be done first (ids, comma separated)
          <input value={form.after} onChange={(e) => set("after", e.target.value)} placeholder="T-abc123" />
        </label>
      </div>
      <label className="check">
        <input type="checkbox" checked={form.backlog} onChange={(e) => set("backlog", e.target.checked)} />
        Put it in the backlog instead of Ready
      </label>
      <label className="check">
        <input type="checkbox" checked={form.auto_reassign} onChange={(e) => set("auto_reassign", e.target.checked)} />
        If its machine goes offline, let another machine pick it up without asking
      </label>
      {error && (
        <p className="banner" role="alert">
          <span aria-hidden="true">✕</span> {error}
        </p>
      )}
      <div className="actions">
        <button className="primary" disabled={busy}>
          {busy ? "Creating…" : "Create task"}
        </button>
        <button type="button" onClick={onCancel}>
          Cancel
        </button>
      </div>
    </form>
  );
}

function Detail({ id, names, now, fleet, onClose, onChanged }: { id: string; names: Names; now: number; fleet: Fleet | null; onClose: () => void; onChanged: () => void }) {
  const [starting, setStarting] = useState(false);
  const [started, setStarted] = useState("");
  const [task, setTask] = useState<Task | null>(null);
  const [error, setError] = useState("");
  const [comment, setComment] = useState("");
  const [link, setLink] = useState("");
  const [full, setFull] = useState<string | null>(null);
  const [confirmDelete, setConfirmDelete] = useState(false);
  const [plan, setPlan] = useState<{ due: string; after: string } | null>(null);

  useEffect(() => {
    let live = true;
    const load = () =>
      get<Task>(`/v1/tasks/${id}`)
        .then((t) => live && setTask(t))
        .catch((e) => live && setError(message(e)));
    load();
    const timer = setInterval(load, 2000);
    return () => {
      live = false;
      clearInterval(timer);
    };
  }, [id]);

  const act = async (what: string, run: () => Promise<Task>) => {
    setError("");
    try {
      setTask(await run());
      onChanged();
    } catch (e) {
      setError(`Can't ${what}: ${message(e)}`);
    }
  };
  const go = (verb: string, body: unknown = {}) => post<Task>(`/v1/tasks/${id}/${verb}`, body);

  if (!task) {
    return (
      <aside className="card detail">
        <p className="empty">{error || "Loading…"}</p>
        <button onClick={onClose}>Close</button>
      </aside>
    );
  }
  const closed = task.status === "done" || task.status === "failed";
  const col = COLUMNS.find((c) => c.status === task.status)!;
  return (
    <aside className="card detail" aria-label={`Task ${task.id}`}>
      <header>
        <div>
          <span className="task-id">{task.id}</span>
          <h2>{task.title}</h2>
        </div>
        <button onClick={onClose}>Close</button>
      </header>
      <p className="detail-status">
        <span className={`status task-${task.status}`}>
          <span aria-hidden="true">{col.glyph}</span> {col.label}
        </span>
        {task.owner && <span> · held by {ownerText(task, names)}</span>}
        <span className="muted"> · {PRIORITY[task.priority]} priority{task.repo && ` · ${task.repo}`}{task.parent && ` · part of ${task.parent}`}</span>
      </p>
      {task.mismatch && (
        <p className="banner">
          <span aria-hidden="true">!</span> {task.mismatch}
        </p>
      )}
      {plan ? (
        <form
          className="row plan"
          onSubmit={(e) => {
            e.preventDefault();
            act("save the due day and what it waits for", () => go("update", { due: plan.due, after: ids(plan.after) })).then(() => setPlan(null));
          }}
        >
          <label>
            Due
            <input type="date" value={plan.due} onChange={(e) => setPlan({ ...plan, due: e.target.value })} />
          </label>
          <label>
            Waits for (task ids, comma separated)
            <input value={plan.after} onChange={(e) => setPlan({ ...plan, after: e.target.value })} placeholder="T-abc123" />
          </label>
          <button className="primary">Save</button>
          <button type="button" onClick={() => setPlan(null)}>
            Cancel
          </button>
        </form>
      ) : (
        <p className="detail-plan">
          {task.due ? (
            <span className={task.overdue ? "task-warn" : undefined}>
              {task.overdue ? "Was due" : "Due"} {dueText(task.due)}
            </span>
          ) : (
            <span className="muted">No due day</span>
          )}
          {" · "}
          {task.after.length === 0 ? (
            <span className="muted">Waits for nothing</span>
          ) : task.blocked_by.length > 0 ? (
            <span>Waits for {task.blocked_by.join(", ")}; agents cannot claim it until then</span>
          ) : (
            <span className="muted">What it waited for ({task.after.join(", ")}) is done</span>
          )}{" "}
          <button className="quiet" onClick={() => setPlan({ due: task.due, after: task.after.join(", ") })}>
            Change
          </button>
        </p>
      )}
      {error && (
        <p className="banner" role="alert">
          <span aria-hidden="true">✕</span> {error}
        </p>
      )}
      {task.description && <p className="prose">{task.description}</p>}
      {task.summary && <p className="prose"><strong>Summary:</strong> {task.summary}</p>}
      {task.handoff_note && <p className="prose"><strong>Handoff note:</strong> {task.handoff_note}</p>}

      {started && (
        <p className="notice" role="status">
          <span aria-hidden="true">✓</span> {started}
        </p>
      )}
      {starting && fleet && <StartSession fleet={fleet} task={task.id} repo={task.repo} onCancel={() => setStarting(false)} onDone={(t) => (setStarting(false), setStarted(t))} />}
      <div className="actions">
        {!task.owner && !closed && fleet && !starting && (
          <button className="strong" onClick={() => setStarting(true)}>
            Start a session on this task
          </button>
        )}
        <button onClick={() => act("change the task", () => go("update", { auto_reassign: !task.auto_reassign }))}>{task.auto_reassign ? "Stop auto-reassign" : "Auto-reassign if its machine goes offline"}</button>
        {task.status === "backlog" && <button onClick={() => act("move the task", () => go("update", { status: "ready" }))}>Move to Ready</button>}
        {task.status === "ready" && <button onClick={() => act("move the task", () => go("update", { status: "backlog" }))}>Move to Backlog</button>}
        {task.owner && !closed && <button onClick={() => act("release the task", () => go("release"))}>Release to Ready</button>}
        {task.status === "needs_review" && (
          <button className="primary" onClick={() => act("approve the task", () => go("complete", { summary: task.summary }))}>
            Approve as done
          </button>
        )}
        {!closed && task.status !== "needs_review" && <button onClick={() => act("mark the task done", () => go("complete", { summary: "" }))}>Mark done</button>}
        {closed && <button onClick={() => act("reopen the task", () => go("update", { status: "ready" }))}>Reopen</button>}
        {confirmDelete ? (
          <>
            <button
              className="danger"
              onClick={async () => {
                try {
                  await daemon("DELETE", `/v1/tasks/${id}`);
                  onChanged();
                  onClose();
                } catch (e) {
                  setError(`Can't delete the task: ${message(e)}`);
                }
              }}
            >
              Delete task
            </button>
            <button onClick={() => setConfirmDelete(false)}>Keep task</button>
          </>
        ) : (
          <button className="quiet" onClick={() => setConfirmDelete(true)}>
            Delete…
          </button>
        )}
      </div>

      <h3>Links</h3>
      {task.links.length === 0 && <p className="muted">No outside tickets or links.</p>}
      <ul className="links">
        {task.links.map((l) => (
          <li key={l.url}>
            {l.provider !== "url" && (
              <span>
                {l.provider} {l.reference}: {l.title} {l.status && <span className="tag">{l.status}</span>} {l.assignee && <span className="muted">{l.assignee}</span>}
              </span>
            )}
            <code>{l.url}</code>
            {l.provider !== "url" && (
              <button
                className="quiet"
                onClick={async () => {
                  try {
                    setFull((await post<{ text: string }>(`/v1/tasks/${id}/links/fetch`, { url: l.url })).text);
                  } catch (e) {
                    setError(`Can't read the ticket: ${message(e)}`);
                  }
                }}
              >
                Read full ticket
              </button>
            )}
          </li>
        ))}
      </ul>
      {full !== null && <pre className="ticket">{full}</pre>}
      <form
        className="inline"
        onSubmit={(e) => {
          e.preventDefault();
          if (link.trim()) act("add the link", () => go("links", { url: link.trim() })).then(() => setLink(""));
        }}
      >
        <input aria-label="Link to add" value={link} onChange={(e) => setLink(e.target.value)} placeholder="Paste a ticket or page link" />
        <button>Add link</button>
      </form>

      <h3>Comments</h3>
      {task.comments.length === 0 && <p className="muted">No comments yet.</p>}
      <ul className="comments">
        {task.comments.map((c, i) => (
          <li key={i}>
            <span className="muted">
              {c.by === "human" ? "You" : c.by} on {names[c.machine] ?? "another machine"} · {ago(now - c.ts_ms)} ago
            </span>
            <p>{c.body}</p>
          </li>
        ))}
      </ul>
      <form
        className="inline"
        onSubmit={(e) => {
          e.preventDefault();
          if (comment.trim()) act("add the comment", () => go("comment", { body: comment.trim() })).then(() => setComment(""));
        }}
      >
        <input aria-label="Comment" value={comment} onChange={(e) => setComment(e.target.value)} placeholder="Add a comment" />
        <button>Comment</button>
      </form>
      {task.lost_claims.length > 0 && (
        <p className="muted">
          {task.lost_claims.length} other claim{task.lost_claims.length > 1 ? "s" : ""} lost the race for this task.
        </p>
      )}
    </aside>
  );
}

// The board in a window of its own, so it can stay in view beside the rest.
async function openTasksWindow() {
  if ("__TAURI_INTERNALS__" in window) {
    const { invoke } = await import("@tauri-apps/api/core");
    await invoke("open_tasks_window").catch(() => {});
  } else {
    window.open(`${location.pathname}#tasks-window`, "wheelhouse-tasks", "width=1280,height=820");
  }
}

export function Tasks({ fleet, solo, openId }: { fleet: Fleet | null; solo?: boolean; openId?: string }) {
  const [tasks, setTasks] = useState<Task[] | null>(null);
  const [error, setError] = useState<string | null>(null);
  const [open, setOpen] = useState<string | null>(openId || null);
  const [creating, setCreating] = useState(false);
  const [filter, setFilter] = useState({ repo: "", machine: "", text: "" });
  const [picking, setPicking] = useState(false);
  const [picked, setPicked] = useState<string[]>([]);
  const [over, setOver] = useState("");
  const [note, setNote] = useState("");

  // Where a card may be dropped, and what dropping it there does.
  const drop = (status: string): ((t: Task) => Promise<unknown>) | null =>
    status === "backlog" || status === "ready"
      ? (t) => post(`/v1/tasks/${t.id}/update`, { status })
      : status === "done"
        ? (t) => post(`/v1/tasks/${t.id}/complete`, { summary: t.summary })
        : null;
  const moveAll = async (what: string, list: Task[], run: (t: Task) => Promise<unknown>) => {
    const failed: string[] = [];
    for (const t of list) {
      try {
        await run(t);
      } catch (e) {
        failed.push(`${t.id}: ${message(e)}`);
      }
    }
    setNote(failed.length ? `Couldn't ${what} ${failed.length} of ${list.length}. ${failed.join(" · ")}` : "");
    load();
  };

  const load = useCallback(
    () =>
      get<Task[]>("/v1/tasks?all=true")
        .then((t) => (setTasks(t), setError(null)))
        .catch((e) => setError(message(e))),
    [],
  );
  useEffect(() => {
    load();
    const timer = setInterval(load, 1500);
    return () => clearInterval(timer);
  }, [load]);

  const names: Names = useMemo(() => Object.fromEntries((fleet?.machines ?? []).map((m) => [m.id, m.name])), [fleet]);
  const now = fleet?.now_ms ?? Date.now();
  const repos = useMemo(() => [...new Set((tasks ?? []).map((t) => t.repo).filter(Boolean))].sort(), [tasks]);
  const shown = (tasks ?? []).filter(
    (t) =>
      (!filter.repo || t.repo === filter.repo) &&
      (!filter.machine || t.owner?.machine === filter.machine) &&
      (!filter.text || `${t.id} ${t.title} ${t.description}`.toLowerCase().includes(filter.text.toLowerCase())),
  );
  const week = 7 * 86_400_000;

  return (
    <section className="tasks-tab" aria-label="Tasks">
      <div className="tasks-bar">
        <p className="muted">{shown.filter((t) => t.status !== "done" && t.status !== "failed").length} open</p>
        <div className="filters">
          <input aria-label="Search tasks" placeholder="Search" value={filter.text} onChange={(e) => setFilter({ ...filter, text: e.target.value })} />
          <select aria-label="Repository" value={filter.repo} onChange={(e) => setFilter({ ...filter, repo: e.target.value })}>
            <option value="">All repositories</option>
            {repos.map((r) => (
              <option key={r}>{r}</option>
            ))}
          </select>
          <select aria-label="Machine" value={filter.machine} onChange={(e) => setFilter({ ...filter, machine: e.target.value })}>
            <option value="">All machines</option>
            {(fleet?.machines ?? []).map((m) => (
              <option key={m.id} value={m.id}>
                {m.name}
              </option>
            ))}
          </select>
          {!solo && (
            <button className="quiet" onClick={openTasksWindow}>
              Open in its own window
            </button>
          )}
          <button className="quiet" aria-pressed={picking} onClick={() => (setPicking(!picking), setPicked([]))}>
            {picking ? "Done selecting" : "Select several"}
          </button>
          <button className="primary" onClick={() => setCreating(true)}>
            New task
          </button>
        </div>
      </div>
      {picking && (
        <div className="bulk" role="toolbar" aria-label="Change the selected tasks">
          <strong>{picked.length} selected</strong>
          {(() => {
            const list = (tasks ?? []).filter((t) => picked.includes(t.id));
            const off = list.length === 0;
            const go = (what: string, run: (t: Task) => Promise<unknown>) => moveAll(what, list, run).then(() => setPicked([]));
            return (
              <>
                <button disabled={off} onClick={() => go("move", drop("ready")!)}>
                  Move to Ready
                </button>
                <button disabled={off} onClick={() => go("move", drop("backlog")!)}>
                  Move to Backlog
                </button>
                <button disabled={off} onClick={() => go("finish", drop("done")!)}>
                  Mark done
                </button>
                <label>
                  Priority
                  <select value="" disabled={off} onChange={(e) => e.target.value && go("change", (t) => post(`/v1/tasks/${t.id}/update`, { priority: Number(e.target.value) }))}>
                    <option value="">Set to…</option>
                    {PRIORITY.map((p, i) => (
                      <option key={p} value={i}>
                        {p}
                      </option>
                    ))}
                  </select>
                </label>
                <button className="quiet" onClick={() => setPicked(shown.filter((t) => t.status !== "done" && t.status !== "failed").map((t) => t.id))}>
                  Select all open
                </button>
              </>
            );
          })()}
          <span className="muted small">Deleting stays one task at a time, since each asks you to confirm it is you.</span>
        </div>
      )}
      {note && (
        <p className="banner" role="alert">
          <span aria-hidden="true">✕</span> {note}{" "}
          <button className="quiet" onClick={() => setNote("")}>
            Dismiss
          </button>
        </p>
      )}
      {!picking && <p className="muted small">Drag a card to Backlog, Ready or Done to move it. The other columns fill as agents claim, work and ask for review.</p>}

      {error && (
        <p className="banner" role="alert">
          <span aria-hidden="true">✕</span> Can't load tasks: {error}
        </p>
      )}
      {creating && (
        <NewTask
          onCancel={() => setCreating(false)}
          onDone={(t) => {
            setCreating(false);
            setOpen(t.id);
            load();
          }}
        />
      )}

      <div className={open ? "layout with-detail" : "layout"}>
        <section className="board" aria-label="Task board">
          {COLUMNS.map((c) => {
            const all = shown.filter((t) => t.status === c.status).sort((a, b) => a.priority - b.priority || b.updated_ms - a.updated_ms);
            // Finished columns keep only the last week in view.
            const list = c.status === "done" || c.status === "failed" ? all.filter((t) => now - t.updated_ms < week) : all;
            return (
              <div
                className={over === c.status ? "column drop-here" : "column"}
                key={c.status}
                onDragOver={(e) => {
                  if (drop(c.status) && e.dataTransfer.types.includes("text/wheelhouse-task")) {
                    e.preventDefault();
                    setOver(c.status);
                  }
                }}
                onDragLeave={() => setOver("")}
                onDrop={(e) => {
                  e.preventDefault();
                  setOver("");
                  const t = (tasks ?? []).find((x) => x.id === e.dataTransfer.getData("text/wheelhouse-task"));
                  const run = drop(c.status);
                  if (t && run && t.status !== c.status) moveAll("move", [t], run);
                }}
              >
                <h2>
                  <span className={`status task-${c.status}`}>
                    <span aria-hidden="true">{c.glyph}</span> {c.label}
                  </span>
                  <span className="count">{list.length}</span>
                </h2>
                <ul>
                  {list.map((t) => (
                    <Card
                      key={t.id}
                      t={t}
                      names={names}
                      now={now}
                      onOpen={() => setOpen(t.id)}
                      picked={picked.includes(t.id)}
                      onPick={picking && c.status !== "done" && c.status !== "failed" ? (on) => setPicked(on ? [...picked, t.id] : picked.filter((x) => x !== t.id)) : undefined}
                    />
                  ))}
                </ul>
                {list.length === 0 && <p className="empty">{tasks ? (all.length ? "None this week" : "None") : "Loading…"}</p>}
              </div>
            );
          })}
        </section>
        {open && <Detail key={open} id={open} names={names} now={now} fleet={fleet} onClose={() => setOpen(null)} onChanged={load} />}
      </div>
    </section>
  );
}
