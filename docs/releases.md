# Releases

CI runs formatting, Clippy, tests, package builds, a dependency audit, and a disposable Oracle integration test. It builds on branch pushes and pull requests.

The release workflow accepts an existing `vX.Y.Z` or SemVer prerelease tag. The tag must match the Cargo package version. Packaging always uses the commit resolved from that tag.

1. Update the version in `Cargo.toml` and `Cargo.lock` and check the release notes.
2. Commit the version and push it through CI.
3. Create an annotated tag for the verified commit and push the tag.
4. Check the release workflow. Publishing waits on all six packages, the Oracle test, and the security checks. The workflow assembles the packages and `SHA256SUMS` in a draft, attests their provenance, and then publishes them together.

A version with a prerelease suffix is published as a prerelease. To rebuild after a failed run, dispatch **Release** from the tag so GitHub records that tag in the package provenance. For example, run `gh workflow run release.yml --ref v0.2.0-beta.1 -f tag=v0.2.0-beta.1`. A published release's assets are left in place on reruns.

After downloading a package and `SHA256SUMS` from the same release, use your platform's SHA-256 utility to check the listed digest. On Linux, `sha256sum --ignore-missing --check SHA256SUMS` checks the archives present in the current directory. GitHub's CLI can also verify provenance with `gh attestation verify <archive> --repo arthurhoch/sqltools-rust`.
