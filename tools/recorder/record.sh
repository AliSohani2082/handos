#!/usr/bin/env bash
# Films your hands with the camera of this computer and keeps the films on a server.
#
#   record.sh [user@]server [folder of handOs in your home folder there, normally handos]
#
# It needs ssh and a browser here, and Python on the server. The page comes through the
# SSH connection, so nobody else can reach it. PORT=1234 uses another port than 8765.
set -euo pipefail

if [[ $# -lt 1 || $1 == -* ]]; then
	sed -n '2,/^set/{/^#/s/^# \{0,1\}//p}' "$0"
	exit 2
fi
server=$1
# The shell has already made this computer's home folder of a ~.
folder=${2:-handos}
folder=${folder#"$HOME"/}
port=${PORT:-8765}
opener=$(command -v xdg-open || command -v open || true)
if (: <"/dev/tcp/127.0.0.1/$port") 2>/dev/null; then
	echo "Port $port is taken on this computer. End the other recorder, or put PORT=$((port + 1)) in front of the command." >&2
	exit 1
fi

# A connection that broke ends after 15 seconds instead of hours.
ssh -t -o ExitOnForwardFailure=yes -o ServerAliveInterval=5 -o ServerAliveCountMax=3 \
	-L "127.0.0.1:$port:127.0.0.1:$port" "$server" \
	"exec python3 $(printf %q "$folder")/tools/recorder/record.py --no-browser --port $port" |
	{
		shown=
		while IFS= read -r line; do
			printf '%s\n' "$line"
			if [[ ! $shown && $line =~ http://localhost:[^[:space:]]+ ]]; then
				shown=yes
				if [[ $opener ]]; then
					"$opener" "${BASH_REMATCH[0]}" </dev/null >/dev/null 2>&1 &
				fi
			fi
		done
		[[ $shown ]] # or it never began, and ssh has said why
	} || {
	status=$?
	if ((status == 255)); then
		echo "The connection broke. Start this again to go on: a take that was not sent is still on the page." >&2
	fi
	exit "$status"
}
