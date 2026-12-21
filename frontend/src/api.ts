// SPDX-License-Identifier: AGPL-3.0-only
import { create } from "zustand";
export type Command = { exec: string; cwd?: string; env_file?: string };
export type Part = {
  id: string;
  name: string;
  path: string;
  commands: Record<string, Command>;
  links: { project: string; label?: string }[];
  stack: string[];
};
export type Project = Part & {
  key: string;
  root: string;
  description?: string;
  manifest?: boolean;
  issue?: string;
  env_files: { id: string; label: string; path: string }[];
  subprojects: Part[];
  tags: string[];
  git: {
    branch: string;
    dirty: boolean;
    sha: string;
    ahead: number;
    behind: number;
  };
};
export type Layout = {
  positions: Record<string, { x: number; y: number }>;
  groups: Record<string, string>;
  edges: { source: string; target: string }[];
};
export type Workspace = {
  roots: string[];
  projects: Project[];
  layout: Layout | null;
  version: string;
};
export const useUI = create<{ error: string; report: (e: unknown) => void }>(
  (set) => ({
    error: "",
    report: (e) => set({ error: e instanceof Error ? e.message : String(e) }),
  }),
);
export const report = useUI.getState().report;
let token = "";
export function unlock(value: string) {
  token = value;
}
export async function api<T = unknown>(
  op: string,
  body: object = {},
): Promise<T> {
  const res = await fetch("/api/" + op, {
    method: "POST",
    cache: "no-store",
    headers: {
      "Content-Type": "application/json",
      Authorization: "Bearer " + token,
    },
    body: JSON.stringify(body),
  });
  if (res.status === 401)
    throw Error(
      "Session expired or invalid. Unlock with the current session token.",
    );
  if (!res.ok)
    throw Error(
      (await res.json().catch(() => ({}))).error ||
        "Request failed: " + res.status,
    );
  return res.json();
}
export function events() {
  return new WebSocket("ws://" + location.host + "/events", [
    "devdeck",
    "auth." + token,
  ]);
}
