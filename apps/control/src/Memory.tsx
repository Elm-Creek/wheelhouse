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
  const who = m.from_kind === "human" ? "you" : `${m.from_agent || "an agent"} on ${m.from_machine_name}`;
  return `${who}, ${ago(now - m.created_ms)} ago${m.task ? ` · task ${m.task}` : ""}`;
}

type Draft = { text: string; scope: string; repo: string; machine: string; expires: string };
const EMPTY: Draft = { text: "", scope: "global", repo: "", machine: "", expires: "" };

const day = (d: string) => new Date(d + "T12:00:00").toLocaleDateString(undefined, { year: "numeric", month: "short", day: "numeric" });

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

export function Memory({ fleet, find: asked }: { fleet: Fleet; find?: string }) {
  const [notes, setNotes] = useState<Note[] | null>(null);
  const [error, setError] = useState("");
  const [fail, setFail] = useState("");
  const [draft, setDraft] = useState<Draft>(EMPTY);
  // The note being reworded, and its new words and scope.
  const [editing, setEditing] = useState<{ id: string; draft: Draft } | null>(null);
  const [find, setFind] = useState(asked ?? "");
  const [gone, setGone] = useState<Note | null>(null);
  // Which notes the list shows: "" for all, or one place a note applies to.
  const [only, setOnly] = useState("");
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
  const body = (d: Draft) => ({ text: d.text.trim(), scope: d.scope, repo: d.scope === "repo" ? d.repo.trim() : "", machine: d.scope === "machine" ? d.machine : "", expires: d.expires });
  const draftOf = (m: Note): Draft => ({ text: m.text, scope: m.scope, repo: m.repo, machine: m.machine_name, expires: m.expires });

  const held = (notes ?? []).filter((m) => m.status === "held");
  const words = find.toLowerCase().split(/\s+/).filter(Boolean);
  const approved = (notes ?? []).filter((m) => m.status === "approved");
  const places = [...new Set(approved.map(about))].sort((a, b) => (a === "Everywhere" ? -1 : b === "Everywhere" ? 1 : a.localeCompare(b)));
  const shared = approved
    .filter((m) => !only || !places.includes(only) || about(m) === only)
    .filter((m) => words.every((w) => `${m.id} ${m.text} ${m.repo} ${m.machine_name}`.toLowerCase().includes(w)))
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
        <label>
          Last day agents get it (empty for no end)
          <input type="date" value={editing.draft.expires} onChange={(e) => setEditing({ id: m.id, draft: { ...editing.draft, expires: e.target.value } })} />
        </label>
        <button type="submit">{save}</button>
        <button type="button" onClick={() => setEditing(null)}>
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
      <div className="memory-page">
        <div className="memory-side">
          <section className="card memory-add" aria-labelledby="memory-add">
            <h2 id="memory-add">Add a note</h2>
            <form
              onSubmit={(e) => {
                e.preventDefault();
                if (!draft.text.trim()) return;
                act("add the note", post("/v1/memory", body(draft)).then(() => setDraft(EMPTY)));
              }}
            >
              <label>
                One fact or rule every later session should know
                <textarea value={draft.text} maxLength={600} rows={3} onChange={(e) => setDraft({ ...draft, text: e.target.value })} placeholder="Commit locally; never push without asking." />
              </label>
              <div className="memory-row">
                <Scope draft={draft} set={setDraft} fleet={fleet} repos={repos} />
                <button type="submit" disabled={!draft.text.trim()}>
                  Add note
                </button>
              </div>
            </form>
          </section>

          <section className={held.length ? "memory-review" : "memory-review is-empty"} aria-labelledby="memory-review">
            <h2 id="memory-review">Waiting for your review{held.length > 0 && <span className="pill">{held.length}</span>}</h2>
            {notes && held.length === 0 && <p>Nothing is waiting.</p>}
            <p className="muted small">Agents propose notes here. No agent is shown one until you approve it. Read them as you would a stranger's suggestion.</p>
            {held.map((m) => (
              <article className="card note is-held" key={m.id}>
                <div className="note-head">
                  <span className="status state-waiting">
                    <span aria-hidden="true">!</span> To review
                  </span>
                  <span className="chip">{about(m)}</span>
                  <span className="muted id">{m.id}</span>
                </div>
                <p className="note-text">{m.text}</p>
                <p className="muted small">Proposed by {from(m, now)}</p>
                {editor(m, "Approve with these words", (d) =>
                  act(
                    `approve ${m.id}`,
                    post(`/v1/memory/${m.id}/edit`, body(d)).then(() => post(`/v1/memory/${m.id}/approve`, {})),
                  ),
                )}
                {editing?.id !== m.id && (
                  <div className="actions">
                    <button className="primary" onClick={() => act(`approve ${m.id}`, post(`/v1/memory/${m.id}/approve`, {}))}>
                      Approve
                    </button>
                    <button onClick={() => setEditing({ id: m.id, draft: draftOf(m) })}>Change, then approve</button>
                    <button className="danger" onClick={() => act(`reject ${m.id}`, post(`/v1/memory/${m.id}/reject`, {}))}>
                      Reject
                    </button>
                  </div>
                )}
              </article>
            ))}
          </section>
        </div>

        <section className="memory-shared" aria-labelledby="memory-shared">
          <div className="memory-shared-head">
            <h2 id="memory-shared">Shared with every agent</h2>
            <span className="pill">{approved.length}</span>
            <label className="find">
              Find
              <input type="search" value={find} onChange={(e) => setFind(e.target.value)} placeholder="nvm, push, PATH" />
            </label>
          </div>
          {places.length > 1 && (
            <div className="chips" role="group" aria-label="Show notes that apply to">
              <button aria-pressed={!only || !places.includes(only)} onClick={() => setOnly("")}>
                All
              </button>
              {places.map((p) => (
                <button key={p} aria-pressed={only === p} onClick={() => setOnly(p)}>
                  {p}
                </button>
              ))}
            </div>
          )}
          {shared.map((m) => (
            <article className="card note" key={m.id}>
              <div className="note-head">
                <span className="status state-done">
                  <span aria-hidden="true">✓</span> Approved
                </span>
                <span className="chip">{about(m)}</span>
                <span className="muted id">{m.id}</span>
              </div>
              <p className="note-text">{m.text}</p>
              {m.expired && (
                <p className="note-flag">
                  <span aria-hidden="true">!</span> Ended {day(m.expires)}: agents no longer get this note. Change its last day to bring it back, or delete it.
                </p>
              )}
              {m.overlaps.length > 0 && (
                <p className="note-flag">
                  <span aria-hidden="true">!</span> Covers the same subject as {m.overlaps.join(", ")}. Check that they agree, and keep one.{" "}
                  <button className="quiet" onClick={() => (setOnly(""), setFind(m.overlaps[0]))}>
                    Show it
                  </button>
                </p>
              )}
              {editor(m, "Save", (d) => act(`change ${m.id}`, post(`/v1/memory/${m.id}/edit`, body(d))))}
              {gone?.id === m.id && (
                <div className="actions" role="alertdialog" aria-label="Delete this note">
                  <span>Delete this note from every machine?</span>
                  <button className="danger" onClick={() => act(`delete ${m.id}`, daemon("DELETE", `/v1/memory/${m.id}`))}>
                    Yes, delete
                  </button>
                  <button onClick={() => setGone(null)}>No</button>
                </div>
              )}
              {editing?.id !== m.id && gone?.id !== m.id && (
                <div className="note-foot">
                  <span className="muted small">
                    {m.from_kind === "human" ? "Added by" : "Proposed by"} {from(m, now)}
                    {m.edited && " · words changed by you"}
                    {" · "}
                    {m.used > 0 ? "given to agents " + m.used + (m.used === 1 ? " time" : " times") + ", last " + ago(now - m.used_ms) + " ago" : "not given to an agent yet"}
                    {m.expires && !m.expired && " · ends " + day(m.expires)}
                  </span>
                  <div className="actions">
                    <button onClick={() => setEditing({ id: m.id, draft: draftOf(m) })}>Change</button>
                    <button className="danger" onClick={() => setGone(m)}>
                      Delete
                    </button>
                  </div>
                </div>
              )}
            </article>
          ))}
          {notes && shared.length === 0 && <p className="empty">{find || only ? "No note matches." : "No notes yet. Add one, or approve one an agent proposes."}</p>}
        </section>
      </div>
    </>
  );
}
