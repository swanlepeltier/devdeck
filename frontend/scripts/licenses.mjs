// SPDX-License-Identifier: AGPL-3.0-only
import { readFileSync, writeFileSync } from "node:fs";
import { execFileSync } from "node:child_process";
const lock = JSON.parse(readFileSync("package-lock.json", "utf8"));
const allowed = new Set([
  "MIT",
  "ISC",
  "Apache-2.0",
  "BSD-2-Clause",
  "BSD-3-Clause",
  "0BSD",
  "BlueOak-1.0.0",
  "Unicode-3.0",
  "Zlib",
]);
const packages = new Set();
for (const [key, entry] of Object.entries(lock.packages)) {
  if (!key) continue;
  const name = key.split("node_modules/").at(-1);
  const cssTool =
    /^lightningcss(-[a-z0-9-]+)?$/.test(name) &&
    entry.dev &&
    entry.license === "MPL-2.0";
  if (!allowed.has(entry.license) && !cssTool)
    throw Error(`Unapproved license for ${name}: ${entry.license}`);
  if (
    !entry.inBundle &&
    (!entry.integrity ||
      !entry.resolved?.startsWith("https://registry.npmjs.org/"))
  )
    throw Error(`Unverified source for ${name}`);
  packages.add(`npm ${name} ${entry.version}  ${entry.license}`);
}
console.log(
  `${packages.size} npm dependencies checked (including build and optional targets)`,
);
if (process.argv.includes("--inventory")) {
  const cargo = JSON.parse(
    execFileSync("cargo", ["metadata", "--locked", "--format-version", "1"], {
      cwd: "..",
      maxBuffer: 32e6,
    }),
  );
  for (const p of cargo.packages)
    if (p.source) packages.add(`cargo ${p.name} ${p.version}  ${p.license}`);
  writeFileSync(
    "../THIRD_PARTY_LICENSES",
    "Dependency inventory (including development and platform-specific packages)\nGenerated with npm run check:licenses -- --inventory\n\n" +
      [...packages].sort().join("\n") +
      "\n",
  );
}
