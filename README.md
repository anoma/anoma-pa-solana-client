# anoma-pa-solana-client

This repository holds the client bindings for the Solana Protocol Adapter. It is the one source for instruction builders, account decoders, PDA helpers, event decoders and constants. It releases them as a Rust crate and as a TypeScript/npm package. The bindings of the SPL token forwarder are in [anoma/anomapay-spl-token-forwarder](https://github.com/anoma/anomapay-spl-token-forwarder) (`crates/client` and `ts/`).

**Status:** The bindings pair with the V2 protocol adapter commit in `PA_COMMIT.txt` (program `2gH5DnTwDLLFk3oYxnbrceSFdTMtvaxQz29x5W8Etmpx`). Anchor's `declare_program!` generates the adapter bindings of the Rust crate from the adapter IDL. [REQUIREMENTS.md](REQUIREMENTS.md) gives the intended surface.

**Releases:** The Rust crate `anoma-pa-solana-bindings` and the npm package `@anomaorg/pa-solana-client` release as `bindings/v*` git tags. The crate goes to crates.io at the version of each tag. The npm package goes to the GitHub release of the tag as the tarball that `npm pack` makes, and consumers install it by its URL. [`RELEASE_CHECKLIST.md`](RELEASE_CHECKLIST.md) gives the steps.

## Layout

| Path | Purpose |
|------|---------|
| `REQUIREMENTS.md` | The authoritative specification of what this package must provide. The implementation follows from it. |
| `rust/` | The Rust crate (`Cargo.toml`, `src/`). This is the Cargo target. |
| `tools/settle-fixture/` | The pairing check. It settles one adapter fixture on a cluster through the builders of the crate. Then it verifies the replayed root and decodes the events of the settlement. |
| `ts/` | The TypeScript/npm package (`package.json`, `src/`). This is the npm target. It is built on `@anchor-lang/core` 2 and its `@solana/kit` types. Addresses are `Address`, instructions are the `Instruction` of kit, the RPC is the `Rpc` of kit, and integers are `bigint`. PDA derivations and instruction builders are async, because the `getProgramDerivedAddress` of kit is async. An instance derives once the addresses that depend only on its program id. `npm test` runs its unit tests. `npm run test:deployed` reads the recorded staging adapter through `HELIUS_DEVNET_URL`. |
| `rust/idls/` | The Anchor IDL files of the programs of the adapter repository. The adapter IDL is the file that the paired commit holds. `declare_program!` generates the Rust bindings from it. |
| `PA_COMMIT.txt` | The `solana-protocol-adapter` commit that this release pairs with. Each release updates it. |

## Integrators

- `anomapay-backend` (Rust) has a Cargo dependency on `rust/`.
- `pay-interface-app` (TypeScript) has an npm dependency on `ts/`.
- `galileo-indexer` (Elixir) reads `rust/idls/*.json` to decode events through its hosted indexing service.

## Pairing check

`tools/settle-fixture` uses the whole client surface against a live adapter. It does these steps:

1. It decodes the state account.
2. It reads the verifier of the build through the getters of the adapter.
3. It plans the settlement with `plan_settlement` (see the list after these steps).
4. It settles the fixture transaction.
5. It asserts that the on-chain root is equal to the replayed root.
6. It decodes the CPI events of the settlement and prints the compute units that the settlement used.

The plan from `plan_settlement` contains:

- One v1 transaction that carries the input when the input fits. Otherwise, the upload of the input.
- The remaining accounts, with the historical-root markers if there are any.
- The predicted new root.

Run the tool against devnet, or against a local validator. To set up a local validator, run these commands from `solana-pa-prototype/` in the adapter repository:

```bash
./scripts/dev.sh validator-deploy                                    # every program loaded at genesis; keeps running
PA_OWNER=<pubkey> ./scripts/dev.sh init --cluster localnet
```

Then settle a fixture:

```bash
cargo run -p settle-fixture -- \
  --url http://127.0.0.1:8899 \
  --keypair ~/.config/solana/id.json \
  --fixture <adapter repo>/solana-pa-prototype/tests/fixtures/batch_groth16.json \
  --pa <the adapter's program id> \
  --call-accounts 3mesRGxMv9wRB1xp7X4uxbf7GwnQC9PpHSJyCzcXwrsf,SysvarC1ock11111111111111111111111111111111
```

`--call-accounts` gives the account segment of one external call. Give it once for each call, in the order of the calls. The committed fixtures of the adapter call the block-time forwarder with the forwarder and the clock sysvar.

Use a fixture that was proven for the deployed build. The proof of a fixture binds the circuit image ids that the deployment was built with.

Each step sends a v1 transaction (SIMD-0385). A v1 transaction is at most 4,096 bytes, and its message header holds its compute budget. The tool prints the wire size of each transaction and the number of accounts that it names.

## Fixtures that check the TypeScript package against the Rust crate

`fixtures/instructions_fixture.json` checks the instruction builders across the two packages. It holds each adapter instruction that the Rust crate builds for fixed inputs. Four of these instructions are larger than 1,000 bytes. `rust/tests/instructions_fixture.rs` and `ts/src/contract.test.ts` build the same instructions and compare them with the fixture. After you change a builder or the IDL, run `cargo test -p anoma-pa-solana-bindings --test instructions_fixture -- --ignored regenerate` to write the fixture again.

`fixtures/events_fixture.json` checks the event decoders across the two packages. To make it again from a settle-fixture run, run `node tools/capture-events-fixture.mjs <rpc url> <signature>...`. The script records these entries:

- The adapter events of the listed transactions, with the values that the `BorshCoder` of @anchor-lang/core decodes from them.
- One encoded entry for each IDL event type that the transactions did not emit.

After an IDL change that keeps the layout of the events, run `node tools/capture-events-fixture.mjs --recorded`. It decodes again the events that the fixture already records. If you give no arguments, the script records no transaction and writes only the encoded entries. Use this for a deployment that has not emitted an event.

## Release coupling

This package pairs with one `solana-protocol-adapter` commit, which `PA_COMMIT.txt` records. A test checks that `rust/idls/protocol_adapter.json` is the IDL in that commit.

When a PA change touches the wire-level contracts in `REQUIREMENTS.md` §3, make a new release here. Pair it with the head commit of the adapter pull request. The merge commit of the adapter keeps that head commit in its history. The adapter merges once, after this release.

The Rust crate and the TS package release together with the same SemVer version.
