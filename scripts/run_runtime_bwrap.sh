#!/usr/bin/env bash
set -euo pipefail

# The runner passes: python, -, project, revision, output, fixture-mode, paths…
# Keep the checkout and virtualenv read-only. Only the suite report file and the
# per-project Karva cache are writable, and the child gets no network namespace.
if ! command -v bwrap >/dev/null 2>&1; then
    echo "bubblewrap is required for the runtime corpus sandbox" >&2
    exit 127
fi

if (($# < 5)); then
    echo "runtime sandbox received an incomplete comparison command" >&2
    exit 2
fi

checkout=$PWD
output=$5
output_dir=$(dirname "$output")
cache_dir="$checkout/.karva_cache"
mkdir -p "$output_dir" "$cache_dir"

: > "$output"
python_real=$(readlink -f "$1")
python_root=$(dirname "$(dirname "$python_real")")
if [[ ! -x "$python_real" || ! -d "$python_root" ]]; then
    echo "runtime sandbox could not resolve the project Python installation" >&2
    exit 2
fi

declare -a dirs=()
declare -A seen=()
add_parent_dirs() {
    local path=$1
    while [[ "$path" != "/" ]]; do
        if [[ -z "${seen[$path]+x}" ]]; then
            dirs+=("$path")
            seen[$path]=1
        fi
        path=$(dirname "$path")
    done
}
add_parent_dirs "$checkout"
add_parent_dirs "$output_dir"
add_parent_dirs "$cache_dir"
add_parent_dirs "$python_root"
add_parent_dirs /usr
add_parent_dirs /lib
add_parent_dirs /lib64
mount_args=()
for dir in "${dirs[@]}"; do
    mount_args+=(--dir "$dir")
done

exec bwrap \
    --die-with-parent \
    --new-session \
    --unshare-user \
    --unshare-pid \
    --unshare-net \
    "${mount_args[@]}" \
    --ro-bind /usr /usr \
    --ro-bind /lib /lib \
    --ro-bind-try /lib64 /lib64 \
    --ro-bind "$python_root" "$python_root" \
    --ro-bind "$checkout" "$checkout" \
    --dev /dev \
    --proc /proc \
    --tmpfs /tmp \
    --tmpfs /run \
    --bind "$output" "$output" \
    --bind "$cache_dir" "$cache_dir" \
    --setenv HOME /tmp/karva-home \
    --setenv PYTEST_ADDOPTS "-o cache_dir=/tmp/pytest-cache" \
    --setenv PYTHONDONTWRITEBYTECODE 1 \
    --chdir "$checkout" \
    -- "$@"
