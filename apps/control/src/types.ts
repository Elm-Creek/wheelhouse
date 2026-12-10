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
}

export interface Fleet {
  fleet_id: string;
  fleet_name: string;
  self_id: string;
  now_ms: number;
  machines: Machine[];
  sessions: Session[];
}
