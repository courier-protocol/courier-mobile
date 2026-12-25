# Sourced by the other scripts.
set -eu
cd "$(dirname "$0")/.."
export CARGO_PROFILE_DEV_DEBUG=0
target_dir=${CARGO_TARGET_DIR:-target}
bindings=${COURIER_BINDINGS:-build/bindings}

# generate <crate> <library name>: writes the Swift and Kotlin files of the crate and of the
# crates that it exports again. It needs no Swift or Kotlin compiler.
generate() {
    cargo build --quiet -p "$1"
    case "$(uname)" in Darwin) ext=dylib ;; *) ext=so ;; esac
    rm -rf "$bindings/$1"
    cargo run --quiet -p uniffi-bindgen -- generate --library "$target_dir/debug/lib$2.$ext" \
        --language swift --language kotlin --no-format --out-dir "$bindings/$1"
}
