import { useEffect, useState } from "react";
import { get, message } from "../../shared/api";
import { ago } from "../../shared/format";

export type Hit = { kind: "task" | "chat" | "memory" | "job" | "timeline"; id: string; title: string; text: string; ts_ms: number };

const KINDS: { kind: Hit["kind"]; label: string; open: string }[] = [
  { kind: "task", label: "Tasks", open: "Open task" },
  { kind: "chat", label: "Chat", open: "Open conversation" },
  { kind: "memory", label: "Memory", open: "Open in Memory" },
  { kind: "job", label: "Queue and schedules", open: "Open in Queue and schedules" },
  { kind: "timeline", label: "Timeline", open: "Open Timeline" },
];

/** One search across tasks, chat, memory, jobs and the timeline. */
export function Search({ q, onOpen }: { q: string; onOpen: (hit: Hit) => void }) {
  const [hits, setHits] = useState<Hit[] | null>(null);
  const [fail, setFail] = useState("");
  const words = q.trim();
  useEffect(() => {
    if (!words) return setHits([]);
    let live = true;
    setHits(null);
    // Wait for a pause in typing.
    const t = setTimeout(() => {
      get<Hit[]>("/v1/search?q=" + encodeURIComponent(words))
        .then((h) => live && (setHits(h), setFail("")))
        .catch((e) => live && setFail(message(e)));
    }, 250);
    return () => {
      live = false;
      clearTimeout(t);
    };
  }, [words]);

  if (fail)
    return (
      <p className="banner" role="alert">
        <span aria-hidden="true">✕</span> Can't search: {fail}
      </p>
    );
  if (!words) return <p className="empty">Type in the search box to look through tasks, chat, shared memory, jobs and the timeline at once. Every word you type must appear.</p>;
  if (!hits) return <p className="empty">Searching…</p>;
  if (hits.length === 0) return <p className="empty">Nothing holds “{words}”. The timeline part of the search covers recent activity only.</p>;
  const now = Date.now();
  return (
    <div className="search-results" aria-live="polite">
      {KINDS.map((k) => {
        const list = hits.filter((h) => h.kind === k.kind);
        if (list.length === 0) return null;
        return (
          <section className="card" key={k.kind} aria-label={k.label + " results"}>
            <div className="section-head">
              <h2>{k.label}</h2>
              <span className="pill">{list.length}</span>
            </div>
            <ul>
              {list.map((h, i) => (
                <li key={h.kind + h.id + i}>
                  <button className="search-hit" onClick={() => onOpen(h)} aria-label={k.open + ": " + h.title}>
                    <span className="hit-title">
                      {h.title} <span className="muted small">{ago(now - h.ts_ms)} ago</span>
                    </span>
                    {h.text && <span className="hit-text">{h.text}</span>}
                  </button>
                </li>
              ))}
            </ul>
          </section>
        );
      })}
    </div>
  );
}
