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
  picture: string;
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
  tokens?: Tokens;
  model?: string;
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
  removed?: boolean;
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
  due: string;
  after: string[];
  blocked_by: string[];
  overdue: boolean;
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

export interface Tokens {
  input: number;
  output: number;
  cache_write: number;
  cache_read: number;
}

export interface UsageDay {
  day: string;
  repo: string;
  agent: string;
  model: string;
  tokens: Tokens;
  cost_usd: number | null;
  machine: string;
  machine_name: string;
}

export interface SessionUsage {
  id: string;
  agent_session: string;
  agent: string;
  model: string;
  repo: string;
  task: string;
  tokens: Tokens;
  cost_usd: number | null;
  machine: string;
  machine_name: string;
  last_ms: number;
}

export interface QuotaWindow {
  name: string;
  used_pct: number;
  resets_ms: number;
}

export interface Quota {
  agent: string;
  plan: string;
  windows: QuotaWindow[];
  source: "reported" | "estimate";
  recent_5h: number;
  recent_7d: number;
  login: string;
  limited: boolean;
  ts_ms: number;
  machine: string;
  machine_name: string;
}

export interface TaskUsage {
  task: string;
  title: string;
  tokens: Tokens;
  cost_usd: number | null;
  sessions: number;
}

export interface UsageView {
  days: UsageDay[];
  sessions: SessionUsage[];
  tasks: TaskUsage[];
  quota: Quota[];
  now_ms: number;
  budget: { day_usd: number; month_usd: number };
  spent_day_usd: number;
  spent_month_usd: number;
  today: string;
}

export interface Alert {
  key: string;
  kind: string;
  title: string;
  detail: string;
  machine: string;
  machine_name: string;
  session: string;
  task: string;
  raised_ms: number;
  raised_by: string;
  cleared_ms: number;
  acked_ms: number;
  id: string;
}

export interface Approval {
  id: string;
  machine: string;
  machine_name: string;
  session: string;
  agent: string;
  task: string;
  repo: string;
  tool: string;
  action: string;
  tier: 1 | 2 | 3;
  why: string;
  asked_ms: number;
  answer: string;
  answered_ms: number;
}

export interface AuditEntry {
  id: string;
  ts_ms: number;
  machine: string;
  machine_name: string;
  kind: string;
  category: string;
  by: string;
  session: string;
  task: string;
  repo: string;
  text: string;
}

export interface FleetMachineRef {
  id: string;
  name: string;
  online: boolean;
  reported: boolean;
}

export interface DriftCell {
  machine: string;
  hash: string;
  modified_ms: number;
  size: number;
  uses: number;
}

export interface DriftRow {
  key: string;
  kind: string;
  agent: string;
  name: string;
  cells: DriftCell[];
  status: "same" | "differs" | "missing";
  standard: string;
  in_profile: boolean;
  copyable: boolean;
  conflict: string;
}

export interface DriftView {
  machines: FleetMachineRef[];
  rows: DriftRow[];
  versions: { tool: string; cells: string[]; differs: boolean }[];
  now_ms: number;
}

export interface FileDiff {
  path: string;
  state: string;
  diff: string;
}

export interface KeyCell {
  present: boolean;
  id: string;
  fingerprint: string;
  modified_ms: number;
  status: string;
  expires_ms: number;
  copyable: boolean;
}

export interface KeyRow {
  kind: string;
  name: string;
  location: string;
  cells: KeyCell[];
  status: "same" | "differs" | "missing";
}

export interface KeysView {
  machines: FleetMachineRef[];
  rows: KeyRow[];
  now_ms: number;
}

export interface Port {
  machine: string;
  machine_name: string;
  port: number;
  pid: number;
  command: string;
  local_only: boolean;
  session: string;
  task: string;
  repo: string;
}

export interface Preview {
  id: string;
  machine: string;
  machine_name: string;
  port: number;
  public: boolean;
  url: string;
  expires_ms: number;
  password: boolean;
  session: string;
  task: string;
  repo: string;
  shared_ms: number;
  shared_by: string;
  opened: { who: string; count: number; last_ms: number }[];
  ended_ms: number;
  ended_why: string;
}

export type Memory = {
  id: string;
  text: string;
  /** "global", "repo" or "machine". */
  scope: string;
  repo: string;
  machine: string;
  machine_name: string;
  /** "held", "approved", "rejected" or "deleted". */
  status: string;
  from_kind: string;
  from_session: string;
  from_agent: string;
  from_machine: string;
  from_machine_name: string;
  task: string;
  created_ms: number;
  decided_ms: number;
  edited: boolean;
  expires: string;
  expired: boolean;
  used: number;
  used_ms: number;
  overlaps: string[];
};

export type NetworkHost = {
  host: string;
  addr: string;
  os: string;
  online: boolean;
  state: "member" | "ready" | "other_fleet" | "removed" | "none" | "offline";
  name: string;
  version: string;
  machine_id: string;
  fleet_name: string;
};

export type NetworkView = {
  network: string;
  error: string;
  hosts: NetworkHost[];
  missing: string[];
  checked_ms: number;
};
