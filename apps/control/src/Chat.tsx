import { useEffect, useRef, useState } from "react";
import { get, message, post } from "../../shared/api";
import { ago } from "../../shared/format";
import type { ChatMessage, ChatRoom, Fleet } from "../../shared/types";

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

export function Chat({ fleet }: { fleet: Fleet }) {
  const [rooms, setRooms] = useState<ChatRoom[]>([]);
  const [open, setOpen] = useState("fleet");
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
    <section className="card chat" aria-label="Chat">
      <nav aria-label="Rooms">
        <ul>
          {rooms.map((r) => (
            <li key={r.id}>
              <button className={r.id === open ? "room current" : "room"} aria-current={r.id === open} onClick={() => (setOpen(r.id), setTo(""))}>
                <span className="room-name">
                  {r.name}
                  {r.unread > 0 && <span className="badge">{r.unread} new</span>}
                </span>
                <span className="room-last">{r.messages === 0 ? "No messages" : `${ago(fleet.now_ms - r.last_ms)} ago · ${r.last_body}`}</span>
              </button>
            </li>
          ))}
        </ul>
      </nav>
      <div className="thread">
        <h2>{room?.name ?? "Chat"}</h2>
        <div className="messages" role="log" aria-live="polite">
          {messages.length === 0 && <p className="empty">{isSession ? "Nothing yet. What you write here goes to this session." : "Nothing yet. Agents announce finished work here, and job results arrive here."}</p>}
          {messages.map((m) => (
            <article key={m.id} className={`msg msg-${m.from_kind}`}>
              <header>
                <From m={m} />
                {m.to_names.length > 0 && <span className="muted"> to {m.to_names.join(", ")}</span>}
                <time className="muted"> · {ago(fleet.now_ms - m.ts_ms)} ago</time>
              </header>
              <p>{m.body}</p>
            </article>
          ))}
          <div ref={end} />
        </div>
        {error && (
          <p className="banner" role="alert">
            <span aria-hidden="true">✕</span> {error}
          </p>
        )}
        <form className="composer" onSubmit={send}>
          {!isSession && (
            <select aria-label="Send to" value={to} onChange={(e) => setTo(e.target.value)}>
              <option value="">Everyone (nobody is interrupted)</option>
              {fleet.machines.map((m) => (
                <option key={m.id} value={`machine:${m.id}`}>
                  Every session on {m.name}
                </option>
              ))}
              {fleet.sessions.map((s) => (
                <option key={`${s.machine_id}/${s.id}`} value={`session:${s.machine_id}/${s.id.split("#")[0]}`}>
                  {s.agent} {handle(s.id)} on {s.machine_name}
                  {s.repo ? ` (${s.repo})` : ""}
                </option>
              ))}
            </select>
          )}
          <input aria-label="Message" value={draft} onChange={(e) => setDraft(e.target.value)} placeholder={isSession ? (live ? "Message this session. If it is waiting on you, this is typed into its terminal." : "This session has ended.") : "Message"} disabled={isSession && !live} />
          <button className="primary" disabled={!draft.trim() || (isSession && !live)}>
            Send
          </button>
        </form>
      </div>
    </section>
  );
}
