#!/usr/bin/env bash
# Verify that no published crate needs a sibling on crates.io before it is
# ready to publish.
#
# A dev-dependency with a version stays in the published manifest, so
# crates.io must already hold it, yet release tools order crates by their
# normal dependencies only. A versioned dev-dependency on a workspace crate
# that is not also a normal dependency can therefore fail mid-release (it did:
# draw's dev-dependency on cpu, 2026-12-15). Such a dev-dependency must be
# path-only, which cargo drops on publish.
#
# `cargo publish --dry-run` over several crates at once cannot catch this: it
# stands in local packages for siblings that are not on crates.io yet.
set -euo pipefail

cd "$(dirname "$0")/.."
status=0

# The `[dependencies]` or `[dev-dependencies]` table of a manifest.
table() {
    awk -v want="[$2]" '/^\[/ { on = ($0 == want) } on' "$1"
}

for manifest in otf-2d-engine*/Cargo.toml; do
    grep -q '^publish = false' "$manifest" && continue
    crate="$(sed -n 's/^name = "\(.*\)"$/\1/p' "$manifest" | head -n 1)"
    ok=1
    normal="$(table "$manifest" dependencies | grep -o '^otf-2d-engine[a-z-]*' || true)"
    while read -r line; do
        dep="$(grep -o '^otf-2d-engine[a-z-]*' <<<"$line")"
        # Path-only: dropped on publish.
        if ! grep -q 'workspace = true\|\.workspace\|version' <<<"$line"; then
            continue
        fi
        # The workspace entry decides when it is inherited.
        if grep -q 'workspace' <<<"$line" &&
            ! grep -q "^$dep = {.*version" Cargo.toml; then
            continue
        fi
        if ! grep -qx "$dep" <<<"$normal"; then
            echo "✗ $crate: dev-dependency $dep carries a version; make it path-only" >&2
            ok=0
            status=1
        fi
    done < <(table "$manifest" dev-dependencies | grep '^otf-2d-engine' || true)
    if [ "$ok" -eq 1 ]; then echo "✓ $crate"; fi
done

exit "$status"
