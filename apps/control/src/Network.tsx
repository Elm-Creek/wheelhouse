import { useCallback, useEffect, useState } from "react";
import { get, message, post } from "../../shared/api";
import type { Fleet, NetworkHost, NetworkView } from "../../shared/types";

type Code = { host: string; code: string; expires_in_s: number };

function useNetwork(): [NetworkView | null, string, (fresh?: boolean) => void] {
  const [view, setView] = useState<NetworkView | null>(null);
  const [error, setError] = useState("");
  const reload = useCallback((fresh = false) => {
    get<NetworkView>(`/v1/network${fresh ? "?fresh=true" : ""}`)
      .then((v) => (setView(v), setError(v.error)))
      .catch((e) => setError(message(e)));
  }, []);
  useEffect(() => {
    reload();
    const t = setInterval(reload, 10000);
    return () => clearInterval(t);
  }, [reload]);
  return [view, error, reload];
}

function names(hosts: NetworkHost[]): string {
  return hosts.map((h) => h.host).join(", ");
}

/** For a machine in a fleet: who else is on the network, adding and removing. */
export function Network({ fleet }: { fleet: Fleet }) {
  const [view, error, reload] = useNetwork();
  const [fail, setFail] = useState("");
  const [code, setCode] = useState<Code | null>(null);
  const [gone, setGone] = useState("");
  const hosts = view?.hosts ?? [];
  const ready = hosts.filter((h) => h.state === "ready");
  const elsewhere = hosts.filter((h) => h.state === "other_fleet");
  const removed = hosts.filter((h) => h.state === "removed");
  const none = hosts.filter((h) => h.state === "none");
  const off = hosts.filter((h) => h.state === "offline");
  const others = fleet.machines.filter((m) => !m.is_self);

  // The code is spent once its machine shows up as a member.
  useEffect(() => {
    if (code && !ready.some((h) => h.host === code.host)) setCode(null);
  }, [code, ready]);

  const add = (h: NetworkHost) => {
    setFail("");
    post<{ code: string; expires_in_s: number }>("/v1/pair/code")
      .then((p) => setCode({ host: h.host, ...p }))
      .catch((e) => setFail(`Can't make a code for ${h.host}: ${message(e)}`));
  };
  const remove = (name: string) => {
    setFail("");
    post("/v1/machines/remove", { machine: name })
      .then(() => (setGone(""), reload(true)))
      .catch((e) => setFail(`Can't remove ${name}: ${message(e)}`));
  };

  return (
    <section className="card network" aria-labelledby="network-title">
      <header>
        <h2 id="network-title">Your computers on the private network</h2>
        <button className="quiet" onClick={() => reload(true)}>
          Look again
        </button>
      </header>
      {error && (
        <p className="banner" role="alert">
          <span aria-hidden="true">✕</span> Can't read the private network: {error}
        </p>
      )}
      {fail && (
        <p className="banner" role="alert">
          <span aria-hidden="true">✕</span> {fail}
        </p>
      )}

      {ready.map((h) => (
        <div className="network-row is-ready" key={h.addr}>
          <p>
            <strong>{h.host}</strong> runs Wheelhouse and is in no fleet.
            <span className="muted small network-how">
              Adding it takes two steps: this machine makes a one-time code, and you enter that code on {h.host}. The code is what proves {h.host} is yours to add, so nothing joins by being on the network alone.
            </span>
          </p>
          {code?.host === h.host ? (
            <p className="network-code" role="status">
              <strong>Step 2 of 2.</strong> On {h.host}, open the Wheelhouse app and enter <code>{code.code}</code>, or run <code>wheelhouse join {code.code}</code> there. The code works once, for {Math.round(code.expires_in_s / 60)} minutes. {h.host} appears above as a machine when it has joined.
            </p>
          ) : (
            <p className="actions">
              <button className="strong" onClick={() => add(h)}>
                Make a code for {h.host}
              </button>
            </p>
          )}
        </div>
      ))}

      {others.map((m) => (
        <div className="network-row" key={m.id}>
          <p>
            <strong>{m.name}</strong> is in this fleet.
            {view?.missing.includes(m.name) && " It is no longer on the private network."}
          </p>
          {gone === m.name ? (
            <p className="actions" role="alertdialog" aria-label={`Remove ${m.name}`}>
              Remove {m.name} from the fleet? Its work so far stays in the log; nothing it does afterwards is accepted.
              <button onClick={() => remove(m.name)}>Yes</button>
              <button onClick={() => setGone("")}>No</button>
            </p>
          ) : (
            <p className="actions">
              <button className="quiet" onClick={() => setGone(m.name)}>
                Remove from fleet…
              </button>
            </p>
          )}
        </div>
      ))}

      {elsewhere.map((h) => (
        <div className="network-row" key={h.addr}>
          <p>
            <strong>{h.host}</strong> runs Wheelhouse in another fleet{h.fleet_name && `, “${h.fleet_name}”`}.
          </p>
        </div>
      ))}
      {removed.map((h) => (
        <div className="network-row" key={h.addr}>
          <p>
            <strong>{h.host}</strong> was removed from this fleet. To bring it back, open Wheelhouse on {h.host} and choose <em>Reset this machine</em>; it then appears here to be added again.
          </p>
        </div>
      ))}

      {view && !error && ready.length === 0 && <p className="muted">No computer is waiting to be added. One appears here once Wheelhouse is installed on it and it is on the private network.</p>}
      {none.length > 0 && <p className="muted">Without Wheelhouse: {names(none)}.</p>}
      {off.length > 0 && <p className="muted">Off or asleep: {names(off)}.</p>}
    </section>
  );
}

/** For a machine that was removed, or is leaving: forget the fleet so it can join one again. */
export function Reset({ name, removed }: { name: string; removed: boolean }) {
  const [sure, setSure] = useState(false);
  const [fail, setFail] = useState("");
  const [gone, setGone] = useState(false);
  return (
    <section className="card network" aria-labelledby="reset-title">
      <h2 id="reset-title">{removed ? `${name} was removed from this fleet` : `Take ${name} out of this fleet`}</h2>
      <p className="muted">
        {removed ? "Nothing it does is accepted by the other machines any more. " : ""}Resetting deletes this machine's copy of the fleet's log and gives it a new identity, so it can join this fleet again or another one. The other machines keep everything.
        {!removed && " Afterwards, remove it from the fleet on another machine too."} Repositories and agent settings on this machine are not touched.
      </p>
      {fail && (
        <p className="banner" role="alert">
          <span aria-hidden="true">✕</span> Can't reset: {fail}
        </p>
      )}
      {gone ? (
        <p className="notice" role="status">
          <span aria-hidden="true">✓</span> Reset. The daemon is restarting; this window shows the joining screen in a few seconds.
        </p>
      ) : sure ? (
        <p className="actions" role="alertdialog" aria-label="Reset this machine">
          <span>Delete this machine's copy of the log and give it a new identity?</span>
          <button className="danger" onClick={() => post("/v1/reset").then(() => setGone(true)).catch((e) => (setFail(message(e)), setSure(false)))}>
            Yes, reset {name}
          </button>
          <button onClick={() => setSure(false)}>No</button>
        </p>
      ) : (
        <p className="actions">
          <button className={removed ? "strong" : "danger"} onClick={() => setSure(true)}>
            Reset this machine…
          </button>
        </p>
      )}
    </section>
  );
}

/** For a machine in no fleet: start one, or join one found on the network. */
export function Join() {
  const [view, error, reload] = useNetwork();
  const [fail, setFail] = useState("");
  const [busy, setBusy] = useState(false);
  const [codes, setCodes] = useState<Record<string, string>>({});
  const [name, setName] = useState("");
  const fleets = (view?.hosts ?? []).filter((h) => h.state === "other_fleet");

  const act = (what: string, p: Promise<unknown>) => {
    setFail("");
    setBusy(true);
    p.then(() => reload(true))
      .catch((e) => setFail(`Can't ${what}: ${message(e)}`))
      .finally(() => setBusy(false));
  };

  return (
    <section className="card onboarding network">
      <h2>This machine isn't in a fleet yet</h2>
      {fail && (
        <p className="banner" role="alert">
          <span aria-hidden="true">✕</span> {fail}
        </p>
      )}
      {error && <p className="muted">Can't read the private network: {error}</p>}

      {fleets.map((h) => (
        <form
          className="network-row is-ready filters"
          key={h.addr}
          onSubmit={(e) => {
            e.preventDefault();
            act(`join through ${h.host}`, post("/v1/join", { addr: h.addr, code: codes[h.addr] ?? "" }));
          }}
        >
          <p>
            <strong>{h.host}</strong> is in {h.fleet_name ? `the fleet “${h.fleet_name}”` : "a fleet"}. To join it, open the Wheelhouse app on {h.host}, choose <em>Make a code</em> beside this machine, and enter the code it shows.
          </p>
          <label>
            Code from {h.host}
            <input value={codes[h.addr] ?? ""} onChange={(e) => setCodes({ ...codes, [h.addr]: e.target.value })} placeholder="ABCD-EFGH" autoCapitalize="characters" spellCheck={false} />
          </label>
          <button type="submit" disabled={busy || !(codes[h.addr] ?? "").trim()}>
            Join
          </button>
        </form>
      ))}
      {view && !error && fleets.length === 0 && <p className="muted">No fleet answered on the private network. A machine that is in one must be on and running Wheelhouse.</p>}

      <form
        className="network-row filters"
        onSubmit={(e) => {
          e.preventDefault();
          act("start a fleet", post("/v1/init", { fleet_name: name.trim() || "fleet" }));
        }}
      >
        <p>Or start a new fleet with this machine as its first member.</p>
        <label>
          Fleet name
          <input value={name} onChange={(e) => setName(e.target.value)} />
        </label>
        <button type="submit" disabled={busy}>
          Start a fleet
        </button>
      </form>
    </section>
  );
}
