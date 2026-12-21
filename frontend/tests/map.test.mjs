// SPDX-License-Identifier: AGPL-3.0-only
import assert from "node:assert/strict";
import { readFileSync } from "node:fs";
import { createRequire } from "node:module";
import { test } from "node:test";
import { createElement } from "react";
import { renderToStaticMarkup } from "react-dom/server";
import ts from "typescript";

const require = createRequire(import.meta.url);
const { outputText } = ts.transpileModule(
  readFileSync(new URL("../src/Map.tsx", import.meta.url), "utf8"),
  {
    compilerOptions: {
      module: ts.ModuleKind.CommonJS,
      target: ts.ScriptTarget.ES2022,
      jsx: ts.JsxEmit.ReactJSX,
    },
  },
);
const exports = {};
let edges;
// Render real card contents and expose the edges supplied to the canvas.
new Function("require", "exports", outputText)((id) => {
  if (id.endsWith(".css")) return {};
  if (id !== "@xyflow/react") return require(id);
  return {
    ReactFlow: (props) => {
      edges = props.edges.map(({ source, target }) => [source, target]);
      return props.nodes.map((node) =>
        createElement(props.nodeTypes[node.type], { ...node, key: node.id }),
      );
    },
    Background: () => null,
    Controls: () => null,
    Handle: () => null,
    Position: { Left: "left", Right: "right" },
    MarkerType: { ArrowClosed: "arrowclosed" },
  };
}, exports);

function project(key, id, target) {
  return {
    key,
    id,
    name: key,
    path: key,
    git: { branch: "main" },
    stack: [],
    links: [],
    subprojects: target
      ? [
          { id: "api", name: "API", path: "api", stack: [], links: [] },
          {
            id: "web",
            name: "Web",
            path: "web",
            stack: [],
            links: [{ project: target }],
          },
        ]
      : [],
  };
}

function render(items) {
  return renderToStaticMarkup(
    createElement(exports.MapView, {
      items,
      layout: { positions: {}, groups: {}, edges: [] },
      counts: {},
    }),
  );
}

for (const target of ["api", "service/api"]) {
  test(`resolves ${target} within each clone`, () => {
    const html = render([
      project("clone-a", "service", target),
      project("clone-b", "service", target),
    ]);
    assert.deepEqual(
      edges.filter(([source]) => source.endsWith("/web")),
      [
        ["clone-a/web", "clone-a/api"],
        ["clone-b/web", "clone-b/api"],
      ],
    );
    assert.doesNotMatch(html, /ambiguous/i);
  });
}

for (const target of ["service", "service/api"]) {
  test(`warns and omits the edge for ambiguous external ${target}`, () => {
    const html = render([
      project("caller", "caller", target),
      project("clone-a", "service", "api"),
      project("clone-b", "service", "api"),
    ]);
    assert.deepEqual(
      edges.filter(([source]) => source === "caller/web"),
      [],
    );
    assert.match(html, new RegExp(`ambiguous.*${target}`, "i"));
  });
}

test("keeps links to a unique external subproject", () => {
  const html = render([
    project("caller", "caller", "service/api"),
    project("clone-a", "service", "api"),
  ]);
  assert.deepEqual(
    edges.filter(([source]) => source === "caller/web"),
    [["caller/web", "clone-a/api"]],
  );
  assert.doesNotMatch(html, /ambiguous/i);
});

test("a missing same-project subproject does not resolve to another clone", () => {
  const caller = project("clone-a", "service", "service/api");
  caller.subprojects.shift();
  render([caller, project("clone-b", "service", "api")]);
  assert.deepEqual(
    edges.filter(([source]) => source === "clone-a/web"),
    [],
  );
});
