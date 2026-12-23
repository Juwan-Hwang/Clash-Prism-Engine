#!/bin/bash
# End-to-end checks for prism-cli (every subcommand, README examples).
# Usage: cargo build -p prism-cli && bash scripts/cli-e2e.sh   (needs python3, curl)
# Prints PASS/FAIL lines; exits non-zero if anything failed.
P=$(realpath "${PRISM_CLI:-target/debug/prism-cli}")
FAILS=0
W=$(mktemp -d); cd $W; mkdir -p prism plugins/demo
pass(){ echo "PASS $1"; }; fail(){ echo "FAIL $1 :: $2"; FAILS=$((FAILS+1)); }
cat > base.yaml <<'Y'
proxies:
  - {name: "US 01", type: ss, server: us1.example.net, port: 443, cipher: aes-128-gcm, password: x}
  - {name: "US 02", type: vmess, server: us2.example.net, port: 443, uuid: 00000000-0000-0000-0000-000000000000}
proxy-groups:
  - {name: Proxy, type: select, proxies: ["US 01", "US 02"]}
rules:
  - MATCH,Proxy
Y
cat > prism/10-a.prism.yaml <<'Y'
rules:
  $prepend:
    - DOMAIN-SUFFIX,company.com,DIRECT
Y
cat > prism/20-b.prism.yaml <<'Y'
rules:
  $append:
    - DOMAIN,tail.example.com,DIRECT
Y
cat > prism/30-off.prism.yaml.disabled <<'Y'
rules:
  $prepend:
    - DOMAIN,disabled.example.com,DIRECT
Y
# apply
cp base.yaml config.yaml; $P apply >/dev/null 2>&1 && [ $(grep -c company config.yaml) = 1 ] && grep -q tail.example.com config.yaml && ! grep -q disabled config.yaml && pass apply || fail apply "$(cat config.yaml)"
# idempotent
$P apply >/dev/null 2>&1; $P apply >/dev/null 2>&1; [ $(grep -c company config.yaml) = 1 ] && [ $(grep -c tail.example config.yaml) = 1 ] && pass apply-idempotent || fail apply-idempotent "$(grep -c company config.yaml)"
# skip-disabled false
cp base.yaml config.yaml; $P apply --skip-disabled false >/dev/null 2>&1 && grep -q disabled config.yaml && pass skip-disabled-false || fail skip-disabled-false ""
# validate blocks dangling refs
cat > prism/40-filter.prism.yaml <<'Y'
proxies:
  $filter: "p.type == 'ss'"
Y
cp base.yaml config.yaml; $P apply --validate >/dev/null 2>&1; rc=$?; [ $rc != 0 ] && cmp -s config.yaml base.yaml && pass validate-blocks || fail validate-blocks "rc=$rc"
rm prism/40-filter.prism.yaml
cp base.yaml config.yaml; $P apply --validate >/dev/null 2>&1 && pass validate-ok || fail validate-ok ""
# json / ndjson output
cp base.yaml config.yaml; $P apply --output json 2>/dev/null | python3 -c 'import json,sys; json.load(sys.stdin)' && pass output-json || fail output-json ""
cp base.yaml config.yaml; $P apply --output ndjson 2>/dev/null | head -1 | python3 -c 'import json,sys; json.loads(sys.stdin.readline())' && pass output-ndjson || fail output-ndjson ""
cp base.yaml config.yaml; $P apply --verbose 2>/dev/null | grep -qi "company" && pass verbose || fail verbose ""
# when enabled:false is always skipped
printf '__when__:\n  enabled: false\nrules:\n  $prepend:\n    - DOMAIN,whenoff.example,DIRECT\n' > prism/35-whenoff.prism.yaml
cp base.yaml config.yaml; $P apply --skip-disabled false >/dev/null 2>&1; ! grep -q whenoff config.yaml && pass when-enabled-false || fail when-enabled-false ""
rm prism/35-whenoff.prism.yaml
# check / parse
$P check prism/10-a.prism.yaml >/dev/null 2>&1 && pass check-ok || fail check-ok ""
printf 'rules:\n  $prepend: 5\n  $bogus: 1\n' > bad.prism.yaml; $P check bad.prism.yaml >/dev/null 2>&1 && fail check-bad "accepted" || pass check-bad
$P parse prism/10-a.prism.yaml 2>/dev/null | grep -qi prepend && pass parse || fail parse ""
# run
cat > s.js <<'J'
const r = config.get("rules"); log.info("rules=" + r.length); utils.rules.prepend("DOMAIN,from-script.example,DIRECT");
J
$P run s.js base.yaml --out out.yaml >/dev/null 2>&1 && grep -q from-script out.yaml && pass run-out || fail run-out "$($P run s.js base.yaml --out out.yaml 2>&1 | tail -3)"
echo 'throw new Error("boom")' > f.js; $P run f.js >/dev/null 2>&1 && fail run-fail-exit "exit 0" || pass run-fail-exit
# plugin
cat > plugins/demo/manifest.json <<'J'
{"id":"demo","name":"Demo","version":"1.0.0","type":"config","permissions":["config:read","config:write"],"hooks":["OnMerged"],"entry":"main.js"}
J
cp s.js plugins/demo/main.js
$P plugin check plugins/demo >/dev/null 2>&1 && pass plugin-check || fail plugin-check "$($P plugin check plugins/demo 2>&1)"
$P plugin list plugins 2>/dev/null | grep -q demo && pass plugin-list || fail plugin-list ""
$P plugin execute demo plugins --config base.yaml --out pout.yaml >/dev/null 2>&1 && grep -q from-script pout.yaml && pass plugin-execute || fail plugin-execute "$($P plugin execute demo plugins --config base.yaml --out pout.yaml 2>&1 | tail -3)"
# plugin without config:write must not change config
mkdir -p plugins/ro; cp s.js plugins/ro/main.js
cat > plugins/ro/manifest.json <<'J'
{"id":"ro","name":"RO","version":"1.0.0","type":"config","permissions":["config:read"],"hooks":["OnMerged"],"entry":"main.js"}
J
$P plugin execute ro plugins --config base.yaml --out rout.yaml >/dev/null 2>&1 && fail plugin-no-write "allowed" || pass plugin-no-write
# min_engine_version
mkdir -p plugins/future; cp s.js plugins/future/main.js
cat > plugins/future/manifest.json <<'J'
{"id":"future","name":"F","version":"1.0.0","type":"config","permissions":["config:read"],"hooks":["OnMerged"],"entry":"main.js","min_engine_version":"99.0.0"}
J
$P plugin check plugins/future >/dev/null 2>&1 && fail plugin-min-engine "accepted" || pass plugin-min-engine
# status
$P status 2>/dev/null | grep -q "Patch 文件: 2" && pass status || fail status "$($P status 2>&1)"
# watch: edits to one file must keep the others
cp base.yaml config.yaml; ( $P watch prism config.yaml --debounce-ms 100 >watch.log 2>&1 & echo $! > watch.pid ); sleep 3
printf 'rules:\n  $prepend:\n    - DOMAIN-SUFFIX,company2.com,DIRECT\n' > prism/10-a.prism.yaml; sleep 3
kill $(cat watch.pid) 2>/dev/null
grep -q company2 config.yaml && grep -q tail.example.com config.yaml && pass watch-keeps-other-files || fail watch-keeps-other-files "$(cat config.yaml | tr '\n' ' ')"
# watch --reload-http: mihomo PUT /configs with Bearer secret
cat > fake_mihomo.py <<'PY'
import http.server, json, sys
class H(http.server.BaseHTTPRequestHandler):
    def do_PUT(self):
        n=int(self.headers.get('Content-Length',0)); body=self.rfile.read(n).decode()
        open('reload.log','a').write(self.path+' '+str(self.headers.get('Authorization'))+' '+body+'\n')
        self.send_response(204); self.end_headers()
    def log_message(self,*a): pass
http.server.HTTPServer(('127.0.0.1',19090),H).serve_forever()
PY
python3 fake_mihomo.py & FM=$!; sleep 1
cp base.yaml config.yaml; ( $P watch prism config.yaml --debounce-ms 100 --reload-http http://127.0.0.1:19090 --reload-secret s3cret >watch2.log 2>&1 & echo $! > watch2.pid ); sleep 3
printf 'rules:\n  $prepend:\n    - DOMAIN-SUFFIX,company3.com,DIRECT\n' > prism/10-a.prism.yaml; sleep 3
kill $(cat watch2.pid) $FM 2>/dev/null
grep -q '/configs' reload.log 2>/dev/null && grep -q 'Bearer s3cret' reload.log && grep -q '"path"' reload.log && pass watch-reload-http || fail watch-reload-http "$(cat reload.log 2>/dev/null; tail -5 watch2.log)"
# serve
printf 'rules:\n  $prepend:\n    - DOMAIN-SUFFIX,company.com,DIRECT\n' > prism/10-a.prism.yaml
cp base.yaml config.yaml; ( $P serve --port 19097 >serve.log 2>&1 & echo $! > serve.pid ); sleep 3
KEY=$(cat prism/.prism-api-key 2>/dev/null)
[ -n "$KEY" ] && pass serve-keyfile || fail serve-keyfile "$(tail -5 serve.log)"
c=$(curl -s -o /dev/null -w '%{http_code}' http://127.0.0.1:19097/api/status); [ "$c" = 401 ] && pass serve-401 || fail serve-401 "$c"
c=$(curl -s -o /dev/null -w '%{http_code}' -H "Authorization: Bearer wrong" http://127.0.0.1:19097/api/status); [ "$c" = 401 ] || [ "$c" = 403 ] && pass serve-badkey || fail serve-badkey "$c"
c=$(curl -s -o /dev/null -w '%{http_code}' -H "Authorization: Bearer $KEY" http://127.0.0.1:19097/api/status); [ "$c" = 200 ] && pass serve-200 || fail serve-200 "$c"
h=$(curl -s -D - -o /dev/null -H "Origin: http://evil.example" -H "Authorization: Bearer $KEY" http://127.0.0.1:19097/api/status | grep -i access-control-allow-origin); [ -z "$h" ] && pass serve-no-cors || fail serve-no-cors "$h"
c=$(curl -s -o /dev/null -w '%{http_code}' -H "Host: evil.example" -H "Authorization: Bearer $KEY" http://127.0.0.1:19097/api/status); [ "$c" = 403 ] || [ "$c" = 400 ] || [ "$c" = 421 ] && pass serve-host-check || fail serve-host-check "$c"
c=$(curl -s -o /dev/null -w '%{http_code}' -X POST -H "Content-Type: application/json" -d '{}' -H "Authorization: Bearer $KEY" http://127.0.0.1:19097/api/apply); [ "$c" = 200 ] && grep -q company config.yaml && pass serve-apply || fail serve-apply "$c $(tail -3 serve.log)"
$P status 2>/dev/null | grep -q "serve: 运行中" && pass status-serve-running || fail status-serve-running ""
kill $(cat serve.pid) 2>/dev/null; sleep 1
# README examples
mkdir -p rd/prism; cp base.yaml rd/config.yaml; cd rd
cat > prism/10-rules.prism.yaml <<'Y'
proxies:
  $filter: "p.type == 'ss'"
rules:
  $prepend:
    - DOMAIN-SUFFIX,company.com,DIRECT
Y
out=$($P apply --config ./config.yaml --prism-dir ./prism --validate 2>&1); rc=$?
[ $rc != 0 ] && echo "$out" | grep -q "US 02" && echo "$out" | grep -q "配置验证未通过" && pass readme-quickstart-validate || fail readme-quickstart-validate "$out"
cat > prism/10-rules.prism.yaml <<'Y'
proxies:
  $filter: "p.type === 'ss' && p.name.includes('US')"
  $remove: "p.name.startsWith('过期') || /试用/.test(p.name)"
  $transform: "({...p, name: '[US] ' + p.name})"
Y
cp ../base.yaml config.yaml; $P apply >/dev/null 2>&1 && grep -q "\[US\] US 01" config.yaml && pass readme-ops || fail readme-ops "$($P apply 2>&1 | tail -3)"
cat > prism/10-rules.prism.yaml <<'Y'
__when__:
  platform: linux
  time: "00:00-23:59"
  enabled: true
__after__: 05-base
__vars__:
  target: DIRECT
rules:
  $prepend:
    - __when__: { platform: windows }
      __rule__: DOMAIN-SUFFIX,corp.example,DIRECT
    - DOMAIN-SUFFIX,always.example,{{target}}
Y
printf 'rules:\n  $prepend:\n    - DOMAIN,base.example,DIRECT\n' > prism/05-base.prism.yaml
cp ../base.yaml config.yaml; $P apply >/dev/null 2>&1 && grep -q "always.example,DIRECT" config.yaml && ! grep -q corp.example config.yaml && [ "$(grep -n 'always.example' config.yaml | cut -d: -f1)" -lt "$(grep -n 'base.example' config.yaml | cut -d: -f1)" ] && pass readme-when-after-vars || fail readme-when-after-vars "$(grep -A6 '^rules' config.yaml | tr '\n' ' ')"
cat > s2.js <<'J'
utils.rules.prepend('DOMAIN-SUFFIX,example.com,DIRECT');
config.set('log-level', 'info');
J
$P run s2.js ../base.yaml --out o2.yaml >/dev/null 2>&1 && grep -q "example.com,DIRECT" o2.yaml && grep -q "log-level: info" o2.yaml && pass readme-script-direct || fail readme-script-direct "$($P run s2.js ../base.yaml --out o2.yaml 2>&1 | tail -3)"
cd ..
echo "workdir $W"
[ "$FAILS" = 0 ] || { echo "$FAILS check(s) failed"; exit 1; }
