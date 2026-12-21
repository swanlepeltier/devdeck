// SPDX-License-Identifier: AGPL-3.0-only
import { useEffect, useState, useRef } from "react";
import { Terminal } from "@xterm/xterm";
import { FitAddon } from "@xterm/addon-fit";
import "@xterm/xterm/css/xterm.css";
import {
  Play,
  Square,
  RotateCw,
  Trash2,
  ExternalLink,
  TerminalSquare,
  X,
} from "lucide-react";
import { api, events, report, type Project } from "./api";
import type { Target } from "./Forge";
type Tree = {
  id: string;
  key: string;
  path: string;
  sha: string;
  number?: number;
  branch?: string;
};
type Launch = {
  key: string;
  sub?: string;
  name: string;
  env?: string;
  tree?: string;
};
type Job = {
  id: number;
  label: string;
  running: boolean;
  ports: number[];
  exit?: number;
};
type Plan = {
  revision: string;
  fingerprint: string;
  trusted: boolean;
  exec: string;
  cwd: string;
  env: string;
  commands: Record<string, { exec: string }>;
};
type Runtime = {
  trees: Record<string, Tree>;
  tested: Record<string, string>;
  jobs: Job[];
};
export type Controller = ReturnType<typeof useRunner>;
export function useRunner(active: boolean) {
  const [jobs, setJobs] = useState<Job[]>([]),
    [trees, setTrees] = useState<Tree[]>([]),
    [tested, history] = useState<Record<string, string>>({}),
    [focus, open] = useState(0),
    [logs, write] = useState(""),
    [pending, ask] = useState<{ request: Launch; plan: Plan }>(),
    [busy, setBusy] = useState(false);
  const launches = useRef(new Map<number, Launch>()),
    ws = useRef<WebSocket | null>(null),
    current = useRef(0);
  function select(id: number) {
    write("");
    current.current = id;
    open(id);
    if (ws.current?.readyState === 1) ws.current.send(String(id));
  }
  async function update() {
    const state = await api<Runtime>("runtime");
    setTrees(Object.values(state.trees));
    history(state.tested);
    setJobs(state.jobs);
  }
  useEffect(() => {
    if (!active) return;
    let closed = false,
      timer: number;
    function connect() {
      const socket = events();
      ws.current = socket;
      socket.onopen = () => {
        socket.send(String(current.current));
        update().catch(report);
      };
      socket.onmessage = (e) => {
        const packet = JSON.parse(e.data);
        setJobs(packet.jobs);
        if (packet.id === current.current) write(packet.logs || "");
      };
      socket.onclose = () => {
        if (!closed) timer = window.setTimeout(connect, 2500);
      };
    }
    connect();
    return () => {
      closed = true;
      clearTimeout(timer);
      ws.current?.close();
    };
  }, [active]);
  async function start(
    request: Launch,
    plan: Plan,
    mode: "auto" | "once" | "remember",
  ) {
    setBusy(true);
    ask(undefined);
    try {
      const { id } = await api<{ id: number }>("start", {
        ...request,
        fingerprint: plan.fingerprint,
        approved: mode !== "auto",
        remember: mode === "remember",
      });
      launches.current.set(id, request);
      select(id);
      await update();
    } catch (e) {
      if (
        mode === "auto" &&
        e instanceof Error &&
        e.message.startsWith("Approval required")
      ) {
        ask({ request, plan: await api<Plan>("plan", request) });
      } else report(e);
    } finally {
      setBusy(false);
    }
  }
  async function launch(request: Launch) {
    try {
      const plan = await api<Plan>("plan", request);
      if (plan.trusted && !request.tree && !request.env)
        await start(request, plan, "auto");
      else ask({ request, plan });
    } catch (e) {
      report(e);
    }
  }
  async function prepare({ p, pr, branch }: Target, sha: string) {
    setBusy(true);
    try {
      const tree = await api<Tree>("prepare", {
        key: p.key,
        number: pr?.number,
        sha,
        branch,
      });
      await update();
      await launch({ key: p.key, tree: tree.id, name: "run" });
    } catch (e) {
      report(e);
    } finally {
      setBusy(false);
    }
  }
  async function stop(id: number) {
    await api("stop", { id });
    await update();
  }
  async function restart(id: number) {
    const request = launches.current.get(id);
    if (request) {
      if (jobs.find((j) => j.id === id)?.running) await stop(id);
      await launch(request);
    }
  }
  return {
    jobs,
    trees,
    tested,
    focus,
    logs,
    select,
    launch,
    prepare,
    stop,
    restart,
    launches,
    update,
    ask,
    pending,
    start,
    busy,
  };
}
export function Approval({ r }: { r: Controller }) {
  const d = useRef<HTMLDialogElement>(null);
  useEffect(() => {
    d.current?.showModal();
  }, []);
  if (!r.pending) return null;
  const { request, plan } = r.pending;
  return (
    <dialog ref={d} onCancel={() => r.ask(undefined)}>
      <h2>Run {request.name}?</h2>
      <p>
        Code runs with your OS permissions. A worktree is not a sandbox. Review
        the scripts and dependencies first.
      </p>
      <code>{plan.cwd}</code>
      <p>
        Revision <code>{plan.revision}</code>
      </p>
      <pre className="command">{plan.exec}</pre>
      <p>Environment: {plan.env || "No injected file"}</p>
      <details>
        <summary>All commands in this manifest</summary>
        {Object.entries(plan.commands).map(([k, c]) => (
          <p key={k}>
            {k} <code>{c.exec}</code>
          </p>
        ))}
      </details>
      <button
        disabled={r.busy}
        className="primary"
        onClick={() => r.start(request, plan, "once")}
      >
        Run once
      </button>
      {!request.tree && (
        <button
          disabled={r.busy}
          onClick={() => r.start(request, plan, "remember")}
        >
          Trust this manifest and revision
        </button>
      )}
      <button onClick={() => r.ask(undefined)}>Cancel</button>
    </dialog>
  );
}
export function Commands({
  p,
  sub,
  r,
}: {
  p: Project;
  sub: string;
  r: Controller;
}) {
  const [file, setFile] = useState("default");
  const part = p.subprojects.find((s) => s.id === sub) || p;
  return (
    <>
      <h3>Commands</h3>
      {p.env_files.length > 0 && (
        <select
          className="w-full"
          aria-label="Launch environment"
          value={file}
          onChange={(e) => setFile(e.target.value)}
        >
          <option value="default">Manifest environment</option>
          <option value="">No injected file</option>
          {p.env_files.map((f) => (
            <option key={f.id} value={"id:" + f.id}>
              {f.label} · {f.path}
            </option>
          ))}
        </select>
      )}
      {!p.manifest ? (
        <p>Generate a manifest to enable commands.</p>
      ) : (
        <>
          {Object.entries(part.commands).map(([name, c]) => (
            <button
              className="row"
              key={name}
              onClick={() =>
                r.launch({
                  key: p.key,
                  sub,
                  name,
                  env: file === "default" ? c.env_file : file.slice(3),
                })
              }
            >
              <Play />
              {name}
              <code>{c.exec}</code>
            </button>
          ))}
        </>
      )}
    </>
  );
}
function Ports({ job }: { job: Job }) {
  return (
    <>
      {job.ports?.map((p) => (
        <a
          key={p}
          target="_blank"
          rel="noreferrer"
          href={"http://127.0.0.1:" + p}
          title="For a remote host, forward this port over SSH first"
        >
          Open :{p}
          <ExternalLink />
        </a>
      ))}
    </>
  );
}
export function Processes({ r }: { r: Controller }) {
  return (
    <section className="list">
      <button
        disabled={!r.jobs.some((j) => j.running)}
        onClick={() => {
          if (confirm("Stop all running processes?"))
            api("stopAll").then(r.update).catch(report);
        }}
      >
        <Square />
        Stop all
      </button>
      {!r.jobs.length && (
        <p>No process yet. Select a project to run a manifest command.</p>
      )}
      {r.jobs.map((j) => (
        <div className="row" key={j.id}>
          <button onClick={() => r.select(j.id)}>
            <TerminalSquare />
            {j.label} #{j.id}
          </button>
          {j.ports?.some((port) =>
            r.jobs.some(
              (other) =>
                other.id !== j.id &&
                other.running &&
                other.ports?.includes(port),
            ),
          ) && <span className="amber">Shared port</span>}
          <span className={j.running ? "mint" : ""}>
            {j.running ? "Running" : "Exited " + (j.exit ?? "")}
          </span>
          <Ports job={j} />
          {r.launches.current.has(j.id) && (
            <button onClick={() => r.restart(j.id).catch(report)}>
              <RotateCw />
              Restart
            </button>
          )}
          {j.running && (
            <button onClick={() => r.stop(j.id).catch(report)}>
              <Square />
              Stop
            </button>
          )}
        </div>
      ))}
    </section>
  );
}
export function Trees({ r }: { r: Controller }) {
  return (
    <section className="list">
      {!r.trees.length && (
        <p>Choose a branch or pull request, then select Test locally.</p>
      )}
      {r.trees.map((t) => (
        <div className="tree" key={t.id}>
          <strong>
            {t.branch || "PR #" + t.number} · {t.sha.slice(0, 10)}
          </strong>
          <p>{t.path}</p>
          <div className="line">
            <button
              onClick={() => r.launch({ key: t.key, tree: t.id, name: "run" })}
            >
              <Play />
              Run
            </button>
            <button
              onClick={() => {
                if (
                  confirm(
                    "Remove this clean worktree? Local, untracked or ignored files will block removal.",
                  )
                )
                  api("cleanup", { key: t.key, tree: t.id })
                    .then(r.update)
                    .catch(report);
              }}
            >
              <Trash2 />
              Clean up
            </button>
          </div>
        </div>
      ))}
    </section>
  );
}
export function Dock({ r }: { r: Controller }) {
  const el = useRef<HTMLDivElement>(null),
    term = useRef<Terminal | null>(null),
    prev = useRef("");
  const job = r.jobs.find((j) => j.id === r.focus);
  useEffect(() => {
    const t = new Terminal({
      disableStdin: true,
      convertEol: true,
      fontSize: 13,
      theme: { background: "#101216", foreground: "#d1d9e6" },
    });
    term.current = t;
    const fit = new FitAddon();
    t.loadAddon(fit);
    t.open(el.current!);
    const ob = new ResizeObserver(() => fit.fit());
    ob.observe(el.current!);
    return () => {
      ob.disconnect();
      t.dispose();
    };
  }, []);
  useEffect(() => {
    const t = term.current!;
    if (r.logs.startsWith(prev.current))
      t.write(r.logs.slice(prev.current.length));
    else {
      t.reset();
      t.write(r.logs);
    }
    prev.current = r.logs;
  }, [r.logs]);
  return (
    <section className="dock">
      <header className="line">
        <TerminalSquare />
        {job?.label}
        {job && <Ports job={job} />}
        {job?.running && (
          <button onClick={() => r.stop(r.focus).catch(report)}>
            <Square />
            Stop
          </button>
        )}
        <button
          className="push"
          aria-label="Hide terminal"
          onClick={() => r.select(0)}
        >
          <X />
        </button>
      </header>
      <div ref={el} className="terminal" />
    </section>
  );
}
