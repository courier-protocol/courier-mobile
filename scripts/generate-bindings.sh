#!/bin/sh
# Generates the Swift and Kotlin bindings of the core into build/bindings/courier-mobile-core.
. "$(dirname "$0")/common.sh"
generate courier-mobile-core courier_mobile_core

# Every declaration that an app developer or an adapter can use, one per line, without the parts
# that UniFFI generates for itself. A declaration ends when its brackets are closed.
interface() {
    awk '
        /^ *\/\*\*/ { comment = 1 }
        comment && !/\*\// { next }
        comment { sub(/^.*\*\//, ""); comment = 0 }
        joined != "" && /^ *$/ { next }
        joined == "" && !/^ *(public|open) / && !/^    case [a-z]/ { next }
        {
            sub(/ *\{.*$/, ""); sub(/^ +/, joined == "" ? "&" : " "); sub(/ +$/, "")
            joined = joined $0
            open = gsub(/\(/, "(", joined); closed = gsub(/\)/, ")", joined)
            gsub(/\( /, "(", joined); gsub(/ \)/, ")", joined)
            if (open <= closed) { print joined; joined = "" }
        }
    ' "$bindings/courier-mobile-core/courier_mobile_core.swift" |
        grep -vE 'func (lift|lower|read|write|uniffi)|[Hh]andle: NoHandle|NoHandle$|^ *public init|unexpected|rustPanic|errorDescription|case (bufferOverflow|incompleteData|contractVersion|apiChecksum|ok$)'
}
if [ "${1:-}" = --update ]; then
    interface > core/interface.txt
else
    interface | diff -u core/interface.txt - || {
        echo "The interface changed. Update docs/design.md, Section 3, and run: $0 --update" >&2
        exit 1
    }
fi
