// The Wheelhouse mark: a W on a rounded tile with a light above it.
// Sea blue tile for Control, navy and brass for Tasks. Colours are the brand's own; do not restyle.
const TILES = {
  control: { tile: "#2A6F97", w: "#F5F1E8", light: "#C8963E" },
  tasks: { tile: "#0F1C2E", w: "#C8963E", light: "#F5F1E8" },
};

export function AppIcon({ app }: { app: "control" | "tasks" }) {
  const c = TILES[app];
  return (
    <svg className={`mark mark-${app}`} viewBox="0 0 120 120" aria-hidden="true">
      <rect x="4" y="4" width="112" height="112" rx="26" fill={c.tile} />
      <polyline points="28,46 44,88 60,58 76,88 92,46" fill="none" stroke={c.w} strokeWidth="9" strokeLinecap="round" strokeLinejoin="round" />
      <circle cx="60" cy="32" r="7" fill={c.light} />
    </svg>
  );
}

export function Wordmark({ product }: { product: string }) {
  return (
    <h1 className="wordmark">
      Wheelhouse <span>{product}</span>
    </h1>
  );
}
