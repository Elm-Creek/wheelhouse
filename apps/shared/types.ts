// Mirrors crates/wh-core/src/api.rs.

export interface Metrics {
  ts_ms: number;
  cpu_pct: number;
  load1: number;
  mem_used: number;
  mem_total: number;
  disk_used: number;
  disk_total: number;
  thermal: string;
  models: { name: string; bytes: number }[];
}

export interface Rollup {
  ts_ms: number;
  cpu_pct: number;
  mem_pct: number;
}

export type MachineStatus = "online" | "degraded" | "offline";
export type SessionState = "working" | "waiting" | "idle" | "done" | "failed";

export interface Machine {
  id: string;
  name: string;
  is_self: boolean;
  status: MachineStatus;
  status_reason: string;
  last_seen_ago_ms: number | null;
  os: string;
  arch: string;
  hardware: string;
  version: string;
  addrs: string[];
  tags: string[];
  agents: string[];
  providers: string[];
  session_adapter: string;
  metrics: Metrics | null;
  day: Rollup[];
  session_counts: Partial<Record<SessionState, number>>;
  events: number;
}

export interface Session {
  id: string;
  agent: string;
  state: SessionState;
  waiting_on: string;
  title: string;
  msg: string;
  cwd: string;
  repo: string;
  branch: string;
  started_ms: number;
  last_activity_ms: number;
  machine_id: string;
  machine_name: string;
  task_id: string;
  task_title: string;
}

export interface Fleet {
  fleet_id: string;
  fleet_name: string;
  self_id: string;
  now_ms: number;
  machines: Machine[];
  sessions: Session[];
}

export type TaskStatus = "backlog" | "ready" | "claimed" | "in_progress" | "needs_review" | "done" | "failed";

export interface TaskLink {
  provider: string;
  reference: string;
  url: string;
  title: string;
  status: string;
  assignee: string;
  updated: string;
}

export interface TaskOwner {
  kind: "session" | "human";
  session: string;
  agent: string;
  machine: string;
  since_ms: number;
}

export interface Task {
  id: string;
  title: string;
  description: string;
  repo: string;
  status: TaskStatus;
  priority: number;
  tags: string[];
  parent: string;
  owner: TaskOwner | null;
  machine: string;
  links: TaskLink[];
  comments: { by: string; machine: string; ts_ms: number; body: string }[];
  lost_claims: { session: string; machine: string; ts_ms: number }[];
  summary: string;
  handoff_note: string;
  auto_reassign: boolean;
  created_ms: number;
  updated_ms: number;
  mismatch: string;
}

export interface Handoff {
  id: string;
  state: "running" | "done" | "failed";
  steps: string[];
  error: string;
  from: string;
  to: string;
  session: string;
  task: string;
  worktree: string;
}

export interface ChatMessage {
  id: string;
  room: string;
  body: string;
  from_kind: "human" | "session" | "daemon";
  from_session: string;
  from_agent: string;
  from_machine: string;
  from_machine_name: string;
  to: string[];
  to_names: string[];
  ts_ms: number;
}

export interface ChatRoom {
  id: string;
  name: string;
  messages: number;
  last_ms: number;
  last_body: string;
  unread: number;
}

export interface JobRun {
  id: string;
  job: string;
  machine: string;
  machine_name: string;
  session: string;
  started_ms: number;
  ended_ms: number;
  state: "starting" | "running" | "done" | "failed" | "stopped";
  reason: string;
  result: string;
  tokens: number;
  slot_ms: number;
}

export interface Job {
  id: string;
  kind: "idle" | "schedule";
  name: string;
  repo: string;
  instructions: string;
  agent: string;
  machines: string[];
  machine_names: string[];
  budget_tokens: number;
  min_interval_s: number;
  when: string;
  created_ms: number;
  runs: JobRun[];
  next_ms: number;
  missed: boolean;
}
