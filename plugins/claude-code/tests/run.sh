#!/bin/sh
# Tests of the tiramemsu Claude Code plugin: every script on throwaway git
# repositories, with sample hook JSON, and the real tiramemsu-mcp and tm
# binaries driven through the launcher.
#
#   plugins/claude-code/tests/run.sh            # binaries from target/debug
#   TM_MCP=/path/tiramemsu-mcp TM_CLI=/path/tm plugins/claude-code/tests/run.sh
#
# Needs sh, git and jq. `claude plugin validate` runs when claude is installed.
set -u

PLUGIN=$(cd "$(dirname "$0")/.." && pwd -P)
ROOT=$(cd "$PLUGIN/../.." && pwd -P)
S=$PLUGIN/scripts
TM_MCP=${TM_MCP:-$ROOT/target/debug/tiramemsu-mcp}
TM_CLI=${TM_CLI:-$ROOT/target/debug/tm}
P=mcp__plugin_tiramemsu_memory__

for need in git jq; do
    command -v $need >/dev/null 2>&1 || { echo "run.sh needs $need" >&2; exit 2; }
done
[ -x "$TM_MCP" ] || { echo "no tiramemsu-mcp at $TM_MCP: cargo build -p tiramemsu-mcp -p tiramemsu-cli" >&2; exit 2; }

# a clean environment: no options or project of the session running the tests
for v in $(env | sed -n 's/^\(CLAUDE_PLUGIN_OPTION_[A-Z_]*\)=.*/\1/p'); do unset "$v"; done
unset CLAUDE_PROJECT_DIR CLAUDE_PLUGIN_ROOT CLAUDE_PLUGIN_DATA
TMP=$(mktemp -d "${TMPDIR:-/tmp}/tm-plugin.XXXXXX")
TMP=$(cd "$TMP" && pwd -P)
trap 'rm -rf "$TMP"' EXIT
export HOME="$TMP/home" GIT_CONFIG_NOSYSTEM=1
export GIT_AUTHOR_NAME=t GIT_AUTHOR_EMAIL=t@example.com GIT_COMMITTER_NAME=t GIT_COMMITTER_EMAIL=t@example.com
mkdir -p "$HOME"

passed=0
failed=0
skipped=0
fail() {
    echo "    $*" >&2
    exit 1
}
run() {
    if (set -e; "$1"); then
        passed=$((passed + 1))
        echo "ok   $1"
    else
        failed=$((failed + 1))
        echo "FAIL $1"
    fi
}
skip() {
    skipped=$((skipped + 1))
    echo "skip $1: $2"
}

# --- fixtures ---------------------------------------------------------------

# A repository on main with one commit; prints its path.
repo() {
    d=$(mktemp -d "$TMP/repo.XXXXXX")
    git -C "$d" init -q -b main
    git -C "$d" commit -q --allow-empty -m init
    printf '%s\n' "$d"
}

commit() {
    git -C "$1" commit -q --allow-empty -m "${2:-work}"
}

# Runs the launcher for project $1 with JSON-RPC lines from stdin, after the
# handshake; prints the responses (the initialize answer left out). Extra
# arguments are VAR=value options.
mcp() {
    dir=$1
    shift
    { printf '%s\n' '{"jsonrpc":"2.0","id":0,"method":"initialize","params":{"protocolVersion":"2025-06-18","capabilities":{},"clientInfo":{"name":"t","version":"0"}}}' \
        '{"jsonrpc":"2.0","method":"notifications/initialized"}'
      cat; } |
        env CLAUDE_PROJECT_DIR="$dir" CLAUDE_PLUGIN_OPTION_BINARY="$TM_MCP" CLAUDE_PLUGIN_OPTION_TEXT_INDEX=false "$@" "$S/launch" |
        jq -c 'select(.id != 0 and .id != null)'
}

# One tools/call line: call <id> <tool> <arguments JSON>.
call() {
    printf '{"jsonrpc":"2.0","id":%s,"method":"tools/call","params":{"name":"%s","arguments":%s}}\n' "$1" "$2" "$3"
}

# Response <id> of the responses in $2. (jq 1.6's -e looks only at the last
# input, so select the response before testing it.)
response() {
    printf '%s\n' "$2" | jq -c --argjson id "$1" 'select(.id == $id)'
}

# The structured result of response <id> in the responses on stdin.
result() {
    jq -c --argjson id "$1" 'select(.id == $id) | .result.structuredContent'
}

ASSERT_BOB='{"s":{"iri":"urn:tiramemsu:v:alice"},"p":{"iri":"urn:tiramemsu:v:knows"},"o":"bob"}'
COUNT='{"language":"sparql","text":"SELECT (COUNT(*) AS ?n) WHERE { v:alice v:knows ?o }","provenance":false}'

# The count of alice's knows statements in the memory of project $1 (or in
# fork $2): the n of the query above.
count() {
    args=$COUNT
    [ -n "${2:-}" ] && args=$(printf '%s' "$COUNT" | jq -c --arg b "$2" '. + {branch: $b}')
    call 1 query "$args" | mcp "$1" | result 1 | jq -r '.result.rows[0].n'
}

# Hook input for tool <short name> with <input JSON> in directory <cwd>.
hook_in() {
    jq -nc --arg t "$P$1" --argjson i "$2" --arg c "$3" '{hook_event_name: "PreToolUse", tool_name: $t, tool_input: $i, cwd: $c}'
}

route() {
    hook_in "$1" "$2" "$3" | "$S/route"
}

# Feeds a PostToolUse event with the server's response to record-fork, the way
# Claude Code reports an MCP result (content blocks with JSON text).
record() {
    jq -nc --arg t "$P$1" --argjson i "$2" --arg c "$3" --arg r "$4" \
        '{hook_event_name: "PostToolUse", tool_name: $t, tool_input: $i, cwd: $c, tool_response: [{type: "text", text: $r}]}' |
        "$S/record-fork"
}

# Makes the fork of the branch checked out in $1 through the server, and
# reports it to record-fork; prints the fork's label.
fork_here() {
    label=$("$S/label" "$(git -C "$1" symbolic-ref --short HEAD)")
    out=$(call 1 fork "{\"label\":\"$label\"}" | mcp "$1" | result 1)
    record fork "{\"label\":\"$label\"}" "$1" "$out"
    printf '%s\n' "$label"
}

# The session-start context for project $1.
context() {
    printf '{"hook_event_name":"SessionStart","source":"startup","cwd":"%s"}' "$1" |
        env CLAUDE_PROJECT_DIR="$1" CLAUDE_PLUGIN_OPTION_BINARY="$TM_MCP" "$S/session-start" |
        jq -r '.hookSpecificOutput.additionalContext'
}

workspace_version() {
    sed -n '/^\[workspace.package\]/,/^\[/s/^version = "\(.*\)"/\1/p' "$ROOT/Cargo.toml"
}

# --- Plugin bundles the memory server -----------------------------------------

# @tg: verifies:: [[openspec:claude-code-plugin#Plugin bundles the memory server#Manifest validates]] {level: integration}
manifest_validates() {
    out=$(claude plugin validate "$PLUGIN" --strict 2>&1) || fail "$out"
    printf '%s' "$out" | grep -q 'Validation passed' || fail "$out"
    out=$(claude plugin validate "$ROOT" --strict 2>&1) || fail "$out"
    printf '%s' "$out" | grep -q 'Validation passed' || fail "$out"
    jq -e '.mcpServers | keys == ["memory"]' "$PLUGIN/.mcp.json" >/dev/null || fail "not exactly one server, memory"
}

# installs from the repository marketplace into a throwaway Claude Code config,
# and the plugin's memory server connects in a throwaway git project
# @tg: verifies:: [[openspec:claude-code-plugin#Plugin bundles the memory server#Install from the repository marketplace]] {level: integration}
install_from_the_repository_marketplace() {
    cc="$TMP/cc"
    mkdir -p "$cc/.claude"
    d=$(repo)
    export HOME="$cc" CLAUDE_CONFIG_DIR="$cc/.claude"
    claude plugin marketplace add "$ROOT" >/dev/null 2>&1 || fail "marketplace add failed"
    claude plugin install tiramemsu@tiramemsu >/dev/null 2>&1 || fail "install failed"
    details=$(claude plugin details tiramemsu 2>&1)
    printf '%s' "$details" | grep -q 'MCP servers (1)  memory' || fail "no memory server: $details"
    printf '%s' "$details" | grep -q 'Skills (4)' || fail "skills missing: $details"
    # trust the throwaway project in the throwaway config, then check the server
    printf '%s' '{}' | jq --arg p "$d" '.projects[$p].hasTrustDialogAccepted = true' >"$CLAUDE_CONFIG_DIR/.claude.json"
    bin=$(dirname "$TM_MCP")
    health=$(cd "$d" && PATH="$bin:$PATH" claude mcp list 2>&1)
    printf '%s' "$health" | grep -q 'plugin:tiramemsu:memory: .*Connected' || fail "server did not connect: $health"
    [ -f "$(git -C "$d" rev-parse --path-format=absolute --git-common-dir)/tiramemsu/memory.tm" ] || fail "no memory in the git directory"
    [ -z "$(git -C "$d" status --porcelain)" ] || fail "files in the working tree"
}

# @tg: verifies:: [[openspec:claude-code-plugin#Plugin bundles the memory server#Plugin version follows the workspace]] {level: unit}
plugin_version_follows_the_workspace() {
    w=$(workspace_version)
    [ -n "$w" ] || fail "no workspace version in Cargo.toml"
    m=$(jq -r .version "$PLUGIN/.claude-plugin/plugin.json")
    [ "$m" = "$w" ] || fail "plugin.json version $m, workspace $w"
    l=$(sed -n 's/^TM_MIN_VERSION=//p' "$S/common.sh")
    [ "$l" = "$w" ] || fail "launcher minimum $l, workspace $w"
    jq -e '.plugins[] | select(.name == "tiramemsu" and .source == "./plugins/claude-code")' \
        "$ROOT/.claude-plugin/marketplace.json" >/dev/null || fail "marketplace does not list the plugin"
}

# --- Binary is found and never downloaded --------------------------------------

# @tg: verifies:: [[openspec:claude-code-plugin#Binary is found and never downloaded#Binary on PATH]] {level: integration}
binary_on_path() {
    bin="$TMP/bin-path"
    mkdir -p "$bin"
    ln -sf "$TM_MCP" "$bin/tiramemsu-mcp"
    d=$(repo)
    out=$(env PATH="$bin:$PATH" CLAUDE_PROJECT_DIR="$d" TM_PLUGIN_DRY_RUN=1 "$S/launch") || fail "launch failed"
    case $out in "$bin/tiramemsu-mcp --db "*) ;; *) fail "not the PATH binary: $out" ;; esac
    # and it serves
    r=$(printf '%s\n' '{"jsonrpc":"2.0","id":1,"method":"ping"}' | env PATH="$bin:$PATH" CLAUDE_PROJECT_DIR="$d" "$S/launch")
    [ "$(printf '%s' "$r" | jq -c .result)" = '{}' ] || fail "no ping answer: $r"
}

# @tg: verifies:: [[openspec:claude-code-plugin#Binary is found and never downloaded#Binary missing]] {level: integration}
binary_missing() {
    d=$(repo)
    nobin="$TMP/nobin"
    mkdir -p "$nobin"
    for t in git jq sh dirname sed awk cat mkdir grep cut tr env; do
        p=$(command -v $t) && ln -sf "$p" "$nobin/$t"
    done
    err=$(env PATH="$nobin" CLAUDE_PROJECT_DIR="$d" "$S/launch" 2>&1 </dev/null) && fail "launch started without a binary"
    printf '%s' "$err" | grep -q 'cargo install tiramemsu-mcp --locked' || fail "no install hint: $err"
    ctx=$(printf '{"cwd":"%s"}' "$d" | env PATH="$nobin" CLAUDE_PROJECT_DIR="$d" "$S/session-start" | jq -r .hookSpecificOutput.additionalContext)
    printf '%s' "$ctx" | grep -q 'cargo install tiramemsu-mcp --locked' || fail "no hint in the context: $ctx"
    # nothing was downloaded or built: the PATH still has no binary
    [ ! -e "$nobin/tiramemsu-mcp" ] || fail "a binary appeared"
}

# @tg: verifies:: [[openspec:claude-code-plugin#Binary is found and never downloaded#Binary too old]] {level: integration}
binary_too_old() {
    d=$(repo)
    stub="$TMP/old-mcp"
    printf '#!/bin/sh\necho "tiramemsu-mcp 0.13.0"\n' >"$stub"
    chmod +x "$stub"
    err=$(env CLAUDE_PROJECT_DIR="$d" CLAUDE_PLUGIN_OPTION_BINARY="$stub" "$S/launch" 2>&1 </dev/null) && fail "an old binary was started"
    min=$(sed -n 's/^TM_MIN_VERSION=//p' "$S/common.sh")
    printf '%s' "$err" | grep -q "0.13.0" || fail "found version not named: $err"
    printf '%s' "$err" | grep -q "$min" || fail "minimum not named: $err"
}

# --- One memory per repository -------------------------------------------------

# @tg: verifies:: [[openspec:claude-code-plugin#One memory per repository#Two worktrees share memory]] {level: integration}
two_worktrees_share_memory() {
    d=$(repo)
    w="$TMP/wt-$$"
    git -C "$d" worktree add -q --detach "$w"
    call 1 assert "$ASSERT_BOB" | mcp "$d" >/dev/null
    [ "$(count "$w")" = 1 ] || fail "the second worktree does not see the statement"
    common=$(git -C "$d" rev-parse --path-format=absolute --git-common-dir)
    [ -f "$common/tiramemsu/memory.tm" ] || fail "memory not in the git common directory"
    [ -d "$common/tiramemsu/forks" ] || fail "no fork directory"
}

# @tg: verifies:: [[openspec:claude-code-plugin#One memory per repository#Nothing in the working tree]] {level: integration}
nothing_in_the_working_tree() {
    d=$(repo)
    git -C "$d" switch -q -c feature
    label=$(fork_here "$d")
    { call 1 assert "$ASSERT_BOB"; call 2 assert "$(printf '%s' "$ASSERT_BOB" | jq -c --arg l "$label" '. + {branch: $l}')"; } | mcp "$d" >/dev/null
    [ -z "$(git -C "$d" status --porcelain --untracked-files=all)" ] || fail "git status: $(git -C "$d" status --porcelain)"
}

# @tg: verifies:: [[openspec:claude-code-plugin#One memory per repository#Outside git]] {level: integration}
outside_git() {
    d=$(mktemp -d "$TMP/plain.XXXXXX")
    call 1 assert "$ASSERT_BOB" | mcp "$d" >/dev/null
    [ -f "$d/.tiramemsu/memory.tm" ] || fail "no $d/.tiramemsu/memory.tm"
    [ "$(count "$d")" = 1 ] || fail "statement not in that memory"
}

# --- Options, reviewer mode and authority ----------------------------------------

# @tg: verifies:: [[openspec:claude-code-plugin#Reviewer mode is read-only#Reviewer cannot write]] {level: integration}
reviewer_cannot_write() {
    d=$(repo)
    cmd=$(env CLAUDE_PROJECT_DIR="$d" CLAUDE_PLUGIN_OPTION_BINARY="$TM_MCP" CLAUDE_PLUGIN_OPTION_MODE=read-only TM_PLUGIN_DRY_RUN=1 "$S/launch")
    case " $cmd " in *" --read-only "*) ;; *) fail "no --read-only: $cmd" ;; esac
    out=$({ printf '%s\n' '{"jsonrpc":"2.0","id":1,"method":"tools/list"}'; call 2 assert "$ASSERT_BOB"; } |
        mcp "$d" CLAUDE_PLUGIN_OPTION_MODE=read-only)
    response 1 "$out" | jq -e '[.result.tools[].name] | index("assert") == null' >/dev/null || fail "assert is listed"
    response 2 "$out" | jq -e '.result.isError == true and .result.structuredContent.code == "ReadOnly"' >/dev/null ||
        fail "assert not refused with ReadOnly: $out"
}

# @tg: verifies:: [[openspec:claude-code-plugin#The plugin adds no authority#Default flags]] {level: unit}
default_flags() {
    d=$(repo)
    cmd=$(env CLAUDE_PROJECT_DIR="$d" CLAUDE_PLUGIN_OPTION_BINARY="$TM_MCP" TM_PLUGIN_DRY_RUN=1 "$S/launch")
    for flag in --allow-revert --allow-merge --merge-policy --read-only; do
        case " $cmd " in *" $flag "*) fail "default command has $flag: $cmd" ;; esac
    done
    case " $cmd " in *" --fork-ttl 7776000 "*) ;; *) fail "fork ttl is not 90 days: $cmd" ;; esac
    case " $cmd " in *" --max-forks 32 "*) ;; *) fail "max forks is not 32: $cmd" ;; esac
    # unsubstituted placeholders count as unset
    cmd=$(env CLAUDE_PROJECT_DIR="$d" CLAUDE_PLUGIN_OPTION_BINARY="$TM_MCP" 'CLAUDE_PLUGIN_OPTION_MERGE_POLICY=${user_config.merge_policy}' TM_PLUGIN_DRY_RUN=1 "$S/launch")
    case " $cmd " in *" --merge-policy "*) fail "a placeholder became a policy: $cmd" ;; esac
    # the options that are set map to their flags
    cmd=$(env CLAUDE_PROJECT_DIR="$d" CLAUDE_PLUGIN_OPTION_BINARY="$TM_MCP" CLAUDE_PLUGIN_OPTION_ALLOW_MERGE=true \
        CLAUDE_PLUGIN_OPTION_MERGE_POLICY=/p.json CLAUDE_PLUGIN_OPTION_FORK_TTL_DAYS=2 TM_PLUGIN_DRY_RUN=1 "$S/launch")
    case " $cmd " in *" --allow-merge --merge-policy /p.json --fork-ttl 172800 "*) ;; *) fail "options not mapped: $cmd" ;; esac
}

# --- A fork per git branch ----------------------------------------------------------

# @tg: verifies:: [[openspec:claude-code-plugin#A fork per git branch#Label from a branch name]] {level: unit}
label_from_a_branch_name() {
    d=$(repo)
    cd "$d"
    [ "$("$S/label" main)" = main ] || fail "main"
    [ "$("$S/label" release-1.2_x)" = release-1.2_x ] || fail "a valid label changes"
    a=$("$S/label" feature/login)
    b=$("$S/label" feature-login)
    [ "$a" != "$b" ] || fail "feature/login and feature-login share $a"
    [ "$a" = "$("$S/label" feature/login)" ] || fail "not stable"
    long=$("$S/label" "$(printf 'x%.0s' $(seq 1 80))/y")
    dot=$("$S/label" .hidden)
    for l in "$a" "$long" "$dot" "$("$S/label" 'émoji ü/ß')"; do
        [ "${#l}" -le 64 ] || fail "$l is longer than 64"
        printf '%s' "$l" | grep -Eq '^[A-Za-z0-9_-][A-Za-z0-9._-]*$' || fail "$l is not a label"
    done
    case $a in feature-login-????????) ;; *) fail "unexpected form $a" ;; esac
}

# @tg: verifies:: [[openspec:claude-code-plugin#A fork per git branch#Default branch]] {level: integration}
default_branch_passes() {
    d=$(repo)
    out=$(route assert "$ASSERT_BOB" "$d")
    [ -z "$out" ] || fail "a call on main was changed: $out"
    call 1 assert "$ASSERT_BOB" | mcp "$d" >/dev/null
    [ "$(count "$d")" = 1 ] || fail "not in the main memory"
    # a detached HEAD counts as the default branch
    git -C "$d" switch -q --detach
    [ -z "$(route assert "$ASSERT_BOB" "$d")" ] || fail "detached HEAD routed"
}

# @tg: verifies:: [[openspec:claude-code-plugin#A fork per git branch#Write before the fork exists]] {level: integration}
write_before_the_fork_exists() {
    d=$(repo)
    git -C "$d" switch -q -c feature/login
    label=$("$S/label" feature/login)
    out=$(route assert "$ASSERT_BOB" "$d")
    printf '%s' "$out" | jq -e '.hookSpecificOutput.permissionDecision == "deny"' >/dev/null || fail "not denied: $out"
    reason=$(printf '%s' "$out" | jq -r .hookSpecificOutput.permissionDecisionReason)
    printf '%s' "$reason" | grep -q 'fork' || fail "reason does not name fork: $reason"
    printf '%s' "$reason" | grep -qF "$label" || fail "reason does not name $label: $reason"
    # reads pass unchanged to the main memory
    [ -z "$(route query "$COUNT" "$d")" ] || fail "a read was changed"
}

# @tg: verifies:: [[openspec:claude-code-plugin#A fork per git branch#Routed after fork]] {level: integration}
routed_after_fork() {
    d=$(repo)
    git -C "$d" switch -q -c feature/login
    label=$(fork_here "$d")
    for tool in assert query; do
        input=$ASSERT_BOB
        [ $tool = query ] && input=$COUNT
        out=$(route $tool "$input" "$d")
        printf '%s' "$out" | jq -e --arg l "$label" '.hookSpecificOutput.updatedInput.branch == $l' >/dev/null || fail "$tool not routed: $out"
        printf '%s' "$out" | jq -e '.hookSpecificOutput | has("permissionDecision") | not' >/dev/null || fail "routing decided a permission: $out"
    done
    # the routed input, sent to the server, writes the fork only
    routed=$(route assert "$ASSERT_BOB" "$d" | jq -c .hookSpecificOutput.updatedInput)
    call 1 assert "$routed" | mcp "$d" | result 1 | jq -e --arg l "$label" '.branch == $l' >/dev/null || fail "not written on the fork"
    [ "$(count "$d" "$label")" = 1 ] || fail "fork does not hold it"
    [ "$(count "$d")" = 0 ] || fail "the main memory changed"
}

# @tg: verifies:: [[openspec:claude-code-plugin#A fork per git branch#Explicit branch is kept]] {level: unit}
explicit_branch_is_kept() {
    d=$(repo)
    git -C "$d" switch -q -c feature
    fork_here "$d" >/dev/null
    out=$(route query "$(printf '%s' "$COUNT" | jq -c '. + {branch: "other"}')" "$d")
    [ -z "$out" ] || fail "an explicit branch was changed: $out"
    # fork-managing tools are never rewritten
    [ -z "$(route preview_merge_back '{"branch":"x"}' "$d")" ] || fail "preview_merge_back rewritten"
    [ -z "$(route forks '{}' "$d")" ] || fail "forks rewritten"
}

# @tg: verifies:: [[openspec:claude-code-plugin#A fork per git branch#Branch switch inside a session]] {level: integration}
branch_switch_inside_a_session() {
    d=$(repo)
    git -C "$d" switch -q -c one
    one=$(fork_here "$d")
    git -C "$d" switch -q -c two
    two=$(fork_here "$d")
    [ "$(route query "$COUNT" "$d" | jq -r .hookSpecificOutput.updatedInput.branch)" = "$two" ] || fail "not routed to two"
    git -C "$d" switch -q one
    [ "$(route query "$COUNT" "$d" | jq -r .hookSpecificOutput.updatedInput.branch)" = "$one" ] || fail "not routed to one after the switch"
    git -C "$d" switch -q main
    [ -z "$(route query "$COUNT" "$d")" ] || fail "routed on main"
}

# a routed call that fails with UnknownFork drops the map entry; a discard does too
stale_entries_are_dropped() {
    d=$(repo)
    git -C "$d" switch -q -c feature
    label=$(fork_here "$d")
    map=$(git -C "$d" rev-parse --path-format=absolute --git-common-dir)/tiramemsu/plugin-branches.json
    jq -e --arg l "$label" 'has($l)' "$map" >/dev/null || fail "fork not recorded"
    record query "{\"branch\":\"$label\"}" "$d" '{"code":"UnknownFork","message":"gone"}'
    jq -e --arg l "$label" 'has($l) | not' "$map" >/dev/null || fail "entry kept after UnknownFork"
    label=$(fork_here "$d")
    record discard_fork "{\"branch\":\"$label\"}" "$d" '{"discarded":true}'
    jq -e --arg l "$label" 'has($l) | not' "$map" >/dev/null || fail "entry kept after discard"
    # a fork with another label than the branch's is not routed
    record fork '{"label":"elsewhere"}' "$d" '{"label":"elsewhere","uuid":"u"}'
    jq -e 'has("elsewhere") | not' "$map" >/dev/null || fail "an unrelated fork was recorded"
}

# @tg: verifies:: [[openspec:claude-code-plugin#Reviewer mode is read-only#Reviewer reads the branch memory]] {level: integration}
reviewer_reads_the_branch_memory() {
    d=$(repo)
    git -C "$d" switch -q -c feature
    label=$(fork_here "$d")
    call 1 assert "$(printf '%s' "$ASSERT_BOB" | jq -c --arg l "$label" '. + {branch: $l}')" | mcp "$d" >/dev/null
    routed=$(route query "$COUNT" "$d" | jq -c .hookSpecificOutput.updatedInput)
    n=$(call 1 query "$routed" | mcp "$d" CLAUDE_PLUGIN_OPTION_MODE=read-only | result 1 | jq -r '.result.rows[0].n')
    [ "$n" = 1 ] || fail "the reviewer did not read the fork: $n"
}

# --- Merge-back follows the branch ----------------------------------------------------

# @tg: verifies:: [[openspec:claude-code-plugin#Merge-back follows the branch#Merged branch reported]] {level: integration}
merged_branch_reported() {
    d=$(repo)
    git -C "$d" switch -q -c feature/login
    label=$(fork_here "$d")
    commit "$d" login
    git -C "$d" switch -q main
    git -C "$d" merge -q --no-ff feature/login -m merge
    ctx=$(context "$d")
    printf '%s' "$ctx" | grep -qF "fork \"$label\" of git branch feature/login" || fail "not reported: $ctx"
    printf '%s' "$ctx" | grep -q 'merge-memory' || fail "skill not suggested: $ctx"
    # also once the branch is deleted (the recorded tip is used)
    git -C "$d" branch -q -D feature/login
    context "$d" | grep -qF "fork \"$label\"" || fail "not reported after the branch was deleted"
}

# @tg: verifies:: [[openspec:claude-code-plugin#Merge-back follows the branch#Unmerged branch not reported]] {level: integration}
unmerged_branch_not_reported() {
    d=$(repo)
    git -C "$d" switch -q -c feature
    label=$(fork_here "$d")
    ctx=$(context "$d")
    printf '%s' "$ctx" | grep -q 'merge-memory' && fail "a branch without commits reported: $ctx"
    commit "$d" wip
    git -C "$d" switch -q main
    commit "$d" other
    ctx=$(context "$d")
    printf '%s' "$ctx" | grep -q 'merge-memory' && fail "an unmerged branch reported: $ctx"
    printf '%s' "$ctx" | grep -q "default branch" || fail "no branch context: $ctx"
    true
}

# The calls merge-memory prescribes, for fork <label> of project <dir>, with
# the extra launcher options; prints the preview and the final report.
merge_memory() {
    dir=$1
    label=$2
    shift 2
    { call 1 preview_merge_back "{\"branch\":\"$label\"}"
      printf '%s\n' '{"jsonrpc":"2.0","id":2,"method":"tools/list"}'; } | mcp "$dir" "$@"
}

# @tg: verifies:: [[openspec:claude-code-plugin#Merge-back follows the branch#Clean merge with merge allowed]] {level: integration}
clean_merge_with_merge_allowed() {
    d=$(repo)
    git -C "$d" switch -q -c feature
    label=$(fork_here "$d")
    call 1 assert "$(printf '%s' "$ASSERT_BOB" | jq -c --arg l "$label" '. + {branch: $l}')" | mcp "$d" >/dev/null
    out=$(merge_memory "$d" "$label" CLAUDE_PLUGIN_OPTION_ALLOW_MERGE=true)
    printf '%s' "$out" | result 1 | jq -e '.clean and (.reviewReasons | length == 0)' >/dev/null || fail "preview not clean: $out"
    response 2 "$out" | jq -e '[.result.tools[].name] | index("merge_back") != null' >/dev/null || fail "merge_back not listed"
    r=$(call 1 merge_back "{\"branch\":\"$label\"}" | mcp "$d" CLAUDE_PLUGIN_OPTION_ALLOW_MERGE=true | result 1)
    printf '%s' "$r" | jq -e '.applied == true and (.mergeT | type) == "number" and (.tag | type) == "string"' >/dev/null || fail "not applied: $r"
    [ "$(count "$d")" = 1 ] || fail "the main memory does not hold the merged statement"
}

# @tg: verifies:: [[openspec:claude-code-plugin#Merge-back follows the branch#Merge needs review]] {level: integration}
merge_needs_review() {
    d=$(repo)
    git -C "$d" switch -q -c feature
    label=$(fork_here "$d")
    call 1 assert "$(printf '%s' "$ASSERT_BOB" | jq -c --arg l "$label" '. + {branch: $l}')" | mcp "$d" >/dev/null
    out=$(merge_memory "$d" "$label")
    response 2 "$out" | jq -e '[.result.tools[].name] | index("merge_back") == null' >/dev/null || fail "merge_back listed without allow_merge"
    digest=$(printf '%s' "$out" | result 1 | jq -r .digest)
    sha=$(git -C "$d" rev-parse HEAD)
    note="git branch feature merged at $sha"
    out=$({ call 1 request_merge_back "$(jq -nc --arg b "$label" --arg n "$note" '{branch: $b, note: $n}')"
            call 2 merge_requests '{}'
            call 3 forks '{}'; } | mcp "$d")
    printf '%s' "$out" | result 1 | jq -e --arg d "$digest" '.digest == $d' >/dev/null || fail "request digest differs: $out"
    printf '%s' "$out" | result 2 | jq -e --arg n "$note" '[.. | objects | select(.note? == $n)] | length >= 1' >/dev/null || fail "request not pending: $out"
    uuid=$(printf '%s' "$out" | result 3 | jq -r --arg l "$label" '.forks[] | select(.label == $l) | .uuid')
    home=$(git -C "$d" rev-parse --path-format=absolute --git-common-dir)/tiramemsu
    # the command the skill prints applies exactly the previewed merge
    fork_file="$home/forks/$label-$(printf '%s' "$uuid" | cut -c1-8).tm"
    [ -f "$fork_file" ] || fail "no fork file $fork_file"
    if [ -x "$TM_CLI" ]; then
        "$TM_CLI" merge-back "$home/memory.tm" "$fork_file" --expect "$digest" >/dev/null || fail "tm merge-back --expect failed"
        [ "$(count "$d")" = 1 ] || fail "the person's apply did not merge"
    else
        echo "    (tm not built: the printed command was not run)"
    fi
}

# --- Skills and authority ------------------------------------------------------------

# every tool the skills name is offered by the server (with merge-back allowed)
skills_name_only_server_tools() {
    d=$(repo)
    list=$(printf '%s\n' '{"jsonrpc":"2.0","id":1,"method":"tools/list"}' | mcp "$d" CLAUDE_PLUGIN_OPTION_ALLOW_MERGE=true)
    tools=$(printf '%s' "$list" | jq -r '.result.tools[].name')
    # a backticked word is a tool, an argument of one, or one of these result words
    args=$(printf '%s' "$list" | jq -r '[.result.tools[].inputSchema.properties | keys[]] | unique[]')
    words="memory status fresh recheck stale eid digest tag note uuid state expires applied clean $(printf '%s' "$args" | tr '\n' ' ')"
    for f in "$PLUGIN"/skills/*/SKILL.md; do
        for w in $(grep -o '`[a-z_]*`' "$f" | tr -d '`' | sort -u); do
            printf '%s\n' "$tools" | grep -qx "$w" && continue
            case " $words " in *" $w "*) continue ;; esac
            fail "$f names \`$w\`, which the server does not list"
        done
    done
}

# @tg: verifies:: [[openspec:claude-code-plugin#The plugin adds no authority#Hooks do not touch memory files]] {level: integration}
hooks_do_not_touch_memory_files() {
    d=$(repo)
    git -C "$d" switch -q -c feature
    label=$(fork_here "$d")
    call 1 assert "$ASSERT_BOB" | mcp "$d" >/dev/null
    home=$(git -C "$d" rev-parse --path-format=absolute --git-common-dir)/tiramemsu
    snap() {
        (cd "$home" && find . -type f ! -name plugin-branches.json -exec cksum {} \; | sort)
    }
    before=$(snap)
    context "$d" >/dev/null
    route assert "$ASSERT_BOB" "$d" >/dev/null
    route query "$COUNT" "$d" >/dev/null
    route forks '{}' "$d" >/dev/null
    record query "{\"branch\":\"$label\"}" "$d" '{"result":{}}'
    record fork "{\"label\":\"$label\"}" "$d" "{\"label\":\"$label\",\"uuid\":\"u\"}"
    commit "$d" work
    git -C "$d" switch -q main
    git -C "$d" merge -q --no-ff feature -m merge
    context "$d" | grep -q merge-memory || fail "no merge suggestion"
    after=$(snap)
    [ "$before" = "$after" ] || fail "a hook changed a memory file: $(printf '%s\n%s' "$before" "$after" | sort | uniq -u)"
}

# without jq a call on a branch cannot be rewritten, so it is refused, never sent to the main memory
without_jq_branch_calls_are_refused() {
    d=$(repo)
    git -C "$d" switch -q -c feature
    nojq="$TMP/nojq"
    mkdir -p "$nojq"
    for t in git sh dirname sed awk cat grep cut tr; do
        p=$(command -v $t) && ln -sf "$p" "$nojq/$t"
    done
    input=$(hook_in query "$COUNT" "$d")
    out=$(printf '%s' "$input" | env PATH="$nojq" "$S/route")
    case $out in *'"permissionDecision":"deny"'*jq*) ;; *) fail "not refused without jq: $out" ;; esac
    out=$(printf '%s' "$(hook_in query "$COUNT" "$(cd "$d" && git rev-parse --show-toplevel)")" | env PATH="$nojq" CLAUDE_PROJECT_DIR="$d" "$S/session-start")
    printf '%s' "$out" | grep -q 'needs: jq' || fail "session start does not say jq is missing: $out"
    git -C "$d" switch -q main
    [ -z "$(printf '%s' "$input" | env PATH="$nojq" "$S/route")" ] || fail "a call on main was refused"
}

# --- run ----------------------------------------------------------------------------

if command -v claude >/dev/null 2>&1; then
    run manifest_validates
    run install_from_the_repository_marketplace
else
    skip manifest_validates "claude is not installed"
    skip install_from_the_repository_marketplace "claude is not installed"
fi
run plugin_version_follows_the_workspace
run binary_on_path
run binary_missing
run binary_too_old
run two_worktrees_share_memory
run nothing_in_the_working_tree
run outside_git
run reviewer_cannot_write
run default_flags
run label_from_a_branch_name
run default_branch_passes
run write_before_the_fork_exists
run routed_after_fork
run explicit_branch_is_kept
run branch_switch_inside_a_session
run stale_entries_are_dropped
run reviewer_reads_the_branch_memory
run merged_branch_reported
run unmerged_branch_not_reported
run clean_merge_with_merge_allowed
run merge_needs_review
run skills_name_only_server_tools
run hooks_do_not_touch_memory_files
run without_jq_branch_calls_are_refused

echo "$passed passed, $failed failed, $skipped skipped"
[ "$failed" -eq 0 ]
