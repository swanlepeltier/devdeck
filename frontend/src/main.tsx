// SPDX-License-Identifier: AGPL-3.0-only
import { useEffect, useState, useRef, useMemo, type ReactNode } from "react";
import { createRoot } from "react-dom/client";
import {
  QueryClient,
  QueryClientProvider,
  useQuery,
} from "@tanstack/react-query";
import {
  PanelsTopLeft,
  Network,
  Settings,
  Info,
  FolderPlus,
  RefreshCw,
  Search,
  X,
  Layers,
  Menu,
  GitBranch,
  ArrowRight,
  LockKeyhole,
  FolderGit2,
  Check,
  CircleAlert,
} from "lucide-react";
import {
  api,
  useUI,
  report,
  unlock,
  type Project,
  type Layout,
  type Workspace,
} from "./api";
import { MapView } from "./Map";
import "./style.css";
import { Environment } from "./Environment";
import { Approval, Commands, Processes, Trees, Dock, useRunner } from "./Run";
import { TerminalSquare, GitFork, Play } from "lucide-react";
import { useForge, Inbox, Branches, Clone, Review, type Target } from "./Forge";
import { GitPullRequest, CloudDownload } from "lucide-react";
const cache = new QueryClient({
  defaultOptions: { queries: { retry: false, refetchOnWindowFocus: false } },
});
const blank: Layout = { positions: {}, groups: {}, edges: [] };
function Brand() {
  return (
    <div className="brand line">
      <Layers />
      DevDeck
    </div>
  );
}
function Modal({
  title,
  close,
  children,
}: {
  title: string;
  close: () => void;
  children: ReactNode;
}) {
  const d = useRef<HTMLDialogElement>(null);
  useEffect(() => {
    d.current?.showModal();
  }, []);
  return (
    <dialog ref={d} onCancel={close}>
      <header className="line">
        <h2>{title}</h2>
        <button className="push" aria-label="Close" onClick={close}>
          <X />
        </button>
      </header>
      {children}
    </dialog>
  );
}
function App() {
  const [ready, setReady] = useState(false),
    [busy, setBusy] = useState(false),
    [view, setView] = useState("Project map"),
    [menu, setMenu] = useState(false),
    [modal, setModal] = useState(""),
    [q, setQ] = useState(""),
    [filter, setFilter] = useState("All projects"),
    [id, setId] = useState(""),
    [sub, setSub] = useState(""),
    [command, setCommand] = useState(""),
    [layout, setLayout] = useState<Layout>(blank);
  const error = useUI((s) => s.error);
  const { data, refetch, isFetching } = useQuery<Workspace>({
    queryKey: ["workspace"],
    enabled: ready,
    queryFn: () => api("scan"),
    refetchInterval: 30000,
    throwOnError: false,
  });
  const refresh = () => {
    void forge.refresh();
    void refetch().then((r) => {
      if (r.error) report(r.error);
    });
  };
  const projects = data?.projects || [];
  const project = projects.find((p) => p.key === id);
  const r = useRunner(ready);
  const forge = useForge(projects, ready);
  const countKey = JSON.stringify(forge.counts);
  const counts = useMemo(
    () => JSON.parse(countKey) as Record<string, number>,
    [countKey],
  );
  const [target, setTarget] = useState<Target>();
  function review(t: Target) {
    setTarget(t);
    navigate("Review");
  }
  const visible = useMemo(
    () =>
      projects.filter(
        (p) =>
          [
            p.name,
            p.path,
            p.description,
            ...p.stack,
            ...p.tags,
            p.git.branch,
            layout.groups[p.key],
            ...p.subprojects.map((s) => s.name),
          ]
            .join(" ")
            .toLowerCase()
            .includes(q.toLowerCase()) &&
          (filter === "All projects" ||
            (filter === "Uncommitted"
              ? p.git.dirty
              : layout.groups[p.key] === filter)),
      ),
    [projects, q, filter, layout],
  );
  const select = (p: Project, child = "") => {
    setId(p.key);
    setSub(child);
    setMenu(false);
    setModal("");
  };
  const pending = useRef(Promise.resolve());
  const save = (l: Layout) => {
    setLayout(l);
    pending.current = pending.current
      .then(async () => {
        await api("layout", { layout: l });
      })
      .catch(report);
  };
  const views = [
    ["Project map", Network],
    ["Overview", PanelsTopLeft],
    ["Pull requests", GitPullRequest],
    ["Processes", TerminalSquare],
    ["Worktrees", GitFork],
  ] as const;
  function navigate(name: string) {
    setId("");
    setView(name);
    setMenu(false);
    setModal("");
  }
  function show(name: string) {
    setCommand("");
    setMenu(false);
    setModal(name);
  }
  useEffect(() => {
    function key(e: KeyboardEvent) {
      if (!ready) return;
      if ((e.ctrlKey || e.metaKey) && e.key.toLowerCase() === "k") {
        e.preventDefault();
        show("Commands");
      }
      if (e.key === "Escape" && !document.querySelector("dialog[open]")) {
        setId("");
        setMenu(false);
      }
    }
    window.addEventListener("keydown", key);
    return () => window.removeEventListener("keydown", key);
  }, [ready]);
  const commands: [string, () => void][] = [
    ...views.map(([v]): [string, () => void] => [v, () => navigate(v)]),
    [
      "Refresh workspace",
      () => {
        refresh();
        show("");
      },
    ],
    [
      "Stop all processes",
      () => {
        show("");
        if (confirm("Stop all processes?")) api("stopAll").catch(report);
      },
    ],
    ...projects
      .filter((p) => p.manifest && p.commands.run)
      .map((p): [string, () => void] => [
        "Run " + p.name,
        () => {
          show("");
          r.launch({ key: p.key, name: "run", env: p.commands.run.env_file });
        },
      ]),
    ["Clone repository", () => show("Clone repository")],
    ["Configure roots", () => show("Workspace folders")],
    ...projects.map((p): [string, () => void] => [
      "Open " + p.name,
      () => select(p),
    ]),
  ];
  const notice = error && (
    <div role="alert" className="notice line">
      <CircleAlert />
      {error}
      <button aria-label="Dismiss" onClick={() => report("")}>
        <X />
      </button>
    </div>
  );
  if (!ready)
    return (
      <main className="center">
        <form
          className="login"
          onSubmit={async (e) => {
            e.preventDefault();
            const input = e.currentTarget.elements.namedItem(
              "session",
            ) as HTMLInputElement;
            unlock(input.value.trim());
            input.value = "";
            setBusy(true);
            try {
              const w = await api<Workspace>("scan");
              cache.setQueryData(["workspace"], w);
              setLayout(w.layout || blank);
              report("");
              setReady(true);
            } catch (e) {
              unlock("");
              report(e);
            } finally {
              setBusy(false);
            }
          }}
        >
          <Brand />
          <h1>Unlock your workspace</h1>
          <p>
            Run <code>devdeck token</code> on the host. With Compose, use{" "}
            <code>docker compose exec devdeck devdeck token</code>.
          </p>
          <label>
            Session token
            <input
              autoFocus
              autoComplete="off"
              name="session"
              type="password"
              required
            />
          </label>
          <button className="primary" disabled={busy}>
            <LockKeyhole />
            {busy ? "Scanning…" : "Unlock DevDeck"}
          </button>
          {notice}
        </form>
      </main>
    );
  return (
    <div className="shell">
      <aside className={"rail " + (menu ? "shown" : "")}>
        <Brand />
        <button className="search" onClick={() => show("Commands")}>
          <Search />
          Commands<kbd className="push">Ctrl K</kbd>
        </button>
        {views.map(([name, Icon]) => (
          <button
            key={name}
            onClick={() => navigate(name)}
            className={view === name ? "active" : ""}
          >
            <Icon />
            {name}
          </button>
        ))}
        <button onClick={() => show("Clone repository")}>
          <CloudDownload />
          Clone repository
        </button>
        <div className="line railTitle">
          Projects <span>{projects.length}</span>
          <button
            className="push"
            aria-label="Manage folders"
            onClick={() => show("Workspace folders")}
          >
            <FolderPlus />
          </button>
        </div>
        <section className="grow overflow-auto">
          {projects.map((p) => (
            <button
              key={p.key}
              className={p.key === id ? "active" : ""}
              onClick={() => select(p)}
            >
              <FolderGit2 />
              <span className="truncate">{p.name}</span>
              {p.git.dirty && <i className="dot push" />}
            </button>
          ))}
        </section>
        <button onClick={() => show("Workspace folders")}>
          <Settings />
          Workspace folders
        </button>
        <button onClick={() => show("About")}>
          <Info />
          About<span className="push">v{data?.version}</span>
        </button>
      </aside>
      <main className="desk">
        <header className="bar line">
          <button
            className="mobile"
            onClick={() => setMenu(!menu)}
            aria-label="Menu"
          >
            <Menu />
          </button>
          <h1>{view}</h1>
          <div className="push line">
            <button onClick={refresh} aria-label="Refresh">
              <RefreshCw className={isFetching ? "spin" : ""} />
            </button>
            <button
              className="primary"
              onClick={() => show("Workspace folders")}
            >
              <FolderPlus />
              Add folder
            </button>
          </div>
        </header>
        {notice}
        <div className="tray">
          <div className="surface">
            {view === "Processes" && <Processes r={r} />}
            {view === "Worktrees" && <Trees r={r} />}
            {view === "Pull requests" && (
              <Inbox items={projects} f={forge} open={review} />
            )}
            {view === "Review" && target && (
              <Review
                target={target}
                close={() => {
                  navigate("Pull requests");
                  refresh();
                }}
              >
                {(sha: string) => (
                  <>
                    <button
                      disabled={r.busy}
                      onClick={() => r.prepare(target, sha)}
                    >
                      <Play />
                      Test locally
                    </button>
                    {target.pr &&
                      r.tested[target.p.key + ":" + target.pr.number] && (
                        <span className="amber">
                          {r.tested[target.p.key + ":" + target.pr.number] ===
                          target.pr.sha
                            ? "Launched this revision"
                            : "Changed since last launch"}
                        </span>
                      )}
                  </>
                )}
              </Review>
            )}
            {["Project map", "Overview"].includes(view) && (
              <>
                <div className="tools line">
                  <label className="line">
                    <Search />
                    <input
                      placeholder="Find a project, branch or stack"
                      value={q}
                      onChange={(e) => setQ(e.target.value)}
                    />
                  </label>
                  <select
                    aria-label="Filter projects"
                    value={filter}
                    onChange={(e) => setFilter(e.target.value)}
                  >
                    {[
                      "All projects",
                      "Uncommitted",
                      ...new Set(Object.values(layout.groups).filter(Boolean)),
                    ].map((g) => (
                      <option key={g}>{g}</option>
                    ))}
                  </select>
                </div>
                {!visible.length ? (
                  <div className="center empty">
                    <Network />
                    <h2>
                      {projects.length
                        ? "No matching projects"
                        : "Map your repositories"}
                    </h2>
                    <p>
                      {projects.length
                        ? "Change your search or filter."
                        : "Add a folder on the host to discover Git projects. Scanning does not run project commands."}
                    </p>
                    <button
                      onClick={() =>
                        projects.length
                          ? (setQ(""), setFilter("All projects"))
                          : show("Workspace folders")
                      }
                    >
                      {projects.length ? "Clear filters" : "Choose a folder"}
                      <ArrowRight />
                    </button>
                  </div>
                ) : view === "Project map" ? (
                  <MapView
                    items={visible}
                    select={select}
                    selected={id}
                    layout={layout}
                    save={save}
                    counts={counts}
                  />
                ) : (
                  <section className="list">
                    {visible.map((p) => (
                      <button
                        className="row"
                        key={p.key}
                        onClick={() => select(p)}
                      >
                        <FolderGit2 />
                        <strong>{p.name}</strong>
                        <code>{p.git.branch}</code>
                        <span className="push">
                          {counts[p.key] != null ? counts[p.key] + " PRs" : ""}
                        </span>
                        <span className={p.git.dirty ? "amber" : "mint"}>
                          {p.git.dirty
                            ? "Uncommitted"
                            : p.git.sha
                              ? "Clean"
                              : "Unavailable"}
                        </span>
                      </button>
                    ))}
                  </section>
                )}
              </>
            )}
          </div>
          {project && (
            <aside className="inspector" key={id + sub}>
              <header className="line">
                <h2>{project.name}</h2>
                <button
                  aria-label="Close inspector"
                  className="push"
                  onClick={() => setId("")}
                >
                  <X />
                </button>
              </header>
              <code>{project.path}</code>
              <p className="line">
                <GitBranch />
                {project.git.branch}
              </p>
              <form
                className="line"
                onSubmit={(e) => {
                  e.preventDefault();
                  save({
                    ...layout,
                    groups: {
                      ...layout.groups,
                      [id]: String(
                        new FormData(e.currentTarget).get("group"),
                      ).trim(),
                    },
                  });
                }}
              >
                <input
                  name="group"
                  placeholder="Group name"
                  maxLength={40}
                  defaultValue={layout.groups[id] || ""}
                />
                <button aria-label="Save group">
                  <Check />
                </button>
              </form>
              <p>{project.issue || project.description}</p>
              <div className="chips">
                {[...project.stack, ...project.tags].map((s, i) => (
                  <span key={i}>{s}</span>
                ))}
              </div>
              {!project.manifest && (
                <button
                  onClick={() =>
                    api("generate", { key: id }).then(refresh).catch(report)
                  }
                >
                  Generate manifest
                </button>
              )}
              {project.subprojects.length > 0 && (
                <select
                  className="mt-3 w-full"
                  aria-label="Subproject"
                  value={sub}
                  onChange={(e) => setSub(e.target.value)}
                >
                  <option value="">{project.name}</option>
                  {project.subprojects.map((c) => (
                    <option key={c.id} value={c.id}>
                      {c.name}
                    </option>
                  ))}
                </select>
              )}
              <Commands p={project} sub={sub} r={r} />
              <Environment p={project} />
              <Branches p={project} open={review} />
              <Inbox items={[project]} f={forge} open={review} />
            </aside>
          )}
        </div>
        {r.focus > 0 && <Dock r={r} key={r.focus} />}
        {r.pending && <Approval r={r} />}
        <footer className="status line">
          <span className="mint">Local workspace</span>
          {visible.length} projects
          <button className="push" onClick={() => navigate("Processes")}>
            {r.jobs.filter((j) => j.running).length} running
          </button>
          {data?.roots.length} {data?.roots.length === 1 ? "root" : "roots"}
        </footer>
      </main>
      {modal && (
        <Modal title={modal} close={() => show("")}>
          {modal === "Workspace folders" && (
            <form
              onSubmit={async (e) => {
                e.preventDefault();
                const roots = String(new FormData(e.currentTarget).get("roots"))
                  .split("\n")
                  .map((s) => s.trim())
                  .filter(Boolean);
                try {
                  await api("roots", { roots });
                  refresh();
                  show("");
                } catch (e) {
                  report(e);
                  show("");
                }
              }}
            >
              <p>
                Absolute paths on the DevDeck host, one per line. In Docker use
                /projects.
              </p>
              <textarea
                name="roots"
                autoFocus
                defaultValue={data?.roots.join("\n")}
                placeholder="/home/me/projects"
              />
              <button className="primary">Save and scan</button>
            </form>
          )}
          {modal === "Clone repository" && (
            <Clone
              roots={data?.roots || []}
              done={() => {
                show("");
                refresh();
              }}
            />
          )}
          {modal === "Commands" && (
            <>
              <input
                autoFocus
                placeholder="Find a command…"
                value={command}
                onChange={(e) => setCommand(e.target.value)}
                onKeyDown={(e) => {
                  if (e.key === "Enter")
                    commands.find(([s]) =>
                      s.toLowerCase().includes(command.toLowerCase()),
                    )?.[1]();
                }}
              />
              {commands
                .filter(([s]) =>
                  s.toLowerCase().includes(command.toLowerCase()),
                )
                .map(([s, fn], i) => (
                  <button key={i} onClick={fn}>
                    {s}
                  </button>
                ))}
            </>
          )}
          {modal === "About" && (
            <>
              <Brand />
              <p>
                Version {data?.version} · Copyright (c) 2026 Swan LE PELTIER
              </p>
              <a
                href="https://github.com/swanlepeltier/devdeck"
                target="_blank"
                rel="noreferrer"
              >
                Source code
              </a>{" "}
              ·{" "}
              <a
                href="https://github.com/swanlepeltier/devdeck/blob/main/LICENSE"
                target="_blank"
                rel="noreferrer"
              >
                AGPL-3.0-only
              </a>
            </>
          )}
        </Modal>
      )}
    </div>
  );
}
createRoot(document.getElementById("root")!).render(
  <QueryClientProvider client={cache}>
    <App />
  </QueryClientProvider>,
);
