# Release gate — both Linux binaries of the release, run (doc/test-design.md § 4 "Linux"). Sourced by gate.sh.
#
# Each architecture gets a clean Ubuntu container on this Mac's Docker (x86_64 through Docker's own emulation), where
# linux-run.sh does what a person does: install.sh, then `ling`. Ubuntu 24.04 is what build-linux.yml builds on.
# Nothing is installed on the Mac for it: with no Docker the lane is a GAP that says so. A Docker that was not running is
# started for the lane and stopped after it.

LINUX_ARCHES="x86_64 aarch64"
LINUX_IMAGE="${GATE_LINUX_IMAGE:-ubuntu:24.04}"
LINUX_DOCKER_STARTED=0

linux_docker_up() { # 0 = a Docker answers; LINUX_WHY says why not
  command -v docker >/dev/null || { LINUX_WHY="no Docker on this Mac"; return 1; }
  docker info >/dev/null 2>&1 && return 0
  local i
  LINUX_DOCKER_STARTED=1
  docker desktop start --timeout 150 >"$RUN/docker.log" 2>&1
  for ((i = 0; i < 60; i += 2)); do docker info >/dev/null 2>&1 && return 0; sleep 2; done  # it says started a little early
  LINUX_WHY="Docker is installed and did not start: $(tail -1 "$RUN/docker.log" | cut -c1-120)"
  return 1
}

linux_teardown() {
  local arch
  for arch in $LINUX_ARCHES; do docker rm -f "linggen-gate-linux-$arch-$$" >/dev/null 2>&1; done
  [ "$LINUX_DOCKER_STARTED" = 1 ] && docker desktop stop --timeout 60 >/dev/null 2>&1
  LINUX_DOCKER_STARTED=0
}

# The release's Linux archives beside its Mac one. A mirror that has them (--from) keeps them.
linux_assets() { # good-tree
  local dir="$1/$ENGINE_REPO" arch
  for arch in $LINUX_ARCHES; do
    [ -f "$dir/ling-linux-$arch.tar.gz" ] && continue
    gh release download "$ENGINE_TAG" --repo "$ENGINE_REPO" --dir "$dir" --pattern "ling-linux-$arch.tar.gz" >"$RUN/linux-assets.log" 2>&1 \
      || record FAIL "linux $arch: the release carries the binary" "$(tail -1 "$RUN/linux-assets.log" | cut -c1-160)"
  done
  # bad/ (every sha256 wrong) serves the same archives; derive_tree linked only what was there then.
  for arch in $LINUX_ARCHES; do
    [ ! -f "$dir/ling-linux-$arch.tar.gz" ] || ln -sf "$dir/ling-linux-$arch.tar.gz" "$RUN/mirror/bad/$ENGINE_REPO/"
  done
}

linux_run() { # arch
  local arch="$1" name="linggen-gate-linux-$1-$$" files="$RUN/linux-files" done_file="$RUN/linux-$1.exit" rc got sha_want
  local platform="linux/$([ "$arch" = x86_64 ] && echo amd64 || echo arm64)" tarball="$RUN/mirror/good/$ENGINE_REPO/ling-linux-$arch.tar.gz"
  [ -f "$tarball" ] || return
  docker image inspect "$LINUX_IMAGE" --platform "$platform" >/dev/null 2>&1 || docker pull -q --platform "$platform" "$LINUX_IMAGE" >"$RUN/linux-$arch-pull.log" 2>&1
  got="$(docker run --rm --platform "$platform" "$LINUX_IMAGE" uname -m 2>&1 | tail -1)"
  [ "$got" = "$arch" ] || { record GAP "linux $arch: the binary runs" "this Docker cannot run $platform $LINUX_IMAGE: ${got:0:120}"; return; }
  sha_want="$(tar_member_sha "$tarball" ling)"
  rm -f "$done_file"
  docker run --rm --init --name "$name" --platform "$platform" -v "$files:/gate-files:ro" \
    -e ARCH="$arch" -e LING_VERSION="$LING_VERSION" -e LING_SHA="$sha_want" -e GATE_SOURCE="$SOURCE" \
    -e MIRROR="http://host.docker.internal:$MIRROR_PORT" -e LINGGEN_NO_TELEMETRY=1 -e LING_MEM_NO_TELEMETRY=1 \
    "$LINUX_IMAGE" bash -c 'mkdir -p ~/gate && cp /gate-files/* ~/gate/ && cd ~/gate && bash ./linux-run.sh' 2>&1 \
    | tee "$RUN/linux-$arch.log" | record_results "$done_file"
  rc="$(cat "$done_file" 2>/dev/null)"
  if [ "$rc" = 0 ]; then record PASS "linux $arch: linux-run.sh ran to the end" "exit 0"
  else record FAIL "linux $arch: linux-run.sh ran to the end" "$([ -n "$rc" ] && echo "exited $rc" || echo "no exit line") — checks after the last row never ran (see $RUN/linux-$arch.log)"; fi
}

linux_lane() {
  local arch
  PHASE=linux
  say "Linux — install.sh and the engine on $LINUX_IMAGE, both architectures"
  CLEANUP_HOOKS+=(linux_teardown)
  if [ "$SOURCE" = local ]; then
    record GAP "linux: both binaries run" "--local builds no Linux binary (build-linux.yml does, for a draft)"; return
  fi
  if ! linux_docker_up; then record GAP "linux: both binaries run" "$LINUX_WHY — x86_64 and aarch64 are built and never run"; return; fi
  mkdir -p "$RUN/linux-files"
  cp "$GATE_SRC/linux-run.sh" "$GATE_SRC/vm/common.sh" "$GATE_SRC/vm/telemetry.sh" "$RUN/linux-files/"
  linux_assets "$RUN/mirror/good"
  for arch in $LINUX_ARCHES; do linux_run "$arch"; done
  linux_teardown
}
