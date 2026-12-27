#!/bin/sh
# Completes the files of a release: licences, source, SBOM and sums.
#
#   scripts/package-release.sh <files of package-apple.sh and package-android.sh> <output directory>
#
# Needs cargo-cyclonedx, cargo-about and the core beside this repository.
set -eu
cd "$(dirname "$0")/.."
in=$(cd "${1:?directory}" && pwd)
mkdir -p "${2:?output directory}"
out=$(cd "$2" && pwd)
version=$(scripts/release.sh version)
cp "$in"/*.zip "$out/"
git archive --prefix="courier-mobile-$version/" -o "$out/courier-mobile-$version-source.tar.gz" HEAD
cargo about generate --locked -m core/Cargo.toml about.hbs \
    >"$out/courier-mobile-$version-THIRD-PARTY.txt"
for system in apple:aarch64-apple-ios android:aarch64-linux-android; do
    cargo cyclonedx --quiet --manifest-path core/Cargo.toml --format json --spec-version 1.5 \
        --no-build-deps --override-filename release-sbom --target "${system#*:}"
    list=/dev/null
    [ "${system%:*}" != android ] || list=$in/android-dependencies.txt
    python3 - "$list" "$(cd .. && pwd)" <<'P' >"$out/courier-mobile-$version-${system%:*}.cdx.json"
import json, sys
# Without the directory of the build, and with the Java libraries.
bom = json.loads(open("core/release-sbom.json").read().replace("file://" + sys.argv[2], "file:///src"))
for line in open(sys.argv[1]):
    group, name, version = line.split()[0].split(":")
    purl = f"pkg:maven/{group}/{name}@{version}"
    bom["components"].append({"type": "library", "group": group, "name": name,
                              "version": version, "purl": purl, "bom-ref": purl})
json.dump(bom, sys.stdout, indent=2)
P
    find . -name release-sbom.json -not -path './target/*' -delete
done
(cd "$out" && sha256sum -- * >"$in/SHA256SUMS" && mv "$in/SHA256SUMS" .)
scripts/release.sh notes "v$version" >"$out/NOTES.md"
cat "$out/SHA256SUMS"
