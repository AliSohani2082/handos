"""A provider that gives the answers of a scene, one after the other and the last one again and again.

    answers.py SCENE-FILE NAME"""

import json
import sys
from pathlib import Path


def main():
    file, provider = sys.argv[1:]
    answers = {
        method.removeprefix(f"{provider}."): list(replies)
        for method, replies in json.loads(Path(file).read_text()).get("answers", {}).items()
        if method.startswith(f"{provider}.")
    }
    for line in sys.stdin:
        request = json.loads(line)
        method = request.get("method")
        if method == "shutdown":
            return
        if "id" not in request:
            continue
        reply = {"jsonrpc": "2.0", "id": request["id"]}
        if method == "initialize":
            reply["result"] = {"name": provider, "methods": sorted(answers)}
        elif replies := answers.get(method):
            reply["result"] = replies.pop(0) if len(replies) > 1 else replies[0]
        else:
            reply["error"] = {"code": -32601, "message": f"nobody prepared an answer for {method}"}
        print(json.dumps(reply), flush=True)


main()
