// SPDX-License-Identifier: AGPL-3.0-only
import {
  ReactFlow,
  Background,
  Controls,
  Handle,
  Position,
  applyNodeChanges,
  MarkerType,
  type Node,
  type NodeProps,
  type Edge,
} from "@xyflow/react";
import { useState, useEffect, useMemo } from "react";
import {
  GitBranch,
  GitPullRequest,
  ArrowUp,
  ArrowDown,
  Boxes,
  FolderGit2,
} from "lucide-react";
import { type Layout, type Project, type Part } from "./api";
import "@xyflow/react/dist/style.css";
type Card = Node<
  { p: Project; part?: Part; count?: number; active: boolean; group?: string },
  "project"
>;
function ProjectNode({
  data: { p, part, count, active, group },
}: NodeProps<Card>) {
  const item = part || p;
  return (
    <div
      style={
        group
          ? {
              boxShadow: `0 0 0 3px hsl(${Array.from(group).reduce((a, b) => (a * 31 + b.charCodeAt(0)) % 360, 0)} 55% 65% / 55%)`,
            }
          : undefined
      }
      className={
        "project " + (active ? "selected " : "") + (part ? "child" : "")
      }
    >
      <Handle type="target" position={Position.Left} />
      <div className="line">
        {part ? <Boxes /> : <FolderGit2 />}
        <strong>{item.name}</strong>
        {count != null && (
          <span className="push line">
            <GitPullRequest />
            {count}
          </span>
        )}
      </div>
      {group && <span className="groupname">{group}</span>}
      <p>{part ? part.path : p.issue || p.description || p.path}</p>
      <div className="chips">
        {item.stack.slice(0, 3).map((t) => (
          <span key={t}>{t}</span>
        ))}
      </div>
      <footer className="line">
        <GitBranch />
        {p.git.branch}
        <span className="line push">
          <ArrowUp />
          {p.git.ahead ?? "?"}
          <ArrowDown />
          {p.git.behind ?? "?"}
        </span>
        <span className={p.git.dirty ? "amber" : "mint"}>
          {p.git.dirty ? "Dirty" : p.git.sha ? "Clean" : "?"}
        </span>
      </footer>
      <Handle type="source" position={Position.Right} />
    </div>
  );
}
const nodeTypes = { project: ProjectNode };
export function MapView({
  items,
  layout,
  select,
  selected,
  save,
  counts,
}: {
  items: Project[];
  layout: Layout;
  select: (p: Project, sub?: string) => void;
  selected?: string;
  save: (l: Layout) => void;
  counts: Record<string, number>;
}) {
  const [initial, edges] = useMemo(() => {
    const nodes: Card[] = [],
      edges: Edge[] = [];
    const ids = new Map<string, string>();
    let row = 0;
    const add = (source: string, target: string, label?: string) =>
      edges.push({
        source,
        target,
        id: source + ">" + target,
        label,
        markerEnd: { type: MarkerType.ArrowClosed },
        style: { stroke: "#779bff" },
        labelStyle: { fill: "#dae4ff" },
        labelBgStyle: { fill: "#20242c" },
      });
    items.forEach((p) => {
      if (p.id) ids.set(p.id, p.key);
      p.subprojects.forEach((s) =>
        ids.set(p.id + "/" + s.id, p.key + "/" + s.id),
      );
    });
    items.forEach((p) => {
      if (p.subprojects.length) row = Math.ceil(row / 3) * 3;
      const parts = [undefined, ...p.subprojects];
      parts.forEach((part, j) => {
        const id = p.key + (part ? "/" + part.id : "");
        const position = layout.positions[id] || {
          x: ((row % 3) + j) * 365,
          y: Math.floor(row / 3) * 255,
        };
        nodes.push({
          type: "project",
          id,
          position,
          data: {
            p,
            part,
            count: counts[p.key],
            active: selected === p.key,
            group: layout.groups[p.key],
          },
        });
        if (part) add(p.key, id);
        for (const l of (part || p).links || []) {
          const target = ids.get(p.id + "/" + l.project) ?? ids.get(l.project);
          if (target) add(id, target, l.label);
        }
      });
      row += p.subprojects.length ? 3 : 1;
    });
    for (const e of layout.edges)
      if (
        nodes.some((n) => n.id === e.source) &&
        nodes.some((n) => n.id === e.target)
      )
        add(e.source, e.target);
    return [
      nodes,
      Array.from(new Map(edges.map((e) => [e.id, e])).values()),
    ] as const;
  }, [items, layout, counts, selected]);
  const [nodes, setNodes] = useState(initial);
  useEffect(() => setNodes(initial), [initial]);
  return (
    <ReactFlow<Card>
      nodes={nodes}
      nodeTypes={nodeTypes}
      edges={edges}
      onNodesChange={(changes) => setNodes((n) => applyNodeChanges(changes, n))}
      onNodeClick={(_, n) => select(n.data.p, n.data.part?.id)}
      onNodeDragStop={(_, n) =>
        save({
          ...layout,
          positions: { ...layout.positions, [n.id]: n.position },
        })
      }
      onConnect={(c) => {
        if (c.source !== c.target)
          save({
            ...layout,
            edges: [
              ...layout.edges.filter(
                (e) => e.source !== c.source || e.target !== c.target,
              ),
              { source: c.source, target: c.target },
            ],
          });
      }}
      onEdgeDoubleClick={(_, e) =>
        save({
          ...layout,
          edges: layout.edges.filter(
            (a) => a.source !== e.source || a.target !== e.target,
          ),
        })
      }
      colorMode="dark"
      fitView
      fitViewOptions={{ maxZoom: 1, padding: 0.15 }}
      minZoom={0.1}
      deleteKeyCode={null}
    >
      <Background gap={23} color="#39404e" />
      <Controls showInteractive={false} />
    </ReactFlow>
  );
}
