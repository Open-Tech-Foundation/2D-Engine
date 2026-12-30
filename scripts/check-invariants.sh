#!/usr/bin/env bash
#
# scripts/check-invariants.sh — mechanical gates for the hard invariants in docs/00-rules.md.
#
# Each rule is a pattern that must NOT appear in the given paths. A line may
# opt out by ending with a marker comment, e.g.
#
#     let pool = thread::spawn(...); // ci-allow: I-4 test-only harness
#
# Opt-outs are deliberately ugly and greppable. Adding one is a review event,
# not a fix.

set -uo pipefail

cd "$(dirname "$0")/.."

RED=$'\033[31m'; OFF=$'\033[0m'
if [ ! -t 1 ]; then RED=; OFF=; fi

status=0

# check <id> <message> <extended-regex> <path>...
check() {
    local id=$1 msg=$2 pat=$3; shift 3
    local paths=("$@") existing=()
    local p
    for p in "${paths[@]}"; do [ -e "$p" ] && existing+=("$p"); done
    [ ${#existing[@]} -eq 0 ] && return 0

    # Comment lines are excluded: these gates are about what the code does,
    # and a rule whose own explanation trips it is a rule nobody can document.
    local hits
    hits=$(grep -rHnE --include='*.rs' "$pat" "${existing[@]}" 2>/dev/null \
           | grep -v 'ci-allow:' \
           | grep -vE '^[^:]+:[0-9]+:[[:space:]]*//' || true)
    if [ -n "$hits" ]; then
        printf '%s%s violated%s — %s\n' "$RED" "$id" "$OFF" "$msg"
        printf '%s\n' "$hits" | sed 's/^/    /'
        status=1
    fi
}

SCENE=(otf-2d-engine-scene/src)
GEOM=(otf-2d-engine-geom/src)
COLOR=(otf-2d-engine-color/src)
RASTER=(otf-2d-engine-raster/src)
# The shipped crates. Deliberately enumerated rather than globbed, so the
# test-only crates (-testing, -bench) are not held to invariants that describe
# the engine's public behaviour.
ALL_SRC=(
    otf-2d-engine-geom/src
    otf-2d-engine-color/src
    otf-2d-engine-scene/src
    otf-2d-engine-raster/src
    otf-2d-engine-cpu/src
    otf-2d-engine-cache/src
    otf-2d-engine-draw/src
    otf-2d-engine-svg/src
    otf-2d-engine/src
)

# I-1 — the scene is immutable after encoding. No interior mutability.
check I-1 'no interior mutability in otf-2d-engine-scene' \
    '\b(Cell|RefCell|UnsafeCell|OnceCell|Mutex|RwLock|AtomicU?[0-9]+|AtomicBool)\b' \
    "${SCENE[@]}"

# I-2 — no pointers in the IR. Only u32 handles.
check I-2 'no owning pointers in the scene IR' \
    '\b(Rc|Arc|Box)\s*<' \
    "${SCENE[@]}" "${GEOM[@]}" "${COLOR[@]}"

# I-3 — no stateful graphics context.
# A stateful context's save/restore mutate the context, so match on the
# receiver rather than the bare name — file-I/O helpers called `save` are not
# what this invariant is about.
check I-3 'no save/restore stateful context API' \
    'fn (save|restore)[a-z_]*\s*\(\s*&mut self' \
    "${ALL_SRC[@]}"

# I-4 — 2D-Engine never spawns a thread.
check I-4 'the engine never spawns threads; pools are caller-supplied' \
    '(thread::spawn|std::thread::spawn|rayon::|spawn_blocking)' \
    "${ALL_SRC[@]}"

# Doc 01 §8 / T2.2 — analytic AA only, never supersampling.
check T2.2 'no supersampling path; antialiasing is analytic' \
    '\b(supersampl|super_sampl|msaa|ssaa|SampleGrid)' \
    "${RASTER[@]}"

# docs/00-rules.md I-5 — output does not depend on the processor a program is
# built for. A fused multiply-add keeps an intermediate at higher precision
# than a multiply and an add, so it would.
check I-5 'no FMA; its result differs from a multiply and an add' \
    '\bmul_add\b' \
    "${RASTER[@]}"

# Code Policy §3-4 / D-124 — no intrinsics, no `#[target_feature]`, no
# processor check, and no unsafe code in a shipped crate.
check D-124 'no processor intrinsics or checks; write loops the compiler vectorizes' \
    '(\b(core|std)::arch\b|target_feature|is_[a-z0-9_]+_feature_detected|\bcore::simd\b)' \
    "${ALL_SRC[@]}"
for src in "${ALL_SRC[@]}"; do
    if ! grep -q '^#!\[forbid(unsafe_code)\]' "$src/lib.rs"; then
        printf '%sD-124 violated%s — %s/lib.rs must forbid unsafe code\n' "$RED" "$OFF" "$src"
        status=1
    fi
done

# Doc 01 §4 / T3.2 — strokes are offset curves, never thick polylines.
check T3.2 'strokes are expanded as offset curves, not polylines' \
    '\bpolyline\b' \
    "${RASTER[@]}"

# Doc 01 §4 / T3.3 — dashing is a path transform in stage 3. Binning, strips
# and the fine raster never learn that dashes exist.
check T3.3 'dashing happens in stage 3, never in stages 4-6' \
    '[Dd]ash' \
    otf-2d-engine-raster/src/binning.rs \
    otf-2d-engine-raster/src/strips.rs \
    otf-2d-engine-raster/src/fine \
    otf-2d-engine-raster/src/pixels.rs

# D-63 / TV.6 — source text is carried for vector writers. The raster path
# never reads it, so a run renders the same with text or without.
check TV.6 'the raster path never reads glyph-run source text' \
    '\b(run_text|text_data|cluster_data|SourceText)\b' \
    otf-2d-engine-raster/src \
    otf-2d-engine-cpu/src

# D-76 / TV.7 — overprint is carried for vector writers and ignored when
# rasterizing (simulating it is Q-11), so it renders the same on or off.
check TV.7 'the raster path never reads overprint' \
    '(overprint|OverprintMode|FLAG_OVERPRINT)' \
    otf-2d-engine-raster/src \
    otf-2d-engine-cpu/src

# D-65, D-66 / TV.8 — content tags are carried for vector writers. Stage 2
# lists them apart from the draws, and the raster path never reads them.
check TV.8 'the raster path never reads content tags' \
    '\b(content_tags?|ContentTag|ResolvedTag|BeginTag|EndTag|tag_depth)\b' \
    otf-2d-engine-raster/src \
    otf-2d-engine-cpu/src

# Doc 02 §7–§8 / TV.2 — the vector read interface hands out views, never the
# arena's records, so the encoding can change without breaking a writer.
# Only private fields may name a record, each marked.
check TV.2 'the vector read interface exposes no arena record type' \
    '\b[A-Z][A-Za-z]*(Desc|Rec)\b|\bDrawTag\b' \
    otf-2d-engine-scene/src/vector.rs
if ! grep -q '^#!\[deny(missing_docs)\]' otf-2d-engine-scene/src/vector.rs; then
    printf '%sTV.2 violated%s — the vector read interface must deny missing docs\n' "$RED" "$OFF"
    status=1
fi

# Doc 01 §6 / T1.5 — stage 2 feeds the vector seam, so its output must stay
# resolution-independent. Flattening and its tolerance belong to stage 3.
check T1.5 'stage 2 is resolution-independent; no flattening, no tolerance' \
    '(tolerance|flatten|subdivid|segment_count)' \
    otf-2d-engine-scene/src/resolve.rs

# Doc 01 §8 — fixed-point coordinates were removed by design.
check D-01 'no fixed-point coordinates; f32 vectorises' \
    '\b(Fixed16_16|Fixed24_8|F26Dot6|FixedPoint)\b' \
    "${ALL_SRC[@]}"

# Doc 02 §1 — front-ends are leaves: no core crate depends on one. Checked
# on the manifests, every dependency section included.
for manifest in otf-2d-engine-{geom,color,scene,raster,cache,cpu}/Cargo.toml; do
    hits=$(sed -n '/^\[dependencies\]/,/^\[/p; /^\[build-dependencies\]/,/^\[/p' "$manifest" \
           | grep -nE '^otf-2d-engine-(draw|canvas|svg)\b' || true)
    if [ -n "$hits" ]; then
        printf '%sDoc 02 §1 violated%s — %s depends on a front-end\n' "$RED" "$OFF" "$manifest"
        printf '%s\n' "$hits" | sed 's/^/    /'
        status=1
    fi
done

# Doc 01 §1.1 / D-96 — the SVG writer reads the scene through the public read
# interface only, never the arena's records.
check D-96 'otf-2d-engine-svg reads the scene through the vector read interface only' \
    '\b[A-Z][A-Za-z]*(Desc|Rec)\b|\bDrawTag\b|\brecords::' \
    otf-2d-engine-svg/src

if [ $status -eq 0 ]; then
    echo "     all invariant gates clean"
fi
exit $status
