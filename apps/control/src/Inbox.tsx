import { useCallback, useEffect, useState } from "react";
import { get, message, post } from "../../shared/api";
import { ago } from "../../shared/format";
import type { Alert, Approval, ChatRoom, Fleet, Memory, Task } from "../../shared/types";
import { ApprovalCard } from "./Ops";

type Data = { approvals: Approval[]; alerts: Alert[]; rooms: ChatRoom[]; notes: Memory[]; tasks: Task[] };

/** Everything that is waiting on the person, whatever page it belongs to. */
export function useInbox(fleet: Fleet | null): { data: Data | null; error: string; reload: () => void; count: number } {
  const [data, setData] = useState<Data | null>(null);
  const [error, setError] = useState("");
  const reload = useCallback(() => {
    Promise.all([get<Approval[]>("/v1/approvals"), get<Alert[]>("/v1/alerts"), get<ChatRoom[]>("/v1/chat/rooms"), get<Memory[]>("/v1/memory?status=held"), get<Task[]>("/v1/tasks?status=needs_review")])
      .then(([approvals, alerts, rooms, notes, tasks]) => (setData({ approvals, alerts, rooms, notes, tasks }), setError("")))
      .catch((e) => setError(message(e)));
  }, []);
  useEffect(() => {
    reload();
    const t = setInterval(reload, 2000);
    return () => clearInterval(t);
  }, [reload]);
  // One for each conversation: a session that is waiting, or a room with something new.
  const waiting = (fleet?.sessions ?? []).filter((s) => s.state === "waiting").map((s) => `dm:${s.machine_id}/${s.id.split("#")[0]}`);
  const talks = new Set([...waiting, ...(data?.rooms ?? []).filter((r) => r.unread > 0).map((r) => r.id)]).size;
  const count = data ? data.approvals.length + talks + data.notes.length + data.tasks.length + problems(data.alerts).length : 0;
  return { data, error, reload, count };
}

// A session waiting on you is listed as the session, not also as its alert.
function problems(alerts: Alert[]): Alert[] {
  return alerts.filter((a) => a.acked_ms === 0 && a.cleared_ms === 0 && a.kind !== "waiting");
}

export function Inbox({ fleet, inbox, go }: { fleet: Fleet; inbox: ReturnType<typeof useInbox>; go: (tab: "chat" | "memory" | "tasks" | "alerts", room?: string) => void }) {
  const [fail, setFail] = useState("");
  const { data, error, reload } = inbox;
  const now = Date.now();
  if (!data) return <p className="empty">{error ? `Can't load: ${error}` : "Loading…"}</p>;
  const roomOf = (machine: string, session: string) => `dm:${machine}/${session.split("#")[0]}`;
  const waiting = fleet.sessions.filter((s) => s.state === "waiting");
  const unread = data.rooms.filter((r) => r.unread > 0 && !waiting.some((s) => roomOf(s.machine_id, s.id) === r.id));
  const open = problems(data.alerts);
  const nothing = data.approvals.length + waiting.length + unread.length + data.notes.length + data.tasks.length + open.length === 0;
  const ack = (key: string) =>
    post("/v1/alerts/ack", { key })
      .then(reload)
      .catch((e) => setFail(`Can't acknowledge: ${message(e)}`));
  return (
    <>
      {(fail || error) && (
        <p className="banner" role="alert">
          <span aria-hidden="true">✕</span> {fail || `Can't refresh: ${error}`}
        </p>
      )}
      {nothing && (
        <section className="inbox-empty">
          <h2>Nothing needs you</h2>
          <p className="muted">Permission requests, questions from agents, notes to review, tasks to check and problems with machines all arrive here.</p>
        </section>
      )}
      {data.approvals.length > 0 && (
        <section aria-labelledby="in-approvals">
          <h2 id="in-approvals">An agent is asking permission</h2>
          {data.approvals.map((a) => (
            <ApprovalCard key={a.id} a={a} now={now} onDone={(e) => (setFail(e ?? ""), reload())} />
          ))}
        </section>
      )}
      {(waiting.length > 0 || unread.length > 0) && (
        <section aria-labelledby="in-chat">
          <h2 id="in-chat">Agents waiting for an answer</h2>
          {waiting.map((s) => {
            const r = data.rooms.find((x) => x.id === roomOf(s.machine_id, s.id));
            return (
              <article className="card inbox-item" key={`${s.machine_id}/${s.id}`}>
                <div>
                  <strong>{s.repo || s.cwd.split("/").pop() || "Session"}</strong>{" "}
                  <span className="muted">
                    {s.agent} on {s.machine_name}
                    {s.task_id && ` · ${s.task_id}`}
                  </span>
                  <p>{s.waiting_on ? `Waiting on you: ${s.waiting_on}` : "Waiting on you"}</p>
                  {(r?.last_body || s.msg) && <p className="muted">{r?.last_body || s.msg}</p>}
                </div>
                <button className="strong" onClick={() => go("chat", roomOf(s.machine_id, s.id))}>
                  Answer
                </button>
              </article>
            );
          })}
          {unread.map((r) => (
            <article className="card inbox-item" key={r.id}>
              <div>
                <strong>{r.name}</strong> <span className="muted">{ago(fleet.now_ms - r.last_ms)} ago</span>
                <p className="muted">{r.last_body}</p>
              </div>
              <button className="strong" onClick={() => go("chat", r.id)}>
                Read {r.unread} new
              </button>
            </article>
          ))}
        </section>
      )}
      {data.notes.length > 0 && (
        <section aria-labelledby="in-memory">
          <h2 id="in-memory">Memory notes to review</h2>
          <article className="card inbox-item">
            <div>
              <p>
                {data.notes.length === 1 ? "An agent proposed a note" : `Agents proposed ${data.notes.length} notes`} for every later session. No agent sees one until you approve it.
              </p>
              <p className="muted">{data.notes[0].text}</p>
            </div>
            <button className="strong" onClick={() => go("memory")}>
              Review
            </button>
          </article>
        </section>
      )}
      {data.tasks.length > 0 && (
        <section aria-labelledby="in-tasks">
          <h2 id="in-tasks">Finished work to check</h2>
          {data.tasks.map((t) => (
            <article className="card inbox-item" key={t.id}>
              <div>
                <strong>{t.title}</strong> <span className="muted">{t.id}</span>
                {t.summary && <p className="muted">{t.summary}</p>}
              </div>
              <button className="strong" onClick={() => go("tasks")}>
                Open the board
              </button>
            </article>
          ))}
        </section>
      )}
      {open.length > 0 && (
        <section aria-labelledby="in-alerts">
          <h2 id="in-alerts">Problems</h2>
          {open.map((a) => (
            <article className="card inbox-item" key={a.id}>
              <div>
                <strong>{a.title}</strong> <span className="muted">{ago(now - a.raised_ms)} ago</span>
                {a.detail && <p className="muted">{a.detail}</p>}
              </div>
              <button onClick={() => ack(a.key)}>Acknowledge</button>
            </article>
          ))}
        </section>
      )}
    </>
  );
}
