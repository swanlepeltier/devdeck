# DevDeck

A local Git workspace for developers supervising coding agents. The UI is embedded in a Linux executable. No hosted account, telemetry or application-managed GitHub token.

Copyright (c) 2026 Swan LE PELTIER

## Start with Docker Compose (Linux)

```sh
mkdir -p projects .devdeck-data
export DEVDECK_UID=$(id -u) DEVDECK_GID=$(id -g)
export DEVDECK_PROJECTS="$PWD/projects"  # or a dedicated folder containing your clones
# Do not mount your entire home directory.
docker compose up -d --build
docker compose exec devdeck devdeck token
```

Open `http://127.0.0.1:7340`, paste the session token into the unlock form and use `/projects` as the root. Never paste it into chat. The session rotates on restart. Compose uses Linux host networking so the application can bind **only** loopback. No inbound Docker port mapping. The configuration lives in `.devdeck-data`; the projects mount is writable. To stop, use `docker compose down`. On SELinux systems use dedicated directories with an appropriate container label, not a relabel of your home. See [security](SECURITY.md) before running code.

## Build and run natively

Use Linux, Git, a current stable Rust toolchain (1.100 or later), a C linker, Node 24 and npm. Only the build needs Node and Rust unless a project uses them. From a clone:

```sh
(cd frontend && npm ci && npm run build)
cargo build --release --locked
./target/release/devdeck
# In another terminal on the same machine:
./target/release/devdeck token
```

Set `DEVDECK_PORT` (default 7340), `DEVDECK_HOME` (default `~/.config/devdeck`), or `DEVDECK_ROOT` (initial root) before launch. Use absolute paths. `workspace.json` holds roots and layout. Drag a handle onto another project to connect them, double click a manual edge to remove it. Use Ctrl+K to switch projects. The scanner skips hidden directories, dependencies and build outputs, stopping at a Git root or depth six.

## Agents on a VPS

Run DevDeck where the checkouts live. Use your regular SSH account over Tailscale. On the client, replace `user@vps` with your SSH target:

```sh
ssh -N -o ExitOnForwardFailure=yes -L 127.0.0.1:7340:127.0.0.1:7340 user@vps
```

Use the same local address as above, not the VPS IP or `localhost`. Match both ports to the configured port. Forward preview ports separately (for example `-L 127.0.0.1:5173:127.0.0.1:5173`). Never expose the dashboard via a public reverse proxy. For existing worktrees with absolute paths and language runtimes installed on the host, prefer the native binary.

## Verification

```sh
(cd frontend && npm run check:licenses -- --inventory && npm run build)
cargo fmt --all --check
cargo clippy --locked --workspace --all-targets -- -D warnings
cargo test --workspace --locked
cargo deny check
```

The npm lockfile includes optional binaries. MPL-2.0 is restricted to Lightning CSS build tooling. The dependency inventory includes build and target-specific packages, with their own licenses. Issues welcome, no outside code contributions at present. See [CONTRIBUTING](CONTRIBUTING.md) and [TRADEMARK](TRADEMARK.md).

## Network use and license

GNU AGPL-3.0-only. You can use this software locally for free. If you modify DevDeck and let people interact with that version over a network, you must prominently offer those users the corresponding source of your modified version under the AGPL, free of charge. Update the About link accordingly. See [LICENSE](LICENSE), especially section 13.
## Project manifests

Create a `.devdeck.yml` at the repository root or click **Generate manifest**. See [simple](examples/simple/.devdeck.yml), [monorepo](examples/monorepo/.devdeck.yml) and [JSON Schema](schemas/devdeck.schema.json). Example:

```yaml
version: 1
id: storefront
name: Storefront
description: Customer application
tags: [web]
stack: [React]
links:
  - project: catalog
    type: depends_on
env_files:
  - id: local
    path: .env.local
    label: Development
commands:
  run:
    exec: npm run dev
    cwd: .
    env_file: local
  test:
    exec: npm test
```

Use stable unique IDs in links. Each subproject has a `path` relative to the repository, a local `id`, and its own commands. A command's `cwd` is relative to the project or subproject; environment IDs always refer to root declarations. `stack` names supplement automatic detection; do not write versions there. The scanner reads dependency metadata without installing dependencies. A requirement is not evidence of an installed version. Click a node, select the environment and launch `run` or another command. There is no launch on scan. A repository must have a commit before running.

The environment editor reads values literally, without shell interpolation. Do not source edited files as shell scripts. An absent declared file can be created by adding the first key if its directory exists and Git already ignores the file.

## Review workflow

GitHub.com discovery is capped at 1,000 repositories and 100 open PRs per project. Bots and branches starting with `codex/`, `claude/`, `copilot/`, `agent/` or `hermes/` receive the agent marker. Override the comma-separated list with `DEVDECK_AGENT_PREFIXES`. The file viewer hides diff sections whose filenames contain `.env`. Do not put secrets in any tracked file.

- Local branches work without GitHub. Set `DEVDECK_OFFLINE=1` to disable GitHub operations. It is not a network sandbox for child processes.
- For GitHub, authenticate **on the host running DevDeck** with `gh auth login`, or `docker compose exec devdeck gh auth login` in Compose. Use HTTPS inside the container. The CLI owns its own credentials, including any saved under `/state`. Protect the state directory. Do not place credentials in the manifest or Compose file.
- Use Pull requests to filter agents, reviews or CI. Agent labels are heuristics, not authenticated identities. Refresh before merging. The merge is tied to the reviewed head SHA. Close and merge affect the real remote.
- **Test locally** creates a detached checkout and proposes its `run` command after review. It never auto-installs packages, shares the main checkout's environment, or treats a launch as proof of passing tests. Use Worktrees to clean up after stopping processes. Install dependencies separately in the checkout as needed. Processes supports multiple PTYs, output, stop and restart for launches from the current session. Local port links assume a local browser or a matching SSH forward.
- The image includes Git, gh, Node, npm and Python. Extend it for other toolchains or use the native executable. Never use host networking for untrusted project code. See [SECURITY.md](SECURITY.md).
