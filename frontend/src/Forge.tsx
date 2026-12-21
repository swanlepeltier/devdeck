// SPDX-License-Identifier: AGPL-3.0-only
import { useState, useMemo } from "react";
import { useQueries, useQuery } from "@tanstack/react-query";
import {
  GitMerge,
  GitBranch,
  GitPullRequest,
  CloudDownload,
  Bot,
} from "lucide-react";
import { api, report, type Project } from "./api";
export type PR = {
  number: number;
  title: string;
  author: string;
  agent: boolean;
  ci: string;
  review: string;
  mergeable: string;
  sha: string;
  branch: string;
  url: string;
};
export type Target = { p: Project; pr?: PR; branch?: string };
export function useForge(items: Project[], active: boolean) {
  const gh = useQuery({
    queryKey: ["gh"],
    queryFn: () => api<boolean>("github"),
    enabled: active,
    refetchInterval: 120000,
  });
  const all = useQueries({
    queries: items.map((p) => ({
      queryKey: ["prs", p.key],
      queryFn: () => api<PR[]>("prs", { key: p.key }),
      enabled: gh.data === true,
      refetchInterval: 120000,
      staleTime: 60000,
    })),
  });
  const counts: Record<string, number> = {},
    prs: Record<string, PR[]> = {},
    issues: Record<string, string> = {};
  all.forEach((r, i) => {
    const k = items[i].key;
    if (r.data) {
      counts[k] = r.data.length;
      prs[k] = r.data;
    }
    if (r.error) issues[k] = r.error.message;
  });
  return {
    gh: gh.data,
    counts,
    issues,
    prs,
    refresh: async () => {
      const ok = await gh.refetch();
      if (ok.data) await Promise.all(all.map((r) => r.refetch()));
    },
  };
}
export type Forge = ReturnType<typeof useForge>;
export function Help() {
  return (
    <p>
      GitHub unavailable. Install <code>gh</code> on the host, run{" "}
      <code>gh auth login</code>, then refresh. Local Git features still work.
    </p>
  );
}
export function Clone({ roots, done }: { roots: string[]; done: () => void }) {
  const repos = useQuery({
    queryKey: ["repos"],
    queryFn: () => api<string[]>("repos"),
  });
  const [q, search] = useState(""),
    [root, folder] = useState(roots[0] || ""),
    [busy, set] = useState(false),
    [error, fail] = useState("");
  if (!root) return <p>Add a workspace folder first.</p>;
  if (repos.error) return <Help />;
  return (
    <>
      <p>Destination</p>
      <select
        className="w-full mb-3"
        value={root}
        onChange={(e) => folder(e.target.value)}
      >
        {roots.map((r) => (
          <option key={r}>{r}</option>
        ))}
      </select>
      <input
        autoFocus
        placeholder="Search repositories"
        onChange={(e) => search(e.target.value)}
      />
      {error && <p className="red">{error}</p>}
      {repos.isPending
        ? "Loading…"
        : repos.data
            ?.filter((r) => r.toLowerCase().includes(q.toLowerCase()))
            .map((slug) => (
              <button
                disabled={busy}
                key={slug}
                onClick={async () => {
                  set(true);
                  try {
                    await api("clone", { slug, root });
                    done();
                  } catch (e) {
                    fail(String(e));
                  } finally {
                    set(false);
                  }
                }}
              >
                <CloudDownload />
                {slug}
              </button>
            ))}
    </>
  );
}
export function Branches({
  p,
  open,
}: {
  p: Project;
  open: (t: Target) => void;
}) {
  const r = useQuery({
    queryKey: ["branches", p.key],
    queryFn: () => api<string[]>("branches", { key: p.key }),
  });
  return (
    <details>
      <summary>Branches</summary>
      {r.error && <p>{r.error.message}</p>}
      {r.data?.map((branch) => (
        <button
          className="break-all"
          key={branch}
          onClick={() => open({ p, branch })}
        >
          <GitBranch />
          {branch}
        </button>
      ))}
    </details>
  );
}
export function Inbox({
  items,
  f,
  open,
}: {
  items: Project[];
  f: Forge;
  open: (t: Target) => void;
}) {
  const [filter, set] = useState("All");
  const list = items
    .flatMap((p) => (f.prs[p.key] || []).map((pr) => ({ p, pr })))
    .filter(
      ({ pr }) =>
        filter === "All" ||
        (filter === "Agents"
          ? pr.agent
          : filter === "Needs review"
            ? !/approved/i.test(pr.review)
            : /fail|error/i.test(pr.ci)),
    );
  return (
    <section className="list">
      <div className="line">
        <h2>Pull requests</h2>
        <select
          className="push"
          aria-label="PR filter"
          onChange={(e) => set(e.target.value)}
        >
          {["All", "Agents", "Needs review", "Failing CI"].map((s) => (
            <option key={s}>{s}</option>
          ))}
        </select>
      </div>
      {f.gh === false ? (
        <Help />
      ) : (
        <>
          {!list.length && (
            <p>
              {f.gh === undefined
                ? "Checking GitHub…"
                : "No matching pull requests loaded."}
            </p>
          )}
          {list.map(({ p, pr }) => (
            <button
              className="row"
              key={p.key + pr.number}
              onClick={() => open({ p, pr })}
            >
              {pr.agent ? <Bot className="agent" /> : <GitPullRequest />}
              <strong>
                {p.name} #{pr.number}
              </strong>{" "}
              {pr.title}
              <span className="push">{pr.author}</span>
              <code>{pr.ci}</code>
              {pr.review} · {pr.mergeable}
            </button>
          ))}
          {items
            .filter((p) => f.issues[p.key])
            .map((p) => (
              <p key={p.key}>
                {p.name}: {f.issues[p.key]}
              </p>
            ))}
        </>
      )}
    </section>
  );
}
export function Review({
  target,
  close,
  children,
}: {
  target: Target;
  close: () => void;
  children: (sha: string) => React.ReactNode;
}) {
  const { p, pr, branch } = target,
    body = { key: p.key, number: pr?.number, sha: pr?.sha, branch };
  const [method, set] = useState("squash"),
    [busy, wait] = useState(false);
  const r = useQuery({
    queryKey: ["diff", body],
    queryFn: async () => {
      const review = await api<{ sha: string; base: string; patch: string }>(
        "diff",
        body,
      );
      if (!review.sha || !review.base || (pr && review.sha !== pr.sha))
        throw Error("The revision changed. Refresh and review again.");
      return review;
    },
    gcTime: 0,
  });
  const diff = useMemo(() => {
    const lines = (r.data?.patch || "").split("\n");
    return {
      lines,
      files: lines.filter((l) => l.startsWith("diff --git ")),
      adds: lines.filter((l) => l.startsWith("+") && !l.startsWith("+++"))
        .length,
      deletes: lines.filter((l) => l.startsWith("-") && !l.startsWith("---"))
        .length,
    };
  }, [r.data]);
  async function act(op: string) {
    if (
      !pr ||
      (op === "merge" && (!r.isSuccess || r.data.sha !== pr.sha)) ||
      !confirm(
        `${op === "close" ? "Close" : method + " merge"} ${p.name} #${pr.number}?\n${pr.sha}\nCI: ${pr.ci} · ${pr.review} · ${pr.mergeable}`,
      )
    )
      return;
    wait(true);
    try {
      await api(op, { ...body, method, sha: r.data?.sha ?? pr.sha });
      close();
    } catch (e) {
      report(e);
    } finally {
      wait(false);
    }
  }
  return (
    <section className="list review">
      <div className="line flex-wrap">
        <button onClick={close}>Back</button>
        <h2>
          {p.name} / {pr ? "#" + pr.number + " " + pr.title : branch}
        </h2>
        {r.isSuccess && (
          <>
            <code>
              {r.data.base.slice(0, 10)} → {r.data.sha.slice(0, 10)}
            </code>
            {children(r.data.sha)}
          </>
        )}
      </div>
      {pr && (
        <>
          <p>
            {pr.agent ? "Agent · " : ""}
            {pr.author} · {pr.branch} · {pr.sha.slice(0, 10)}
          </p>
          <div className="line flex-wrap">
            <code>CI: {pr.ci}</code>
            <code>{pr.review}</code>
            <code>{pr.mergeable}</code>
            <button
              className="push red"
              disabled={busy}
              onClick={() => act("close")}
            >
              Close PR
            </button>
            <select
              aria-label="Merge method"
              value={method}
              onChange={(e) => set(e.target.value)}
            >
              {["squash", "merge", "rebase"].map((m) => (
                <option key={m}>{m}</option>
              ))}
            </select>
            <button
              className="primary"
              disabled={busy || !r.isSuccess || /conflict/i.test(pr.mergeable)}
              onClick={() => act("merge")}
            >
              <GitMerge />
              Merge
            </button>
          </div>
        </>
      )}
      {r.error ? (
        <p className="red">{r.error.message}</p>
      ) : r.isPending ? (
        <p>Loading diff…</p>
      ) : (
        <>
          <details>
            <summary>
              {diff.files.length} files ·{" "}
              <span className="mint">+{diff.adds}</span>{" "}
              <span className="red">-{diff.deletes}</span>
            </summary>
            {diff.files.map((f, i) => (
              <button
                key={i}
                onClick={() =>
                  document
                    .getElementById("line" + diff.lines.indexOf(f))
                    ?.scrollIntoView()
                }
              >
                {f.slice(11)}
              </button>
            ))}
          </details>
          <pre>
            {diff.lines.map((line, i) => (
              <div
                id={"line" + i}
                key={i}
                className={
                  line.startsWith("+")
                    ? "added"
                    : line.startsWith("-")
                      ? "removed"
                      : line.startsWith("@@") || line.startsWith("diff --git")
                        ? "hunk"
                        : ""
                }
              >
                {line || " "}
              </div>
            ))}
          </pre>
        </>
      )}
    </section>
  );
}
