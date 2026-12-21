// SPDX-License-Identifier: AGPL-3.0-only
import {
  useState,
  useEffect,
  useRef,
  useCallback,
  useLayoutEffect,
} from "react";
import { Eye, EyeOff, Pencil, Plus, Check, X } from "lucide-react";
import { api, report, type Project } from "./api";
type Meta = {
  keys: string[];
  ignored: boolean;
  tracked: boolean;
  readonly: boolean;
};
function Editor({ project, file }: { project: string; file: string }) {
  const [data, show] = useState<Meta>(),
    [edit, choose] = useState<string>(),
    [visible, revealed] = useState<{ name: string; value: string }>(),
    [revision, refresh] = useState(0),
    [error, fail] = useState("");
  const serial = useRef(0);
  const mask = useCallback(() => {
    serial.current++;
    revealed(undefined);
  }, []);
  useLayoutEffect(() => {
    // Invalidate pending reveals even when no value is visible yet.
    window.addEventListener("blur", mask);
    document.addEventListener("visibilitychange", mask);
    return () => {
      serial.current++;
      window.removeEventListener("blur", mask);
      document.removeEventListener("visibilitychange", mask);
    };
  }, [mask]);
  useEffect(() => {
    let cancel = false;
    api<Meta>("keys", { key: project, env: file })
      .then((r) => {
        if (!cancel) show(r);
      })
      .catch((e) => {
        if (!cancel) fail(String(e));
      });
    return () => {
      cancel = true;
      serial.current++;
    };
  }, [project, file, revision]);
  useEffect(() => {
    if (!visible) return;
    const timer = setTimeout(mask, 15000);
    return () => clearTimeout(timer);
  }, [mask, visible]);
  async function reveal(name: string) {
    mask();
    if (visible?.name === name) return;
    const seq = serial.current;
    try {
      const result = await api<{ value: string }>("reveal", {
        key: project,
        env: file,
        variable: name,
      });
      if (serial.current === seq && !document.hidden && document.hasFocus())
        revealed({ name, value: result.value });
    } catch (e) {
      report(e);
    }
  }
  if (!data) return <p>{error || "Checking file…"}</p>;
  const safe = data.ignored && !data.tracked,
    canEdit = safe && !data.readonly;
  return (
    <>
      {!safe && (
        <p className="amber">
          {data.tracked ? "File is tracked by Git." : "File is not ignored."}{" "}
          Untrack it and add it to .gitignore to enable edits.
        </p>
      )}
      {data.readonly && <p>Read-only mode</p>}
      {data.keys.map((name) => (
        <div className="row" key={name}>
          <code>{name}</code>
          <span className="secret">
            {visible?.name === name ? visible.value : "••••••"}
          </span>
          <button
            className="push"
            aria-label={"Reveal " + name}
            onClick={() => reveal(name)}
          >
            {visible?.name === name ? <EyeOff /> : <Eye />}
          </button>
          {canEdit && (
            <button
              aria-label={"Edit " + name}
              onClick={() => {
                mask();
                choose(name);
              }}
            >
              <Pencil />
            </button>
          )}
        </div>
      ))}
      {canEdit &&
        (edit === undefined ? (
          <button
            onClick={() => {
              mask();
              choose("");
            }}
          >
            <Plus />
            Add variable
          </button>
        ) : (
          <form
            className="mt-3"
            autoComplete="off"
            key={edit}
            onSubmit={async (e) => {
              e.preventDefault();
              const form = e.currentTarget,
                fields = new FormData(form);
              const variable = fields.get("variable"),
                value = fields.get("value");
              form.reset();
              mask();
              choose(undefined);
              try {
                await api("set", { key: project, env: file, variable, value });
                refresh((n) => n + 1);
              } catch (e) {
                report(e);
              }
            }}
          >
            <input
              name="variable"
              placeholder="KEY"
              pattern="[A-Za-z_][A-Za-z_0-9]*"
              readOnly={!!edit}
              defaultValue={edit}
              required
            />
            <input
              type="password"
              placeholder="New value"
              name="value"
              autoComplete="new-password"
            />
            <div className="line">
              <button>
                <Check />
                Save
              </button>
              <button type="button" onClick={() => choose(undefined)}>
                <X />
                Cancel
              </button>
            </div>
          </form>
        ))}
    </>
  );
}
export function Environment({ p }: { p: Project }) {
  const [id, set] = useState(p.env_files[0]?.id),
    [open, toggle] = useState(false);
  if (!p.env_files.length) return null;
  return (
    <details onToggle={(e) => toggle(e.currentTarget.open)}>
      <summary>Environment</summary>
      <select
        className="w-full"
        aria-label="Environment file"
        onChange={(e) => set(e.target.value)}
        value={id}
      >
        {p.env_files.map((f) => (
          <option key={f.id} value={f.id}>
            {f.label} · {f.path}
          </option>
        ))}
      </select>
      {open && id && <Editor file={id} project={p.key} key={id} />}
    </details>
  );
}
