#!/bin/sh
# Fixed Git protocol fixture. No repository, real git binary, index or refs.
set -eu
[ "$3" = "-C" ]
cd "$4"
case "$PWD/" in "$HOME/"*) ;; *) exit 2 ;; esac
shift 4
case "$1" in
    rev-parse)
        case "$2" in
            --show-toplevel) echo "$PWD" ;;
            --verify) echo fixture ;;
            --absolute-git-dir) echo "$PWD/admin" ;;
            --git-common-dir|--git-path) echo "$HOME" ;;
            *) exit 2 ;;
        esac ;;
    status)
        for name in *.txt; do
            if [ -f "$name" ]; then printf '?? %s\0' "$name"; fi
        done ;;
    worktree)
        case "$4" in "$HOME"/.local/share/dgl-vibe/v1/trees/*) ;; *) exit 2 ;; esac
        /bin/mkdir -p "$4/admin"
        : > "$4/.git"
        echo "$4/.git" > "$4/admin/gitdir" ;;
    diff)
        # Without a temporary index this asks for staged files. The fixture never stages any.
        if [ "$2 $3" = "--cached --name-only" ] && [ -z "${GIT_INDEX_FILE:-}" ]; then exit 0; fi
        for name in *.txt; do
            if [ -f "$name" ]; then
                if [ "$3" = "--name-only" ]; then printf '%s\0' "$name"; else echo "$name"; fi
            fi
        done ;;
    apply)
        while read -r name; do
            case "$name" in [A-Z].txt) ;; *) exit 2 ;; esac
            if [ "$2" != "--check" ]; then echo applied > "$name"; fi
        done ;;
    ls-files|branch|read-tree|add) ;;
    *) exit 2 ;;
esac
