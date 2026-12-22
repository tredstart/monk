#!/usr/bin/env bash
# Report mappings that an executable mmaps and never munmaps.
#
# Runs the target under `strace -k` and keeps a live interval ledger of
# mmap/munmap/mremap calls with awk. By default only calls with a BAMM stack
# frame are tracked, so loader/libc mappings are ignored.
#
# Usage:
#   scripts/mmap-leaks.sh ./build/test_bamm
#   scripts/mmap-leaks.sh --all ./some/executable arg1 arg2
#   scripts/mmap-leaks.sh --keep-trace /tmp/bamm.strace ./build/test_bamm

set -u

usage() {
    cat <<'EOF'
usage: scripts/mmap-leaks.sh [options] -- executable [args...]

options:
  --all                  track every mmap, including loader/libc mappings
  --pattern REGEX        stack-frame regex for BAMM mappings
                         (default: bamm_|arena_|sys_alloc|sys_free)
  --keep-trace PATH      keep raw strace output at PATH
  --quiet                only print unclosed mappings and the final count
  -h, --help             show this help
EOF
}

all=0
pattern='bamm_|arena_|sys_alloc|sys_free'
keep=''
quiet=0

while [ "$#" -gt 0 ]; do
    case "$1" in
        --all)
            all=1
            shift
            ;;
        --pattern)
            if [ "$#" -lt 2 ]; then
                echo "mmap-leaks: --pattern needs a value" >&2
                exit 2
            fi
            pattern=$2
            shift 2
            ;;
        --keep-trace)
            if [ "$#" -lt 2 ]; then
                echo "mmap-leaks: --keep-trace needs a path" >&2
                exit 2
            fi
            keep=$2
            shift 2
            ;;
        --quiet)
            quiet=1
            shift
            ;;
        -h|--help)
            usage
            exit 0
            ;;
        --)
            shift
            break
            ;;
        -*)
            echo "mmap-leaks: unknown option: $1" >&2
            usage >&2
            exit 2
            ;;
        *)
            break
            ;;
    esac
done

if [ "$#" -eq 0 ]; then
    usage >&2
    exit 2
fi
if ! command -v strace >/dev/null 2>&1; then
    echo "mmap-leaks: strace is not installed" >&2
    exit 2
fi
if [ ! -x "$1" ]; then
    echo "mmap-leaks: executable not found or not executable: $1" >&2
    exit 2
fi

if [ -n "$keep" ]; then
    trace=$keep
    rm -f "$trace"
else
    trace=$(mktemp "${TMPDIR:-/tmp}/mmap-leaks.XXXXXX")
fi

cleanup() {
    if [ -z "$keep" ] && [ -n "${trace:-}" ]; then
        rm -f "$trace"
    fi
}
trap cleanup EXIT

if [ "$quiet" -eq 0 ]; then
    echo "mmap-leaks: strace -k -e trace=mmap,munmap,mremap -o $trace -- $*" >&2
fi

strace -k -e trace=mmap,munmap,mremap -o "$trace" -- "$@"
target_rc=$?

LC_ALL=C awk -v pattern="$pattern" -v all="$all" '
BEGIN {
    all = all + 0
    record_count = 0
    next_id = 0
    tracked = 0
    saw_mmap = 0
}

function hex2dec(s,    i, c, n) {
    sub(/^0x/, "", s)
    n = 0
    for (i = 1; i <= length(s); i++) {
        c = tolower(substr(s, i, 1))
        n = n * 16 + (index("0123456789abcdef", c) - 1)
    }
    return n
}

function parse_addr(s,    a) {
    sub(/^[ \t]+/, "", s)
    if (s ~ /^-1/) return -1
    if (s ~ /^0x/) {
        split(s, a, " ")
        return hex2dec(a[1])
    }
    return -1
}

function matches_pattern(st,    n, a, i) {
    n = split(st, a, "\n")
    for (i = 1; i <= n; i++) {
        if (a[i] ~ pattern) return 1
    }
    return 0
}

function fmt_size(n) {
    if (n >= 1048576) return sprintf("%.1f MiB", n / 1048576)
    if (n >= 1024) return sprintf("%.1f KiB", n / 1024)
    return sprintf("%d B", n)
}

function copy_meta(from, to) {
    S[to] = S[from]
    E[to] = E[from]
    PR[to] = PR[from]
    FL[to] = FL[from]
    ST[to] = ST[from]
    alive[to] = 1
}

function subtract(a, b,    n, i, id, ids, right) {
    n = 0
    for (id in alive) {
        ids[++n] = id
    }
    for (i = 1; i <= n; i++) {
        id = ids[i]
        if (!(id in alive)) continue
        if (E[id] <= a || S[id] >= b) continue
        if (S[id] < a && E[id] > b) {
            right = ++next_id
            copy_meta(id, right)
            S[right] = b
            E[id] = a
        } else if (S[id] < a) {
            E[id] = a
        } else if (E[id] > b) {
            S[id] = b
        } else {
            delete alive[id]
        }
    }
}

function add_map(s, e, pr, fl, st,    id) {
    subtract(s, e)
    id = ++next_id
    S[id] = s
    E[id] = e
    PR[id] = pr
    FL[id] = fl
    ST[id] = st
    alive[id] = 1
}

{
    if ($0 ~ /^ > /) {
        if (record_count > 0) {
            stack[record_count] = stack[record_count] "\n" $0
        }
        next
    }
    if ($0 ~ /^mmap\(/ || $0 ~ /^mmap2\(/ || $0 ~ /^munmap\(/ || $0 ~ /^mremap\(/) {
        record_count++
        line[record_count] = $0
        stack[record_count] = ""
    }
}

END {
    for (r = 1; r <= record_count; r++) {
        ln = line[r]
        found = match(ln, /\)[ \t]+= /)
        if (found == 0) continue

        call = substr(ln, 1, found)
        result = substr(ln, found + RLENGTH)
        name = call
        sub(/\(.*/, "", name)
        inner = call
        sub(/^[^(]*\(/, "", inner)
        sub(/\)$/, "", inner)
        argc = split(inner, a, ", ")
        st = stack[r]

        if (name == "mmap" || name == "mmap2") {
            saw_mmap = 1
            if (argc < 4) continue
            start = parse_addr(result)
            if (start < 0) continue
            size = a[2] + 0
            if (!all && !matches_pattern(st)) continue
            tracked++
            add_map(start, start + size, a[3], a[4], st)
        } else if (name == "munmap") {
            if (argc < 2) continue
            if (result ~ /^-1/) continue
            start = hex2dec(a[1])
            size = a[2] + 0
            if (size == 0) continue
            subtract(start, start + size)
        } else if (name == "mremap") {
            if (argc < 4) continue
            new_start = parse_addr(result)
            if (new_start < 0) continue
            old_addr = hex2dec(a[1])
            old_size = a[2] + 0
            new_size = a[3] + 0
            found = 0
            for (id in alive) {
                if (S[id] < old_addr + old_size && E[id] > old_addr) {
                    old_pr = PR[id]
                    old_fl = FL[id]
                    old_st = ST[id]
                    found = 1
                    break
                }
            }
            if (!found) continue
            subtract(old_addr, old_addr + old_size)
            add_map(new_start, new_start + new_size, old_pr, old_fl, old_st)
        }
    }

    count = 0
    total = 0
    for (id in alive) {
        count++
        total += E[id] - S[id]
    }

    if (count > 0) {
        printf "mmap-leaks: %d unclosed mapping(s), %s\n", count, fmt_size(total)
        n = 0
        for (id in alive) {
            sorted[++n] = id
        }
        for (i = 2; i <= n; i++) {
            key = sorted[i]
            j = i - 1
            while (j >= 1 && S[sorted[j]] > S[key]) {
                sorted[j + 1] = sorted[j]
                j--
            }
            sorted[j + 1] = key
        }
        for (i = 1; i <= n; i++) {
            id = sorted[i]
            printf "  0x%x-0x%x  %s  %s  %s\n", S[id], E[id], fmt_size(E[id] - S[id]), PR[id], FL[id]
            m = split(ST[id], frames, "\n")
            for (j = 1; j <= m; j++) {
                if (frames[j] == "") continue
                if (all || frames[j] ~ pattern) {
                    print "    " frames[j]
                }
            }
        }
        exit 1
    }

    if (saw_mmap && tracked == 0 && !all) {
        print "mmap-leaks: warning: no BAMM stack frames matched; try --all or --pattern" > "/dev/stderr"
    }
    print "mmap-leaks: 0 unclosed mappings"
    exit 0
}
' "$trace"
awk_rc=$?

if [ -n "$keep" ] && [ "$quiet" -eq 0 ]; then
    echo "mmap-leaks: raw trace kept at $trace" >&2
fi
if [ "$awk_rc" -ne 0 ]; then
    exit "$awk_rc"
fi
if [ "$target_rc" -ne 0 ]; then
    echo "mmap-leaks: target exited $target_rc" >&2
    exit "$target_rc"
fi
exit 0
