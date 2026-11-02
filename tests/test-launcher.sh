#!/bin/sh
set -eu

repo=$(CDPATH= cd -- "$(dirname -- "$0")/.." && pwd)
tmp=$(mktemp -d)
trap 'rm -rf "$tmp"' EXIT HUP INT TERM

fail() {
	printf 'FAIL: %s\n' "$*" >&2
	exit 1
}

make_cli() {
	path=$1
	cat >"$path" <<'EOF'
#!/bin/sh
printf '%s\n' "$0" >"$WFFP_TEST_CLI"
printf '<%s>\n' "$@" >"$WFFP_TEST_ARGS"
exit "${WFFP_TEST_STATUS:-0}"
EOF
	chmod +x "$path"
}

assert_args() {
	cat >"$tmp/expected" <<'EOF'
<--overlay-method>
<game>
<alpha>
<two words>
<literal* glob>
EOF
	cmp -s "$tmp/expected" "$WFFP_TEST_ARGS" || fail 'argument order or boundaries changed'
}

mkdir -p "$tmp/install/scripts" "$tmp/path" "$tmp/override dir" "$tmp/empty-path"
cp "$repo/scripts/wffp-hud" "$tmp/install/scripts/wffp-hud"
chmod +x "$tmp/install/scripts/wffp-hud"
make_cli "$tmp/install/scripts/wffp-cli" 0
make_cli "$tmp/path/wffp-cli" 0
make_cli "$tmp/override dir/wffp-cli" 0

export WFFP_TEST_CLI="$tmp/which-cli" WFFP_TEST_ARGS="$tmp/args" WFFP_TEST_STATUS=0
PATH="$tmp/path:$PATH" "$tmp/install/scripts/wffp-hud" alpha 'two words' 'literal* glob' || fail 'sibling invocation failed'
[ "$(cat "$WFFP_TEST_CLI")" = "$tmp/install/scripts/wffp-cli" ] || fail 'sibling CLI did not take precedence over PATH'
assert_args

rm "$tmp/install/scripts/wffp-cli"
PATH="$tmp/path:$PATH" "$tmp/install/scripts/wffp-hud" alpha 'two words' 'literal* glob' || fail 'PATH invocation failed'
[ "$(cat "$WFFP_TEST_CLI")" = "$tmp/path/wffp-cli" ] || fail 'PATH CLI was not selected'
assert_args

WFFP_CLI="$tmp/override dir/wffp-cli" PATH="$tmp/path:$PATH" "$tmp/install/scripts/wffp-hud" alpha 'two words' 'literal* glob' || fail 'override invocation failed'
[ "$(cat "$WFFP_TEST_CLI")" = "$tmp/override dir/wffp-cli" ] || fail 'WFFP_CLI override was not selected'
assert_args

WFFP_CLI="$tmp/override dir/wffp-cli" "$tmp/install/scripts/wffp-hud" \
	--game-shortcut portal --overlay-theme=legacy alpha --game-shortcut none '' 'two words' 'literal* glob' \
	|| fail 'HUD options invocation failed'
cat >"$tmp/expected" <<'EOF'
<--overlay-method>
<game>
<--game-shortcut>
<portal>
<--overlay-theme=legacy>
<alpha>
<--game-shortcut>
<none>
<>
<two words>
<literal* glob>
EOF
cmp -s "$tmp/expected" "$WFFP_TEST_ARGS" || fail 'HUD options or game arguments changed'

WFFP_CLI="$tmp/override dir/wffp-cli" "$tmp/install/scripts/wffp-hud" --game-shortcut none -- alpha --help \
	|| fail 'explicit command separator invocation failed'
cat >"$tmp/expected" <<'EOF'
<--overlay-method>
<game>
<--game-shortcut>
<none>
<-->
<alpha>
<--help>
EOF
cmp -s "$tmp/expected" "$WFFP_TEST_ARGS" || fail 'explicit command separator changed'

WFFP_CLI="$tmp/override dir/wffp-cli" "$tmp/install/scripts/wffp-hud" \
	--verbose --log "$tmp/log file/wfpp.log" -- %command% --verbose --log game.log \
	|| fail 'logging options invocation failed'
cat >"$tmp/expected" <<EOF
<--overlay-method>
<game>
<--verbose>
<--log>
<$tmp/log file/wfpp.log>
<-->
<%command%>
<--verbose>
<--log>
<game.log>
EOF
cmp -s "$tmp/expected" "$WFFP_TEST_ARGS" || fail 'logging options or game arguments changed'

WFFP_TEST_STATUS=37
export WFFP_TEST_STATUS
set +e
WFFP_CLI="$tmp/override dir/wffp-cli" "$tmp/install/scripts/wffp-hud" alpha 'two words' 'literal* glob'
status=$?
set -e
[ "$status" -eq 37 ] || fail "CLI exit status was $status, expected 37"

set +e
WFFP_CLI='' PATH="$tmp/empty-path" "$tmp/install/scripts/wffp-hud" alpha >"$tmp/no-cli.out" 2>"$tmp/no-cli.err"
status=$?
set -e
[ "$status" -eq 127 ] || fail "missing CLI status was $status, expected 127"
grep -q 'wffp-cli not found' "$tmp/no-cli.err" || fail 'missing CLI diagnostic absent'

set +e
"$repo/scripts/wffp-hud" >"$tmp/no-command.out" 2>"$tmp/no-command.err"
status=$?
set -e
[ "$status" -eq 2 ] || fail "no-command status was $status, expected 2"
grep -q '^usage:' "$tmp/no-command.err" || fail 'no-command usage absent'

printf '%s\n' 'launcher tests passed'
