# Release checklist

Release the Rust crate `anoma-pa-solana-bindings` and the npm package `@anomaorg/pa-solana-client` together, at one version, as one git tag on `main`. Each release pairs with one adapter tag.

The two packages go to different places:

- The crate goes to crates.io at the release version.
- The npm package goes to no registry. When you push the tag, the release workflow (`.github/workflows/release.yml`) runs `npm pack` and attaches the tarball to the GitHub release of the tag. Consumers install that tarball by its URL. The workflow also writes the release notes: GitHub generates the list of the pull requests since the previous release, as for the releases of pa-evm.

## Steps

1. On the branch to release, set the same version in `Cargo.toml` (`[workspace.package]`), `ts/package.json` and `ts/package-lock.json`.
2. Write the adapter commit of the release in `PA_COMMIT.txt`. Use the head commit of the adapter pull request. That pull request merges after this release.
3. Copy two files from the adapter at that commit to `rust/idls/`: `solana-pa-prototype/idl/protocol_adapter.json` and `solana-pa-prototype/idls/verifier_router.json`. The `idl_at_commit` test checks that the bytes are the same.
4. Run `cargo publish --dry-run -p anoma-pa-solana-bindings`. It builds the crate only from its packaged files, as crates.io will serve it. Then run `rust/consumer-check.sh`. It builds the packaged crate from an empty project without a lock file, as a new consumer does. The release-readiness job of CI checks that the versions in `Cargo.toml` and `ts/package.json` agree.
5. Merge into `main`. Tag the merge commit `bindings/vMAJOR.MINOR.PATCH`, as pa-evm tags its bindings.
6. From the tagged commit, run `cargo publish -p anoma-pa-solana-bindings`. Rust consumers depend on the published version:

   ```toml
   anoma-pa-solana-bindings = "MAJOR.MINOR.PATCH"
   ```
