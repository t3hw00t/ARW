#!/usr/bin/env bash
# Run a local smoke on Linux/WSL and read its results from a later shell.
set -euo pipefail

repo=$(cd -- "$(dirname -- "${BASH_SOURCE[0]}")/.." && pwd)
runs=${ARW_SMOKE_JOB_DIR:-"$HOME/arw-test-runs"}
usage() {
  echo 'Usage: bash scripts/runtime_smoke_job.sh start [stub|cpu|gpu] | status [run-directory]' >&2
  exit 2
}

case "${1:-}" in
  start)
    (( $# <= 2 )) || usage
    mode=${2:-stub}
    case "$mode" in
      stub) ;;
      cpu|gpu)
        [[ -x ${LLAMA_SERVER_BIN:-} && -f ${LLAMA_MODEL_PATH:-} ]] || {
          echo 'Set LLAMA_SERVER_BIN and LLAMA_MODEL_PATH to existing local files.' >&2
          exit 2
        }
        LLAMA_SERVER_BIN=$(realpath -- "$LLAMA_SERVER_BIN")
        LLAMA_MODEL_PATH=$(realpath -- "$LLAMA_MODEL_PATH")
        export LLAMA_SERVER_BIN LLAMA_MODEL_PATH
        ;;
      *) usage ;;
    esac
    command -v setsid >/dev/null || { echo 'This launcher needs util-linux setsid.' >&2; exit 1; }
    if [[ -n ${ARW_SERVER_BIN:-} ]]; then
      ARW_SERVER_BIN=$(realpath -m -- "$ARW_SERVER_BIN")
      export ARW_SERVER_BIN
    fi
    source "$repo/scripts/smoke_safe.sh"
    umask 077
    mkdir -p -- "$runs"
    run=$(mktemp -d -- "$runs/run-$(date -u +%Y%m%dT%H%M%S%N)-XXXXXXXX")
    # Use absolute paths before changing directories in the child.
    run=$(cd -- "$run" && pwd)
    export MODE="$mode" RUNTIME_SMOKE_KEEP_TMP=1 RUNTIME_SMOKE_SKIP_BUILD=1
    export ARW_LLMLINGUA_AUTO_INSTALL=0 LLAMA_ALLOW_DOWNLOADS=0
    export RUNTIME_SMOKE_REQUIRE_LOOPBACK=1 RUNTIME_SMOKE_DRY_RUN=0 ARW_SMOKE_USE_SYNTHETIC=0
    if [[ "$mode" == gpu ]]; then export LLAMA_GPU_REQUIRE_REAL=1 LLAMA_GPU_SIMULATE=0; fi
    if [[ "$mode" == cpu ]]; then export LLAMA_FORCE_CPU_LAYERS=1; fi
    setsid -f bash -c '
      cd -- "$1" && bash scripts/runtime_llama_smoke.sh
      rc=$?
      printf "%s\n" "$rc" > "$2/exit-code.tmp" && mv -- "$2/exit-code.tmp" "$2/exit-code"
    ' _ "$repo" "$run" </dev/null >"$run/run.log" 2>&1
    printf '%s\n' "$run"
    ;;
  status)
    (( $# <= 2 )) || usage
    if [[ $# == 2 ]]; then
      run=$2
    else
      export LC_ALL=C
      shopt -s nullglob
      jobs=("$runs"/run-[0-9]*)
      (( ${#jobs[@]} )) || { echo 'No recorded smoke jobs.' >&2; exit 1; }
      run=${jobs[-1]}
    fi
    echo "$run"
    tail -n 30 -- "$run/run.log"
    if [[ -f "$run/exit-code" ]]; then
      rc=$(<"$run/exit-code")
      echo "Test exit code: $rc"
      exit "$rc"
    fi
    echo 'No final exit code recorded. The test may still be running or may have been interrupted.'
    exit 3
    ;;
  *) usage ;;
esac
