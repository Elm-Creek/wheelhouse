import { useMemo, useState } from "react";
import { message, post } from "../../shared/api";
import type { UsageView } from "../../shared/types";

const usd = (n: number) => (n >= 100 ? "$" + n.toFixed(0) : "$" + n.toFixed(2));
const two = (n: number) => String(n).padStart(2, "0");

/** The last `n` days ending today, oldest first, as YYYY-MM-DD. */
function lastDays(today: string, n: number): string[] {
  const end = new Date(today + "T12:00:00");
  return Array.from({ length: n }, (_, i) => {
    const d = new Date(end);
    d.setDate(end.getDate() - (n - 1 - i));
    return [d.getFullYear(), two(d.getMonth() + 1), two(d.getDate())].join("-");
  });
}

const label = (day: string) => new Date(day + "T12:00:00").toLocaleDateString(undefined, { month: "short", day: "numeric" });

/** Estimated cost per day across the fleet, with the person's limits. */
export function Spend({ data, onChanged }: { data: UsageView; onChanged: () => void }) {
  const [hover, setHover] = useState(-1);
  const [edit, setEdit] = useState<{ day: string; month: string } | null>(null);
  const [fail, setFail] = useState("");
  const days = useMemo(() => {
    const by = new Map<string, number>();
    for (const d of data.days) if (d.cost_usd != null) by.set(d.day, (by.get(d.day) ?? 0) + d.cost_usd);
    return lastDays(data.today || new Date().toISOString().slice(0, 10), 30).map((day) => ({ day, cost: by.get(day) ?? 0 }));
  }, [data]);
  const limit = data.budget.day_usd;
  const most = Math.max(0.01, limit, ...days.map((d) => d.cost));
  const top = most * 1.1;
  const W = 720;
  const H = 180;
  const L = 44;
  const B = 22;
  const T = 8;
  const slot = (W - L) / days.length;
  const y = (v: number) => T + (H - T - B) * (1 - v / top);
  const over = (spent: number, lim: number) => lim > 0 && spent >= lim;
  const tiles: [string, number, number][] = [
    ["Today", data.spent_day_usd, data.budget.day_usd],
    ["This month", data.spent_month_usd, data.budget.month_usd],
  ];
  const bar = (x: number, w: number, h: number) => {
    const r = Math.min(4, h, w / 2);
    const base = y(0);
    const peak = base - h;
    return ["M", x, base, "V", peak + r, "Q", x, peak, x + r, peak, "H", x + w - r, "Q", x + w, peak, x + w, peak + r, "V", base, "Z"].join(" ");
  };

  return (
    <section aria-label="Cost over time">
      <div className="section-head">
        <h2>Cost over time</h2>
        {!edit && (
          <button className="quiet" onClick={() => setEdit({ day: String(data.budget.day_usd || ""), month: String(data.budget.month_usd || "") })}>
            {data.budget.day_usd || data.budget.month_usd ? "Change limits" : "Set a spending limit"}
          </button>
        )}
      </div>
      <div className="card spend">
        <div className="spend-tiles">
          {tiles.map(([name, spent, lim]) => (
            <div key={name}>
              <span className="muted small">{name}</span>
              <strong>{usd(spent)}</strong>
              <span className={over(spent, lim) ? "status state-failed" : "muted small"}>
                {lim > 0 ? (over(spent, lim) ? "✕ Past your " + usd(lim) + " limit" : "of your " + usd(lim) + " limit") : "No limit set"}
              </span>
            </div>
          ))}
        </div>
        {edit && (
          <form
            className="filters"
            onSubmit={(e) => {
              e.preventDefault();
              post("/v1/usage/budget", { day_usd: Number(edit.day) || 0, month_usd: Number(edit.month) || 0 })
                .then(() => (setEdit(null), setFail(""), onChanged()))
                .catch((err) => setFail("Can't save the limits: " + message(err)));
            }}
          >
            <label>
              Daily limit, dollars (empty for none)
              <input type="number" min={0} step="any" value={edit.day} onChange={(e) => setEdit({ ...edit, day: e.target.value })} />
            </label>
            <label>
              Monthly limit, dollars (empty for none)
              <input type="number" min={0} step="any" value={edit.month} onChange={(e) => setEdit({ ...edit, month: e.target.value })} />
            </label>
            <button type="submit">Save limits</button>
            <button type="button" onClick={() => setEdit(null)}>
              Cancel
            </button>
          </form>
        )}
        {fail && (
          <p className="banner" role="alert">
            <span aria-hidden="true">✕</span> {fail}
          </p>
        )}
        <div className="spend-plot" onMouseLeave={() => setHover(-1)}>
          <svg viewBox={[0, 0, W, H].join(" ")} role="img" aria-label={"Estimated cost per day for the last 30 days. Today " + usd(data.spent_day_usd) + ". The table below lists each day."}>
            {[0, 0.5, 1].map((f) => (
              <g key={f}>
                <line x1={L} x2={W} y1={y(most * f)} y2={y(most * f)} className="grid" />
                <text x={L - 6} y={y(most * f) + 4} textAnchor="end">
                  {usd(most * f)}
                </text>
              </g>
            ))}
            {days.map((d, i) => {
              const h = d.cost > 0 ? Math.max(2, y(0) - y(d.cost)) : 0;
              const x = L + i * slot + 1;
              const w = slot - 2;
              const last = i === days.length - 1;
              return (
                <g key={d.day} onMouseEnter={() => setHover(i)}>
                  <rect x={L + i * slot} y={T} width={slot} height={H - T - B} fill="transparent" />
                  {h > 0 && <path className={i === hover ? "bar on" : "bar"} d={bar(x, w, h)} />}
                  {(i === 0 || last || (days.length - 1 - i) % 7 === 0) && (
                    <text x={x + w / 2} y={H - 6} textAnchor={i === 0 ? "start" : last ? "end" : "middle"}>
                      {label(d.day)}
                    </text>
                  )}
                </g>
              );
            })}
            {limit > 0 && (
              <g>
                <line x1={L} x2={W} y1={y(limit)} y2={y(limit)} className="limit" />
                <text x={W} y={y(limit) - 5} textAnchor="end">
                  Daily limit {usd(limit)}
                </text>
              </g>
            )}
          </svg>
          {hover >= 0 && (
            <div className="spend-tip" style={{ left: ((L + (hover + 0.5) * slot) / W) * 100 + "%" }} role="status">
              <strong>{usd(days[hover].cost)}</strong> {label(days[hover].day)}
            </div>
          )}
        </div>
        <p className="muted small">An estimate at API list prices for all machines together. Subscription plans are not billed this way. Passing a limit raises a notice under Needs you; it does not stop any agent.</p>
      </div>
    </section>
  );
}
