# IDL files

This directory holds the Anchor IDL files of the `solana-protocol-adapter` programs. Each file is a byte-for-byte copy of the same file in the adapter commit that `PA_COMMIT.txt` records. The `idl_at_commit` test checks this.

## Files and their source in the adapter repository

| File | Program | Source in the adapter commit |
|------|---------|------------------------------|
| `protocol_adapter.json` | The PA Anchor program (production build) | `solana-pa-prototype/idl/protocol_adapter.json` |
| `verifier_router.json` | The RISC Zero verifier router that the adapter settles through | `solana-pa-prototype/idls/verifier_router.json` |

Copy both files again at each release.

## Why the files are in `rust/idls/`

Anchor's `declare_program!` reads IDLs from an `idls/` directory beside the manifest of the crate. Because the files are in the crate, the crate builds from any location where it is fetched.

## Consumers of the files

- The Rust crate. Its `declare_program!` generates `generated::protocol_adapter` and `generated::verifier_router` from the files. Its `build.rs` generates the `TryFrom<u32>` of the adapter error.
- The TS package. It copies `protocol_adapter.json` into `ts/src/data/` and decodes with the `BorshCoder` of `@anchor-lang/core` over that file. Its deployed test decodes the entry of the verifier router with `verifier_router.json`.
- External integrators that decode events and do not depend on a language package. For example, the Elixir indexer reads these files directly.
