# Shared helpers of the tiramemsu Claude Code plugin. Sourced, never run.
#
# POSIX sh over git and jq (design C4). The plugin adds no authority: these
# helpers only read git state and the plugin's own branch map. No hook or
# script opens, copies, deletes or discards a memory file or a fork; every
# effect on memory goes through the `memory` MCP server under the flags the
# user configured.
# @tg: implements:: [[openspec:claude-code-plugin#The plugin adds no authority]]

# The oldest tiramemsu-mcp this plugin works with: the workspace version it was
# released with (bumped with the crates; checked by tests/run.sh).
TM_MIN_VERSION=0.15.1

# Prefix of the memory server's tools as Claude Code names them.
TM_TOOL_PREFIX=mcp__plugin_tiramemsu_memory__

TM_INSTALL_HINT='cargo install tiramemsu-mcp --locked'

# An option value, or empty when unset (an unsubstituted ${user_config.*}
# placeholder counts as unset).
tm_opt() {
    eval "v=\${CLAUDE_PLUGIN_OPTION_$1:-}"
    case $v in '${'*) v= ;; esac
    printf '%s' "$v"
}

# The directory that holds the memory of the project at $1: the git common
# directory's tiramemsu/ (shared by every worktree), else <project>/.tiramemsu.
tm_home() {
    if common=$(git -C "$1" rev-parse --path-format=absolute --git-common-dir 2>/dev/null); then
        printf '%s/tiramemsu\n' "$common"
    else
        printf '%s/.tiramemsu\n' "$(cd "$1" && pwd -P)"
    fi
}

# The checked-out branch at $1; empty when HEAD is detached or not in git.
tm_branch() {
    git -C "$1" symbolic-ref --quiet --short HEAD 2>/dev/null || true
}

# The default branch at $1: origin's HEAD, else the default_branch option,
# else main.
tm_default_branch() {
    if d=$(git -C "$1" symbolic-ref --quiet --short refs/remotes/origin/HEAD 2>/dev/null); then
        printf '%s\n' "${d#origin/}"
        return
    fi
    d=$(tm_opt DEFAULT_BRANCH)
    printf '%s\n' "${d:-main}"
}

# The fork label of branch $1 (design C5): the name itself when it is a valid
# label, else a sanitized 55-character prefix, '-' and 8 hex digits of the
# name's git hash, so feature/login and feature-login differ.
tm_label() {
    name=$1
    if [ "${#name}" -le 64 ] && printf '%s' "$name" | grep -Eq '^[A-Za-z0-9_-][A-Za-z0-9._-]*$'; then
        printf '%s\n' "$name"
        return
    fi
    safe=$(printf '%s' "$name" | LC_ALL=C tr -c 'A-Za-z0-9._-' '-' | sed 's/^\./-/' | cut -c1-55)
    hash=$(printf '%s' "$name" | git hash-object --stdin | cut -c1-8)
    printf '%s-%s\n' "$safe" "$hash"
}

# The configured or PATH tiramemsu-mcp; fails when there is none.
tm_binary() {
    b=$(tm_opt BINARY)
    if [ -n "$b" ]; then
        [ -x "$b" ] && { printf '%s\n' "$b"; return 0; }
        return 1
    fi
    command -v tiramemsu-mcp 2>/dev/null
}

# Succeeds when version $1 is at least version $2 (numeric x.y.z, a
# pre-release suffix ignored).
tm_version_ge() {
    awk -v a="$1" -v b="$2" 'BEGIN {
        sub(/[-+].*/, "", a); sub(/[-+].*/, "", b)
        n = split(a, x, "."); m = split(b, y, ".")
        for (i = 1; i <= 3; i++) {
            p = (i <= n) ? x[i] + 0 : 0; q = (i <= m) ? y[i] + 0 : 0
            if (p > q) exit 0
            if (p < q) exit 1
        }
        exit 0
    }'
}

# The version tiramemsu-mcp at $1 reports.
tm_binary_version() {
    "$1" --version 2>/dev/null | awk '{ print $NF; exit }'
}

# Why no usable binary was found, or nothing when one was.
tm_binary_problem() {
    if ! b=$(tm_binary); then
        if [ -n "$(tm_opt BINARY)" ]; then
            printf 'the configured tiramemsu-mcp binary %s is not executable; install it with: %s\n' "$(tm_opt BINARY)" "$TM_INSTALL_HINT"
        else
            printf 'tiramemsu-mcp is not on PATH; install it with: %s\n' "$TM_INSTALL_HINT"
        fi
        return
    fi
    v=$(tm_binary_version "$b")
    if ! tm_version_ge "${v:-0}" "$TM_MIN_VERSION"; then
        printf 'tiramemsu-mcp %s at %s is older than %s, which this plugin needs; upgrade with: %s\n' "${v:-unknown}" "$b" "$TM_MIN_VERSION" "$TM_INSTALL_HINT"
    fi
}

# The branch map: label -> {branch, base, tip, uuid}, the plugin's own file.
tm_map() {
    printf '%s/plugin-branches.json\n' "$1"
}

# Replaces the branch map at $1 with stdin, atomically.
tm_map_write() {
    tmp="$1.tmp.$$"
    cat >"$tmp" && mv "$tmp" "$1"
}
