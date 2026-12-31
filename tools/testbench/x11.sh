#!/usr/bin/env bash
# Runs the tests of the X11 backend with a real X server, first bare and then with XFCE's window
# manager. The container has both: docker build -t handos-testbench tools/testbench
set -euo pipefail
cd "$(dirname "$0")/../.."

program=$(cargo test --workspace --test xfwm --no-run --message-format json-render-diagnostics |
	python3 -c 'import json, sys
for line in sys.stdin:
    if path := json.loads(line).get("executable"):
        print(path)' | tail -n 1)

docker run --rm --init --network none -v "$program:/xfwm:ro" handos-testbench \
	dbus-run-session -- bash -euc '
	export DISPLAY=:9
	Xvfb $DISPLAY -screen 0 1280x720x24 -nolisten tcp -noreset &
	until xdpyinfo >/dev/null 2>&1; do sleep 0.1; done

	bare=(fallback_bounding_shape an_overlay_started_before_xfwm4)
	/xfwm --ignored --test-threads 1 "${bare[@]}"

	xfwm4 --compositor=on --vblank=off 2>/dev/null &
	until xprop -root _NET_SUPPORTING_WM_CHECK | grep -q "window id"; do sleep 0.1; done
	/xfwm --ignored --test-threads 1 "${bare[@]/#/--skip=}"
'
