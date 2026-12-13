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

    if [ -L "$guard_path" ]; then
        echo "guard: refusing symlink: $guard_path" >&2
        return 1
    fi

    return 0
}
