# SPDX-License-Identifier: AGPL-3.0-only
FROM node:24-bookworm-slim AS ui
WORKDIR /src/frontend
COPY frontend/package*.json ./
RUN npm ci --no-audit --no-fund
COPY frontend/ ./
RUN npm run check:licenses && npm run build

FROM rust:1-slim-bookworm AS build
WORKDIR /src
COPY Cargo.* ./
COPY crates/ crates/
COPY --from=ui /src/frontend/dist/ frontend/dist/
RUN cargo build --release --locked -j 2 && cp target/release/devdeck /usr/local/bin/ && rm -rf target

FROM node:24-bookworm-slim
RUN apt-get update && apt-get install -y --no-install-recommends git gh openssh-client ca-certificates python3 && rm -rf /var/lib/apt/lists/*
COPY --from=build /usr/local/bin/devdeck /usr/local/bin/devdeck
COPY NOTICE LICENSE THIRD_PARTY_LICENSES /usr/share/doc/devdeck/
ENV HOME=/state DEVDECK_ROOT=/projects
WORKDIR /projects
USER node
ENTRYPOINT ["devdeck"]
