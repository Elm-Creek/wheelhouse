import { useEffect, useState } from "react";
import { get, message } from "../../shared/api";

type Check = { id: string; title: string; state: "ok" | "todo" | "problem" | "optional"; detail: string; fix: string };

const WORD: Record<Check["state"], string> = { ok: "Ready", todo: "Next", problem: "Problem", optional: "Optional" };
const SIGN: Record<Check["state"], string> = { ok: "✓", todo: "→", problem: "✕", optional: "·" };

/** What this machine still needs, as its daemon sees it. The same list `wheelhouse setup` prints. */
export function SetupChecks({ heading = "This machine's setup", quietWhenReady = false }: { heading?: string; quietWhenReady?: boolean }) {
  const [checks, setChecks] = useState<Check[] | null>(null);
  const [error, setError] = useState("");

  useEffect(() => {
    let live = true;
    const load = () =>
      get<{ checks: Check[] }>("/v1/setup")
        .then((r) => live && (setChecks(r.checks), setError("")))
        .catch((e) => live && setError(message(e)));
    load();
    const t = setInterval(load, 10_000);
    return () => {
      live = false;
      clearInterval(t);
    };
  }, []);

  if (error) return <p className="muted">Can't check this machine's setup: {error}</p>;
  if (!checks) return null;
  const open = checks.filter((c) => c.state === "problem" || c.state === "todo");
  if (quietWhenReady && open.length === 0) return null;

  return (
    <section className="card settings setup-checks" aria-labelledby="setup-checks">
      <h2 id="setup-checks">{heading}</h2>
      <ul>
        {checks.map((c) => (
          <li key={c.id} className={`setup-${c.state}`}>
            <span className={`pill setup-pill setup-pill-${c.state}`}>
              <span aria-hidden="true">{SIGN[c.state]}</span> {WORD[c.state]}
            </span>
            <div>
              <strong>{c.title}</strong>
              <p>{c.detail}</p>
              {c.state !== "ok" && c.fix && <p className="muted">{c.fix}</p>}
            </div>
          </li>
        ))}
      </ul>
      <p className="muted">
        In a terminal, <code>wheelhouse setup</code> walks through the same list.
      </p>
    </section>
  );
}
