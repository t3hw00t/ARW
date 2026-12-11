#!/usr/bin/env bash
# Exercise startup contracts without building ARW or downloading weights.
set -euo pipefail
repo=$(cd -- "$(dirname -- "${BASH_SOURCE[0]}")/../.." && pwd)
tmp=$(mktemp -d)
trap 'rm -rf -- "$tmp"' EXIT

# A sourced helper must preserve both permissive and strict caller settings.
bash -c '
  set +e +u; set +o pipefail
  before=$SHELLOPTS
  ROOT_DIR=caller-owned
  source "$1/scripts/smoke_safe.sh"
  [[ $before == "$SHELLOPTS" && $ROOT_DIR == caller-owned ]] || exit 1
  false
  [[ $RUNTIME_SMOKE_SKIP_BUILD == 1 ]]
' _ "$repo"
bash -euo pipefail -c 'before=$SHELLOPTS; source "$1/scripts/smoke_safe.sh"; [[ $before == "$SHELLOPTS" ]]' _ "$repo"

mkdir -p "$tmp/scripts/lib" "$tmp/target/debug" "$tmp/.venv/bin"
cp "$repo/scripts/lib/env_mode.sh" "$tmp/scripts/lib/"
mkdir "$tmp/scripts/env"
cp "$repo/scripts/env/status.sh" "$tmp/scripts/env/"
touch "$tmp/target/debug/arw-server" "$tmp/.venv/bin/python"
bash "$tmp/scripts/env/status.sh" >/dev/null
[[ -f "$tmp/target/debug/arw-server" && -f "$tmp/.venv/bin/python" && ! -e "$tmp/.arw-env" ]]
echo foreign-mode > "$tmp/target/.arw-mode"
if bash "$tmp/scripts/env/status.sh" >/dev/null 2>&1; then
  echo 'Expected a mismatched platform marker to fail' >&2
  exit 1
fi

# Exercise the suite as a caller, stubbing only its child and model executable.
cp "$repo/scripts/runtime_smoke_suite.sh" "$tmp/scripts/"
mkdir "$tmp/bin"
touch "$tmp/model.gguf"
printf '#!/bin/sh\nexit 0\n' > "$tmp/bin/llama-server"
chmod +x "$tmp/bin/llama-server"
cat > "$tmp/scripts/runtime_llama_smoke.sh" <<'SH'
set -eu
if [[ ${LLAMA_GPU_SIMULATE:-0} == 1 ]]; then exit 9; fi
[[ $LLAMA_SERVER_BIN == "$EXPECTED_LLAMA" ]]
SH
suite_env=(env PATH="$tmp/bin:$PATH" EXPECTED_LLAMA="$tmp/bin/llama-server"
  LLAMA_MODEL_PATH="$tmp/model.gguf" RUNTIME_SMOKE_AUTO_BUILD_LLAMA=0
  RUNTIME_SMOKE_SKIP_STUB=1 RUNTIME_SMOKE_LLAMA_SERVER_BIN="$tmp/missing")
"${suite_env[@]}" RUNTIME_SMOKE_ALLOW_CPU=1 RUNTIME_SMOKE_CPU_POLICY=require bash "$tmp/scripts/runtime_smoke_suite.sh"
# Both the real and simulated stages fail. Auto must report the fallback failure.
if "${suite_env[@]}" EXPECTED_LLAMA=wrong RUNTIME_SMOKE_ALLOW_GPU=1 RUNTIME_SMOKE_GPU_POLICY=auto bash "$tmp/scripts/runtime_smoke_suite.sh"; then
  echo 'Expected the failed simulated fallback to propagate' >&2
  exit 1
fi
