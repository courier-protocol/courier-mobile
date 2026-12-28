# Release

Development uses one branch, `main`. A release is a tag `vMAJOR.MINOR.PATCH` on a
commit of `main`. The version is in one place, `Cargo.toml`.

The order of the repositories is: `courier`, then `courier-zephyr` and
`courier-mobile`, then `courier-inspector`, then `dovecave-zephyr-sdk`.

1. Run `scripts/check-refs.sh --strict`. If the reference to
   the core is outdated, write the commit hash and the tag of the new version into
   `courier.ref`.

2. Set the version in `Cargo.toml` and run `cargo check`. Write the section of the
   version in `CHANGELOG.md`.
3. Run `scripts/ci.sh`.
4. Push the commit to `main` and wait for the workflow `ci`.
5. Start the workflow `release` by hand on `main`. It builds and tests all files
   and publishes nothing.

   ```
   gh workflow run release.yml --ref main
   ```

6. Push the tag.

   ```
   git tag -a v0.2.0 -m "Courier Mobile 0.2.0"
   git push <remote> v0.2.0
   ```

   The workflow `release` runs all checks on the tag, attests the files and makes
   a draft of the release. If a job waits too long for a macOS runner, use
   `gh run rerun <run> --failed`.
7. Check the draft. The script loads the files and compares the sums and the
   attestation. Use one of the packages, then publish the draft.

   ```
   scripts/release.sh verify v0.2.0
   gh release edit v0.2.0 --draft=false
   ```

GitHub does not permit a change of a published release or of its tag. To correct
a release, make the next version.
