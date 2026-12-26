#!/usr/bin/env bash
set -euo pipefail

script_dir="$(cd -- "$(dirname -- "${BASH_SOURCE[0]}")" && pwd)"
repo_root="$(cd -- "$script_dir/../.." && pwd)"
build_dir="${RODENT_SPIKE_BUILD_DIR:-$repo_root/.tmp/rodent-wasm-spike-build}"
evidence_dir="$build_dir/evidence"
chrome_bin="${CHROME_BIN:-}"
port="${RODENT_SPIKE_PORT:-8765}"
server_log="$evidence_dir/http-server.log"
browser_log="$evidence_dir/browser-stderr.log"
dom_output="$evidence_dir/worker-test-dom.html"

if [[ -z "$chrome_bin" || ! -x "$chrome_bin" ]]; then
  printf '%s\n' 'Set CHROME_BIN to an executable headless Chrome binary (the CI workflow provisions it).' >&2
  exit 1
fi
for asset in rodent.js rodent.wasm rodent.data harness/index.html harness/engine-worker.js; do
  if [[ ! -s "$build_dir/$asset" ]]; then
    printf 'Missing build output: %s\n' "$build_dir/$asset" >&2
    exit 1
  fi
done
mkdir -p "$evidence_dir"

python3 -m http.server "$port" --bind 127.0.0.1 --directory "$build_dir" >"$server_log" 2>&1 &
server_pid=$!
cleanup() {
  kill "$server_pid" 2>/dev/null || true
  wait "$server_pid" 2>/dev/null || true
}
trap cleanup EXIT

python3 - "$port" <<'PY'
import sys
import time
import urllib.error
import urllib.request

url = f"http://127.0.0.1:{sys.argv[1]}/harness/index.html"
for _ in range(50):
    try:
        with urllib.request.urlopen(url, timeout=1) as response:
            if response.status == 200:
                break
    except (OSError, urllib.error.URLError):
        time.sleep(0.1)
else:
    raise SystemExit("Local harness server did not become ready.")
PY

"$chrome_bin" \
  --headless=new \
  --no-sandbox \
  --disable-gpu \
  --disable-dev-shm-usage \
  --virtual-time-budget=90000 \
  --dump-dom "http://127.0.0.1:$port/harness/index.html" \
  >"$dom_output" 2>"$browser_log"

python3 - "$dom_output" "$evidence_dir/worker-test-summary.txt" <<'PY'
import re
import sys

dom = open(sys.argv[1], encoding="utf-8").read()
status = re.search(r'<html\b[^>]*\bdata-status="([^"]+)"', dom)
if status is None or status.group(1) != "passed":
    text = re.sub(r"<[^>]+>", " ", dom)
    text = re.sub(r"\s+", " ", text).strip()
    raise SystemExit(f"Browser harness did not pass (status={status.group(1) if status else 'missing'}): {text}")

results = re.search(r'<pre id="results">([\s\S]*?)</pre>', dom)
summary = results.group(1) if results else "Harness passed but emitted no test evidence."
summary = summary.replace("&amp;", "&").replace("&lt;", "<").replace("&gt;", ">")
open(sys.argv[2], "w", encoding="utf-8").write(summary + "\n")
print(summary)
PY
