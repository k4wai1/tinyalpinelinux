#!/bin/sh
# SPDX-License-Identifier: GPL-3.0-or-later
#
# lib-guard.sh - fail-closed validation for destructive `rm -rf` targets.
#
# Sourced by assemble-guest-root.sh (and by the negative test). A guest root is
# assembled by deleting the previous tree, so a bad TINYALPINE_GUEST_ROOT value
# must never reach `rm -rf`.

# ta_guard_rm_root PATH
# Return 0 only for an absolute, non-symlink directory target that is safe to
# delete: not empty, not "/", not a system directory or inside one, not
# relative, no "." / ".." components and at least two path components.
ta_guard_rm_root() {
    guard_path=$1

    if [ -z "$guard_path" ]; then
        echo "guard: refusing to remove an empty path" >&2
        return 1
    fi
    case "$guard_path" in
        /*) ;;
        *)
            echo "guard: refusing relative path: $guard_path" >&2
            return 1
            ;;
    esac
    case "$guard_path" in
        */)
            echo "guard: refusing path with trailing slash: $guard_path" >&2
            return 1
            ;;
    esac
    case "$guard_path" in
        *'//'*)
            echo "guard: refusing path with empty component: $guard_path" >&2
            return 1
            ;;
    esac
    case "$guard_path" in
        *'/./'*|*'/.')
            echo "guard: refusing path with '.' component: $guard_path" >&2
            return 1
            ;;
    esac
    case "$guard_path" in
        *'/../'*|*'/..')
            echo "guard: refusing path with '..' component: $guard_path" >&2
            return 1
            ;;
    esac
    # Reject glob metacharacters outright: a component such as `*` or `?`
    # would either expand to an unrelated set of paths or identify a literal
    # directory whose meaning is ambiguous. Fail closed instead.
    case "$guard_path" in
        *'*'*|*'?'*|*'['*)
            echo "guard: refusing path with glob metacharacter: $guard_path" >&2
            return 1
            ;;
    esac
    if [ "$guard_path" = "/" ]; then
        echo "guard: refusing to remove /" >&2
        return 1
    fi

    guard_rest=${guard_path#/}
    case "$guard_rest" in
        */*) ;;
        *)
            echo "guard: refusing too-shallow path: $guard_path" >&2
            return 1
            ;;
    esac

    for guard_bad in /etc /usr /bin /sbin /lib /lib32 /lib64 /boot /dev /proc /sys /run; do
        case "$guard_path" in
            "$guard_bad"|"$guard_bad"/*)
                echo "guard: refusing system path: $guard_path" >&2
                return 1
                ;;
        esac
    done

    # Reject *any* symlinked component, not just the final one. A symlinked
    # intermediate directory (e.g. /tmp/parent -> /etc) would otherwise turn
    # `rm -rf /tmp/parent/guest-root` into a delete inside a real system tree.
    guard_parent=${guard_path%/*}
    [ -n "$guard_parent" ] || guard_parent=/
    guard_prefix=
    guard_rest=${guard_parent#/}
    guard_old_ifs=$IFS
    IFS=/
    # Disable pathname expansion while splitting: components are split on `/`
    # by IFS, and globbing must never widen the set of paths we inspect.
    set -f
    for guard_comp in $guard_rest; do
        guard_prefix=$guard_prefix/$guard_comp
        if [ -L "$guard_prefix" ]; then
            echo "guard: refusing symlinked path component: $guard_prefix" >&2
            set +f
            IFS=$guard_old_ifs
            return 1
        fi
        if [ ! -e "$guard_prefix" ]; then
            # First missing component: everything below is created fresh, so it
            # cannot be redirected by an existing symlink.
            break
        fi
    done
    set +f
    IFS=$guard_old_ifs

    # Canonicalize the parent and require it to match the lexical path. This
    # catches a symlinked or otherwise rewritten parent even when the final
    # component does not exist yet.
    if [ -e "$guard_parent" ]; then
        if ! guard_canon=$(realpath -e -- "$guard_parent" 2>/dev/null); then
            echo "guard: cannot canonicalize parent: $guard_parent" >&2
            return 1
        fi
        if [ "$guard_canon" != "$guard_parent" ]; then
            echo "guard: refusing non-canonical parent: $guard_parent -> $guard_canon" >&2
            return 1
        fi
        for guard_bad in /etc /usr /bin /sbin /lib /lib32 /lib64 /boot /dev /proc /sys /run; do
            case "$guard_canon" in
                "$guard_bad"|"$guard_bad"/*)
                    echo "guard: parent resolves into system path: $guard_canon" >&2
                    return 1
                    ;;
            esac
        done
    fi

    if [ -L "$guard_path" ]; then
        echo "guard: refusing symlink: $guard_path" >&2
        return 1
    fi

    return 0
}
