#!/bin/sh
# All checks that need no Android SDK, no Java and no phone. scripts/check-kotlin.sh is separate.
. "$(dirname "$0")/common.sh"
cargo fmt --all --check
cargo clippy --quiet --workspace --all-targets -- -D warnings
cargo test --quiet --workspace
# A gateway holds no keys: the core must not contain the security layer.
tree=$(cargo tree --prefix none -p courier-mobile-core -e normal)
if echo "$tree" | grep -E '^(courier-security|lakers|liboscore)'; then
    echo "The core depends on the security layer." >&2
    exit 1
fi
scripts/generate-bindings.sh
if [ "$(uname)" = Darwin ]; then
    scripts/check-swift.sh
    scripts/build-apple.sh
fi
echo "All checks passed."
