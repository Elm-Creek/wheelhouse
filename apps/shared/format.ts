export function bytes(n: number): string {
  const gb = n / 1_073_741_824;
  if (gb >= 100) return `${gb.toFixed(0)} GB`;
  if (gb >= 1) return `${gb.toFixed(1)} GB`;
  return `${(n / 1_048_576).toFixed(0)} MB`;
}

export function pct(used: number, total: number): number {
  // Rounds down, like the daemon, so a nearly full disk never reads as 100%.
  return total > 0 ? Math.floor((used * 100) / total) : 0;
}

/** "12s", "4m", "3h", "2d" */
export function ago(ms: number): string {
  const s = Math.max(0, Math.floor(ms / 1000));
  if (s < 60) return `${s}s`;
  if (s < 3600) return `${Math.floor(s / 60)}m`;
  if (s < 86400) return `${Math.floor(s / 3600)}h`;
  return `${Math.floor(s / 86400)}d`;
}
