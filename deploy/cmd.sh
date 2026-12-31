#!/bin/sh
# cmd.sh <id> [target] <js> — send a cmd-channel command to the running DS
# (target: canvas|tabs|home|all, default canvas) and print the RESULT line.
ID="$1"; TGT="${2:-canvas}"; JS="$3"
[ -n "$JS" ] || { echo "usage: cmd.sh <id> [target] <js>" >&2; exit 2; }
python3 - "$ID" "$TGT" "$JS" <<'EOF' > /tmp/c.json
import json, sys
print(json.dumps({"id": sys.argv[1], "target": sys.argv[2], "js": sys.argv[3]}))
EOF
scp -O -q /tmp/c.json macbook:~/.cricut-design-space/cricut-deploy-cmd.json || exit 1
sleep 4
ssh macbook "grep \"CMD $ID RESULT\\|FAIL CMD $ID\" ~/.cricut-design-space/Logs/cricut-deploy.log | tail -1"