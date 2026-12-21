<!-- SPDX-License-Identifier: AGPL-3.0-only -->
# Example manifests

- `simple/.devdeck.yml` describes one project and one command.
- `monorepo/.devdeck.yml` describes two subprojects, a project link and an environment file reference. The web command runs from `apps/web`; the API command runs from `apps/api/src`. The optional local `.env.local` belongs at the repository root and is not included.

The schema in `../schemas/devdeck.schema.json` describes the YAML input. Use technology names without versions in `stack`; inspection adds versions from repository metadata when it can. Detection prefers supported lockfiles for dependencies and may fall back to a manifest's declared version or lower bound. It does not run tools, inspect installed packages or read dotenv contents. Without a manifest, environment discovery lists filenames in the root directory only and leaves commands and subprojects empty.

Paths use `/` separators and may not contain `.` or `..` components; a command's `cwd` can be `.` to refer to its own project directory. The schema checks structure and path spelling. DevDeck also checks filesystem paths, duplicate IDs and paths, and root `env_file` references.
