import { useEffect, useRef, useState } from "react";
import { get, message, post } from "../../shared/api";
import { ago } from "../../shared/format";
import type { ChatMessage, ChatRoom, Fleet } from "../../shared/types";

// What the daemon writes to the fleet room when a job ends.
const REPORT = /^Job (\S+) "([\s\S]*?)" on (\S+) (finished|was stopped \(([\s\S]*?)\)|failed \(([\s\S]*?)\)) after (\d+) tokens\. (?:It reported nothing\.|It reported: ([\s\S]*))$/;

function handle(session: string): string {
  return session.split("#")[0].slice(-6);
}

/** Who wrote a message, and what weight it carries. */
function From({ m }: { m: ChatMessage }) {
  if (m.from_kind === "human") return <span className="from from-human">You</span>;
  if (m.from_kind === "daemon") return <span className="from from-daemon">Wheelhouse on {m.from_machine_name}</span>;
  return (
    <span className="from from-agent">
      {m.from_agent || "agent"} {handle(m.from_session)} on {m.from_machine_name}
    </span>
  );
}

export function Chat({ fleet, room: asked }: { fleet: Fleet; room?: string }) {
  const [rooms, setRooms] = useState<ChatRoom[]>([]);
  const [open, setOpen] = useState(asked || "fleet");
  useEffect(() => {
    if (asked) setOpen(asked);
  }, [asked]);
  const [messages, setMessages] = useState<ChatMessage[]>([]);
  const [draft, setDraft] = useState("");
  const [to, setTo] = useState("");
  const [error, setError] = useState("");
  const end = useRef<HTMLDivElement>(null);
  const count = useRef(0);

  useEffect(() => {
    let live = true;
    const tick = async () => {
      try {
        const [r, m] = await Promise.all([get<ChatRoom[]>("/v1/chat/rooms"), get<ChatMessage[]>(`/v1/chat/messages?room=${encodeURIComponent(open)}&limit=200`)]);
        if (!live) return;
        setRooms(r);
        setMessages(m);
        // Reading a room marks what was addressed to you there as read.
        if (r.find((x) => x.id === open)?.unread) await get(`/v1/chat/unread?room=${encodeURIComponent(open)}`);
      } catch (e) {
        if (live) setError(`Can't load chat: ${message(e)}`);
      }
    };
    tick();
    const timer = setInterval(tick, 1500);
    return () => {
      live = false;
      clearInterval(timer);
    };
  }, [open]);

  useEffect(() => {
    if (messages.length !== count.current) end.current?.scrollIntoView({ block: "end" });
    count.current = messages.length;
  }, [messages]);

  const room = rooms.find((r) => r.id === open);
  const [ended, setEnded] = useState(false);
  const sessionOf = (r: ChatRoom) => fleet.sessions.find((x) => r.id === `dm:${x.machine_id}/${x.id.split("#")[0]}`);
  const dms = rooms.filter((r) => r.id.startsWith("dm:"));
  const needs = dms.filter((r) => r.unread > 0 || sessionOf(r)?.state === "waiting");
  const active = dms.filter((r) => !needs.includes(r) && sessionOf(r));
  const over = dms.filter((r) => !needs.includes(r) && !sessionOf(r));
  const shared = rooms.filter((r) => !r.id.startsWith("dm:"));
  const when = (r: ChatRoom) => (r.messages ? ago(fleet.now_ms - r.last_ms) : "");
  const pick = (r: ChatRoom) => (setOpen(r.id), setTo(""));
  const row = (r: ChatRoom) => {
    const x = sessionOf(r);
    return (
      <button className="conv" key={r.id} aria-current={r.id === open ? "true" : undefined} onClick={() => pick(r)}>
        <span className="conv-top">
          <strong>{x ? x.repo || x.cwd.split("/").pop() || "Session" : r.id.startsWith("dm:") ? `Session ${handle(r.id)}` : r.name}</strong>
          {x && <span className="muted small">{handle(x.id)}</span>}
          <span className="muted small conv-when">{when(r)}</span>
        </span>
        {x && (
          <span className="conv-line">
            {x.agent} on {x.machine_name}
          </span>
        )}
        {x?.state === "waiting" || r.unread > 0 ? (
          <span className="conv-line needs">
            {[x?.state === "waiting" ? `Waiting on you${x.waiting_on ? `: ${x.waiting_on}` : ""}` : "", r.unread > 0 ? `${r.unread} new` : ""].filter(Boolean).join(" · ")}
          </span>
        ) : (
          <span className="conv-line muted">{r.messages === 0 ? "No messages" : r.last_body}</span>
        )}
      </button>
    );
  };
  const run = (job: string) => {
    setError("");
    post(`/v1/jobs/${job}/run`, {}).catch((e) => setError(`Can't run ${job} again: ${message(e)}`));
  };

  const isSession = open.startsWith("dm:");
  const live = isSession && fleet.sessions.some((s) => open === `dm:${s.machine_id}/${s.id.split("#")[0]}`);
  const send = async (e: React.FormEvent) => {
    e.preventDefault();
    if (!draft.trim()) return;
    setError("");
    try {
      await post("/v1/chat/post", { room: open, to: to ? [to] : [], body: draft.trim() });
      setDraft("");
      setMessages(await get<ChatMessage[]>(`/v1/chat/messages?room=${encodeURIComponent(open)}&limit=200`));
    } catch (err) {
      setError(`Can't send: ${message(err)}`);
    }
  };

  return (
    <div className="chat">
      <section className="convs" aria-label="Conversations">
        {needs.length > 0 && (
          <>
            <div className="nav-group needs">Needs you · {needs.length}</div>
            {needs.map(row)}
          </>
        )}
        <div className="nav-group">Rooms</div>
        {shared.map(row)}
        {active.length > 0 && (
          <>
            <div className="nav-group">Active sessions</div>
            {active.map(row)}
          </>
        )}
        {over.length > 0 && (
          <>
            <button className="ended" aria-expanded={ended} onClick={() => setEnded(!ended)}>
              Ended sessions · {over.length}
            </button>
            {ended && over.map(row)}
          </>
        )}
      </section>
      <section className="thread" aria-label={room?.name ?? "Chat"}>
        <div className="thread-head">
          <h2>{isSession ? (room && sessionOf(room) ? sessionOf(room)!.repo || "Session" : `Session ${handle(open)}`) : (room?.name ?? "Chat")}</h2>
          <span className="muted small">{open === "fleet" ? "Every machine and agent. Job reports land here." : isSession ? room?.name : ""}</span>
        </div>
        <div className="messages" role="log" aria-live="polite">
          {messages.length === 0 && <p className="empty">{isSession ? "Nothing yet. What you write here goes to this session." : "Nothing yet. Agents announce finished work here, and job results arrive here."}</p>}
          {messages.map((m) => {
            const job = m.from_kind === "daemon" ? REPORT.exec(m.body) : null;
            if (job) {
              const [, id, name, machine, outcome, stopped, failed, tokens, said] = job;
              const kind = outcome === "finished" ? "done" : stopped !== undefined ? "waiting" : "failed";
              return (
                <article key={m.id} className="card msg">
                  <div className="msg-head">
                    <span className={`status state-${kind}`}>
                      <span aria-hidden="true">{kind === "done" ? "✓" : kind === "waiting" ? "!" : "✕"}</span>
                      {kind === "done" ? "Finished" : kind === "waiting" ? `Stopped: ${stopped}` : `Failed: ${failed}`}
                    </span>
                    <strong>{name}</strong>
                    <span className="muted">
                      {id} · {machine} · {Number(tokens).toLocaleString()} tokens · {ago(fleet.now_ms - m.ts_ms)} ago
                    </span>
                  </div>
                  <p className="msg-body">{said ?? "It reported nothing."}</p>
                  {kind !== "done" && (
                    <div className="actions">
                      <button className="strong" onClick={() => run(id)}>
                        Run again
                      </button>
                    </div>
                  )}
                </article>
              );
            }
            return (
              <article key={m.id} className={`card msg msg-${m.from_kind}`}>
                <div className="msg-head">
                  <From m={m} />
                  {m.to_names.length > 0 && <span className="muted">to {m.to_names.join(", ")}</span>}
                  <time className="muted">{ago(fleet.now_ms - m.ts_ms)} ago</time>
                </div>
                <p className="msg-body">{m.body}</p>
              </article>
            );
          })}
          <div ref={end} />
        </div>
        {error && (
          <p className="banner" role="alert">
            <span aria-hidden="true">✕</span> {error}
          </p>
        )}
        <form className="composer" onSubmit={send}>
          {!isSession && (
            <label className="composer-to">
              To
              <select value={to} onChange={(e) => setTo(e.target.value)}>
                <option value="">Everyone (nobody is interrupted)</option>
                {fleet.machines.map((m) => (
                  <option key={m.id} value={`machine:${m.id}`}>
                    Every session on {m.name}
                  </option>
                ))}
                {fleet.sessions.map((s) => (
                  <option key={`${s.machine_id}/${s.id}`} value={`session:${s.machine_id}/${s.id.split("#")[0]}`}>
                    {s.agent} on {s.machine_name}
                    {s.repo ? ` · ${s.repo}` : ""} ({handle(s.id)})
                  </option>
                ))}
              </select>
            </label>
          )}
          <label className="composer-msg">
            Message
            <input type="text" value={draft} onChange={(e) => setDraft(e.target.value)} placeholder={isSession ? (live ? "Message this session. If it is waiting on you, this is typed into its terminal." : "This session has ended.") : "Ask the fleet a question"} disabled={isSession && !live} />
          </label>
          <button type="submit" disabled={!draft.trim() || (isSession && !live)}>
            Send
          </button>
        </form>
      </section>
    </div>
  );
}
