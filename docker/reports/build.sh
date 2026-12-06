#!/usr/bin/env bash
# Builds mandrake-reports:latest (or IMAGE) from a minimal tar context of tracked/untracked
# non-ignored files so local target/ directories are never uploaded to the Docker daemon.
# usage: docker/reports/build.sh [extra docker build arguments...]
set -euo pipefail
REPO="$(git -C "$(dirname "$0")" rev-parse --show-toplevel)"
cd "$REPO"
IMAGE=${IMAGE:-mandrake-reports:latest}
REV=$(git rev-parse --short HEAD)$(git diff --quiet HEAD -- Cargo.toml Cargo.lock crates/mandrake-common crates/mandrake-reports docker/reports || echo -dirty)
git ls-files -z -co --exclude-standard -- Cargo.toml Cargo.lock LICENSE-MIT LICENSE-APACHE crates tools docker/reports/Dockerfile docker/reports/reports.toml \
  | tar -c --null -T - \
  | docker build -f docker/reports/Dockerfile -t "$IMAGE" --build-arg "REVISION=$REV" "$@" -
docker image ls "$IMAGE"
