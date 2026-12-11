import { useCallback, useEffect, useState } from "react";
import { daemon, get, message, post } from "../../shared/api";
import { ago } from "../../shared/format";
import type { Fleet, Memory as Note } from "../../shared/types";

function about(m: Note): string {
  if (m.scope === "repo") return `Repository ${m.repo}`;
  if (m.scope === "machine") return `Machine ${m.machine_name}`;
  return "Everywhere";
}

function from(m: Note, now: number): string {
  const who = m.from_kind === "human" ? "You" : `${m.from_agent || "An agent"} on ${m.from_machine_name}`;
  return `${who}, ${ago(now - m.created_ms)} ago${m.task ? ` · task ${m.task}` : ""}`;
}

type Draft = { text: string; scope: string; repo: string; machine: string };
const EMPTY: Draft = { text: "", scope: "global", repo: "", machine: "" };

/** Where a note applies: everywhere, one repository, or one machine. */
function Scope({ draft, set, fleet, repos }: { draft: Draft; set: (d: Draft) => void; fleet: Fleet; repos: string[] }) {
  return (
    <>
      <label>
        Applies to
        <select value={draft.scope} onChange={(e) => set({ ...draft, scope: e.target.value })}>
          <option value="global">Everywhere</option>
          <option value="repo">One repository</option>
          <option value="machine">One machine</option>
        </select>
      </label>
      {draft.scope === "repo" && (
        <label>
          Repository
          <input list="memory-repos" value={draft.repo} onChange={(e) => set({ ...draft, repo: e.target.value })} required />
          <datalist id="memory-repos">
            {repos.map((r) => (
              <option key={r} value={r} />
            ))}
          </datalist>
        </label>
      )}
      {draft.scope === "machine" && (
        <label>
          Machine
          <select value={draft.machine} onChange={(e) => set({ ...draft, machine: e.target.value })} required>
            <option value="">Choose</option>
            {fleet.machines.map((m) => (
              <option key={m.id} value={m.name}>
                {m.name}
              </option>
            ))}
          </select>
        </label>
      )}
    </>
  );
}

export function Memory({ fleet }: { fleet: Fleet }) {
  const [notes, setNotes] = useState<Note[] | null>(null);
  const [error, setError] = useState("");
  const [fail, setFail] = useState("");
  const [draft, setDraft] = useState<Draft>(EMPTY);
  // The note being reworded, and its new words and scope.
  const [editing, setEditing] = useState<{ id: string; draft: Draft } | null>(null);
  const [find, setFind] = useState("");
  const [gone, setGone] = useState<Note | null>(null);
  const now = Date.now();

  const reload = useCallback(() => {
    get<Note[]>("/v1/memory?status=all")
      .then((n) => (setNotes(n), setError("")))
      .catch((e) => setError(message(e)));
  }, []);
  useEffect(() => {
    reload();
    const t = setInterval(reload, 3000);
    return () => clearInterval(t);
  }, [reload]);

  const act = (what: string, call: Promise<unknown>) =>
    call
      .then(() => (setFail(""), setEditing(null), setGone(null), reload()))
      .catch((e) => setFail(`Can't ${what}: ${message(e)}`));
  const body = (d: Draft) => ({ text: d.text.trim(), scope: d.scope, repo: d.scope === "repo" ? d.repo.trim() : "", machine: d.scope === "machine" ? d.machine : "" });
  const draftOf = (m: Note): Draft => ({ text: m.text, scope: m.scope, repo: m.repo, machine: m.machine_name });

  const held = (notes ?? []).filter((m) => m.status === "held");
  const words = find.toLowerCase().split(/\s+/).filter(Boolean);
  const shared = (notes ?? [])
    .filter((m) => m.status === "approved")
    .filter((m) => words.every((w) => `${m.text} ${m.repo} ${m.machine_name}`.toLowerCase().includes(w)))
    .reverse();
  const repos = [...new Set([...fleet.sessions.map((s) => s.repo), ...(notes ?? []).map((m) => m.repo)].filter(Boolean))].sort();

  const editor = (m: Note, save: string, onSave: (d: Draft) => void) =>
    editing?.id === m.id && (
      <form
        className="filters memory-form"
        onSubmit={(e) => {
          e.preventDefault();
          onSave(editing.draft);
        }}
      >
        <label className="grow">
          Words
          <textarea value={editing.draft.text} maxLength={600} rows={3} onChange={(e) => setEditing({ id: m.id, draft: { ...editing.draft, text: e.target.value } })} required />
        </label>
        <Scope draft={editing.draft} set={(d) => setEditing({ id: m.id, draft: d })} fleet={fleet} repos={repos} />
        <button type="submit">{save}</button>
        <button type="button" className="quiet" onClick={() => setEditing(null)}>
          Cancel
        </button>
      </form>
    );

  return (
    <>
      {error && (
        <p className="banner" role="alert">
          <span aria-hidden="true">✕</span> Can't load the shared memory: {error}
        </p>
      )}
      {fail && (
        <p className="banner" role="alert">
          <span aria-hidden="true">✕</span> {fail}
        </p>
      )}

      <section aria-label="Waiting for your review">
        <h2>Waiting for your review{held.length > 0 && ` (${held.length})`}</h2>
        <p className="muted">Agents proposed these. No agent is shown one until you approve it. Read them as you would a stranger's suggestion.</p>
        {held.map((m) => (
          <article className="card memory is-held" key={m.id}>
            <header>
              <span className="status state-waiting">
                <span aria-hidden="true">!</span> {about(m)}
              </span>
              <span className="muted">
                {from(m, now)} · {m.id}
              </span>
            </header>
            <p className="memory-text">{m.text}</p>
            {editor(m, "Approve with these words", (d) =>
              act(
                `approve ${m.id}`,
                post(`/v1/memory/${m.id}/edit`, body(d)).then(() => post(`/v1/memory/${m.id}/approve`, {})),
              ),
            )}
            {editing?.id !== m.id && (
              <p className="actions">
                <button onClick={() => act(`approve ${m.id}`, post(`/v1/memory/${m.id}/approve`, {}))}>Approve</button>
                <button onClick={() => setEditing({ id: m.id, draft: draftOf(m) })}>Change, then approve</button>
                <button onClick={() => act(`reject ${m.id}`, post(`/v1/memory/${m.id}/reject`, {}))}>Reject</button>
              </p>
            )}
          </article>
        ))}
        {notes && held.length === 0 && <p className="empty">Nothing is waiting.</p>}
      </section>

      <section aria-label="Add a note">
        <h2>Add a note</h2>
        <form
          className="filters memory-form card"
          onSubmit={(e) => {
            e.preventDefault();
            if (!draft.text.trim()) return;
            act("add the note", post("/v1/memory", body(draft)).then(() => setDraft(EMPTY)));
          }}
        >
          <label className="grow">
            One fact or rule every later session should know
            <textarea value={draft.text} maxLength={600} rows={2} onChange={(e) => setDraft({ ...draft, text: e.target.value })} placeholder="Commit locally; never push without asking." />
          </label>
          <Scope draft={draft} set={setDraft} fleet={fleet} repos={repos} />
          <button type="submit" disabled={!draft.text.trim()}>
            Add
          </button>
        </form>
      </section>

      <section aria-label="Shared with every agent">
        <h2>Shared with every agent{notes && ` (${(notes ?? []).filter((m) => m.status === "approved").length})`}</h2>
        <form className="filters" onSubmit={(e) => e.preventDefault()}>
          <label>
            Find
            <input type="search" value={find} onChange={(e) => setFind(e.target.value)} />
          </label>
        </form>
        {shared.map((m) => (
          <article className="card memory" key={m.id}>
            <header>
              <span className="status state-done">
                <span aria-hidden="true">✓</span> {about(m)}
              </span>
              <span className="muted">
                {from(m, now)}
                {m.edited && " · words changed by you"} · {m.id}
              </span>
            </header>
            <p className="memory-text">{m.text}</p>
            {editor(m, "Save", (d) => act(`change ${m.id}`, post(`/v1/memory/${m.id}/edit`, body(d))))}
            {gone?.id === m.id && (
              <p className="actions" role="alertdialog" aria-label="Delete this note">
                Delete this note from every machine?
                <button onClick={() => act(`delete ${m.id}`, daemon("DELETE", `/v1/memory/${m.id}`))}>Yes</button>
                <button onClick={() => setGone(null)}>No</button>
              </p>
            )}
            {editing?.id !== m.id && gone?.id !== m.id && (
              <p className="actions">
                <button className="quiet" onClick={() => setEditing({ id: m.id, draft: draftOf(m) })}>
                  Change
                </button>
                <button className="quiet" onClick={() => setGone(m)}>
                  Delete
                </button>
              </p>
            )}
          </article>
        ))}
        {notes && shared.length === 0 && <p className="empty">{find ? "No note matches." : "No notes yet. Add one above, or approve one an agent proposes."}</p>}
      </section>
    </>
  );
}
