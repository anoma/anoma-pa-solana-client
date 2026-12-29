# `anoma-pa-solana-bindings` — Requirements

This document specifies what the `anoma-pa-solana-bindings` package must provide. The implementation follows from this specification.

The repository ships **two language packages from one source of truth**: a Rust crate (under `rust/`) and a TypeScript/npm package (under `ts/`). Both packages carry the wire-level core: discriminators, PDA helpers, account and event decoders, and constants. Each package adapts the core to the idioms of its language. Both packages build every adapter instruction (§3.3). The two packages release together with the same version.

The Rust crate also has the settlement orchestration (§3.4). The TypeScript package also has the confirmation helper of the frontend.

---

## 1. Purpose

The AnomaPay Solana stack has three integrators:

- the backend (Rust);
- the frontend (TypeScript);
- the event indexer, which decodes the events with the IDL.

Each integrator must call the Solana Protocol Adapter (PA), build settle transactions of the correct shape, decode the PA state and decode Anchor events. The PA owns the wire-level details: Anchor discriminators, PDA seeds, Borsh field layouts, the order of the instruction accounts and the compute-budget minimums. These details change with PA releases.

Without a published bindings package, each integrator must write these details again by hand. Then each PA release needs patches in many repositories, and at least one integrator misses the update each time. This package removes the duplication. The PA primitives are in this package, which has versions in step with the PA, and each integrator imports them.

This package is the Solana counterpart of the EVM bindings `anoma-pa-evm-bindings`. The bindings of the SPL token forwarder are the counterpart of `anomapay-erc20-forwarder-bindings`. They are in [anoma/anomapay-spl-token-forwarder](https://github.com/anoma/anomapay-spl-token-forwarder) (`crates/client` and `ts/`).

---

## 2. Audience and integration

| Integrator | How it depends on this package |
|------------|-------------------------------|
| `anomapay-backend` (Rust) | It adds the Rust crate as a Cargo dependency. It uses the instruction builders, the PA state decoder and the settle-transaction orchestration. |
| `pay-interface-app` (TypeScript) | It adds the npm package as a dependency. It uses the PA state decoder. |
| The event indexer | It decodes Anchor events with the adapter's IDL. It does not link the language packages. |

Each integrator must be able to point its build at one tagged release. A new major version shows a change that is incompatible with the PA.

---

## 3. Functional surface

The package must expose the items below in both Rust and TypeScript. The names are examples. The final names follow the conventions of each language.

### 3.1 Generated bindings

- **Rust.** Anchor's `declare_program!` generates `generated::protocol_adapter` from `rust/idls/protocol_adapter.json`, and `generated::verifier_router` from `rust/idls/verifier_router.json`. The generated code contains:
  - the program id (`ID`);
  - the account types (`accounts::PAStateAccount`, `accounts::TxDataAccount`);
  - the event types (`events::*`);
  - the defined types (`types::*`, with `U256` as its 32 little-endian bytes);
  - the constants (`constants::*`), which include the PDA seeds;
  - the error enum (`error::ProtocolAdapterError`). Its `u32` is the custom program error code that a failed transaction reports. `build.rs` generates its `TryFrom<u32>` from the errors in the IDL;
  - the accounts and arguments of each instruction (`client::accounts`, `client::args`).

  Each instruction, account and event type carries its discriminator (`DISCRIMINATOR`), which comes from the IDL.
- **TypeScript.** The package uses the `BorshCoder` of `@anchor-lang/core` over the IDL that the package ships (`idl`, a copy of `rust/idls/protocol_adapter.json`, §3.12). `coder` encodes and decodes the accounts, events, instructions and types of the adapter, each with its IDL discriminator. `idl.address` is the address of the adapter, and `idlConstant` reads the constants of the IDL.
- The program id is the one that the IDL records. The instruction builders take the address of the deployment that they address, because a build sets that address (`declare_id!` from the environment).

### 3.2 Anchor discriminators

- 8-byte instruction discriminators for each PA instruction that the integrator can call.
- 8-byte event discriminators for each event that the indexer must decode. An event discriminator is the first 8 bytes of `sha256("event:" + signature)`. The signature is the name of the event and its field types in order, as the IDL records them.
- The package reads the discriminators from the IDL. They are not constants typed by hand.

### 3.3 Instruction builders — Protocol Adapter

The package builds each instruction of the adapter IDL:

- `initialize`. The deployer, as the upgrade authority of the program, sets the owner. An `AdapterVerifier` gives the entry of the router for the verifier of the build. `initialize` reads that entry to refuse a paused verifier.
- `txdata_init`
- `txdata_write`. It writes in chunks, and this package ships the constant of the chunk size.
- `txdata_close`
- `execute`. This is `execute(transaction)` of pa-evm, with the transaction in the instruction itself.
- `execute_from_txdata`
- `pause`, `unpause`
- `deny_logic_refs`, `set_kind_tree_root`
- `transfer_ownership`, `renounce_ownership`
- `migrate_state`. The owner runs it once, directly after an upgrade that changes the layout of the state account.
- `upgrade`
- the reads `risc_zero_verifier_paused`, `risc_zero_verifier_router`, `risc_zero_verifier_selector` and `version`

Each builder takes typed inputs. It returns a complete Solana `Instruction` value (Rust) or a `@solana/kit` `Instruction` (TypeScript), with the correct accounts, discriminator and serialized arguments.

In Rust, each builder is a thin function over the generated `client::accounts` and `client::args`. It takes the address of the adapter. It derives each account that this address and the arguments of the instruction determine: the state account, the upload account and the event accounts. The settlement builders take the accounts that each settlement names as `SettlementAccounts`.

### 3.4 Settle transaction orchestration

- **Transaction format.** Each transaction is a v1 transaction (SIMD-0385). A v1 transaction is at most 4,096 bytes, uses no lookup tables, and holds the compute budget in the message header. Each planned transaction (`PlannedTransaction`) carries its instructions and its settings, and compiles its own message. The settings state the limit of loaded account data, because a v1 transaction has no default for it.
- **Planning.** `plan_settlement` plans one settlement. Its inputs are the `Transaction` of the adapter, the state of the adapter, and the account segments of the external calls. Its last input is the instructions that come before the instruction of the adapter, for example the signature checks and account creations of a forwarder. The resources that the settlement touches are those of the transaction (`settled_resources`).
  - If the settlement fits one transaction (`transaction_size` is at most 4,096 bytes), the settlement is that transaction: the preceding instructions, then `execute` of the transaction.
  - Otherwise, the plan uploads the Borsh encoding of the transaction: `txdata_init`, N × `txdata_write`, and `txdata_close` after the settlement. The settlement transaction is then the preceding instructions, then `execute_from_txdata`.
  - The remaining accounts of the settlement come in this order: the nullifier PDAs, then the external-call segments. Then come the root markers of the consumed roots, except the padding leaf.
  - The plan predicts the new root from the frontier that the adapter stores.
  - The plan refuses a settlement whose transaction names more accounts than a transaction can lock (64). It also refuses a settlement that is larger than 4,096 bytes even when its input is uploaded.
- **Conversion** (the `arm` feature, module `conversion`). It is the counterpart of `conversion` in the pa-evm bindings.
  - `TryFrom` converts a proven ARM `Transaction` into the `Transaction` of the adapter. The result uses the types of pa-evm. It holds the actions of the aggregation instance, and a commitment tree root of zero for each created resource. It holds the delta coordinates as integers and the blobs as bytes. It holds the `r ‖ s ‖ v` of the delta proof. It holds the aggregation proof encoded again as the verifier-router seal.
  - `placeholder_transaction` gives the transaction of an estimate. It has no router seal. In its place, it holds the proof selector of the adapter and a zero Groth16 proof, at the length of the proven seal.
  - From the `Transaction` of the adapter, the module `settlement` gives two things. `settled_resources` gives the nullifiers, consumed roots and created commitments that its settlement touches. `external_calls` gives the external calls that it runs, in the order of the adapter. The submitter supplies the CPI accounts of these calls.
- **Submission** (the `rpc` feature). Submission is the same for every application.
  - The client of each forwarder implements `Forwarder`. Its inputs are all calls of a settlement to its program, and the index in the settlement transaction where its preceding instructions start. It returns `CallAccounts`: the CPI segment of each call, and the instructions that must come before the settlement. Some calls name the absolute index of a preceding instruction, for example the signature check of a wrap. Such a call counts that index from the start index.
  - A submitter registers the forwarders that it supports in `Forwarders`. `Forwarders` asks each forwarder once for each settlement, in the order of the first call of each forwarder. It puts the preceding instructions of a forwarder after those of the forwarders before it. It checks each segment against the account count that the proof commits, and against the forwarder program at the start of the segment.
  - `Submission::prepare` takes the adapter as the chain holds it (`DeployedAdapter`, `read_deployed_adapter`). `DeployedAdapter` contains the state of the adapter (`read_adapter_state`) and the verifier that its build verifies with (`read_adapter_verifier`, from its `risc_zero_verifier_router` and `risc_zero_verifier_selector`). It also contains the verifier program that the router names for that verifier (`read_verifier_program`). These reads use a nonblocking `solana-rpc-client`. A missing account gives its own error, not a failed request. `Submission::prepare` then collects the accounts of the calls from the forwarders.
  - `Submission::plan_settlement` plans the settlement.
  - `settlement_failure` reads the `Failure` from the runtime log of a settlement, of an estimate, or of the preflight of a send. It uses the first failure in the log. That failure is the error of the adapter itself, a refusal of the proof by the verifier, or a custom error of another program. A truncated log gives an error, because its first failure line can then belong to another program.
- **Estimate** (the `estimate` feature). It is the counterpart of the pa-evm integrators that run `eth_estimateGas` on `execute` with the code of the verifier overridden.
  - `Submission::estimate` plans the settlement of the unproven transaction (`placeholder_transaction`). It uses the accounts of the cluster from one `getMultipleAccounts` read. The read includes the adapter state, the verifier entry of the router and each account that the settlement names. It also includes the program data of the programs and the sysvars. It repeats the read until one read holds each account that the settlement planned from that read names.
  - It loads the accounts into a LiteSVM with the features that are active on the cluster at that slot. Then it runs the transactions of the settlement, unsigned.
  - It estimates a settlement that is too large for one transaction through the upload that the payer names (`upload_id`, as `plan_settlement` takes it). The compute of the settlement depends on the accounts that it names. Thus the estimate is exact only for the upload that the settlement is sent through.
  - It replaces the verifier program with a builtin that accepts every proof. It holds back the compute of one Groth16 verification from the compute budget of the settlement. It adds that compute to the units that it reports. `groth16_compute_measurements.json` holds a proof for each Groth16 verifier that an adapter can use (risc0 3.1.0 and 3.2.0). The estimate measures that compute on the verifier program of the cluster, with the proof for the selector of the adapter, under the settings of the settlement transaction. These settings include a 256 KiB heap, and the runtime charges for that heap at each invocation.
  - It reports how the settlement ended, as one of three results:
    - executable, with the compute units that its settlement transaction uses;
    - failed (`Failure`);
    - otherwise (a transaction error without a custom error of a program).

### 3.5 PDA derivation

- `derive_pa_state_pda(pa_program)`, `derive_tx_data_pda(pa_program, authority, upload_id)` and `derive_upgrade_authority_pda(pa_program)` use the seeds that the IDL declares (`PA_STATE_SEED`, `TX_DATA_SEED`, `UPGRADE_AUTHORITY_SEED`). The generated client derives no PDA. A test checks each function against the IDL `pda.seeds` of an account that uses it.
- `derive_nullifier_pda(pa_program, pa_state, nullifier)` and `derive_root_marker_pda(pa_program, pa_state, root)` derive the remaining accounts of a settlement, from the `NULLIFIER_SEED` and `ROOT_SEED` of the IDL.
- `derive_event_authority_pda(program)` uses the Anchor seed `["__event_authority"]`.
- `derive_verifier_router_pdas(router_program, selector)` derives the state PDA of the router and one verifier entry. That entry is for the selector that the build of the adapter verifies with (`AdapterVerifier`, whose `entry()` is that entry). `derive_verifier_entry_pda(router_program, selector)` derives only the entry.
- `derive_program_data_address(program)` derives the ProgramData account of the upgradeable loader, which `initialize` checks.
- The TypeScript package derives the PDAs that the IDL gives no seeds for. `deriveNullifierPda` and `deriveRootMarkerPda` use the `NULLIFIER_SEED` and `ROOT_SEED` of the IDL. The others are `deriveEventAuthorityPda`, `deriveVerifierRouterPdas` and `deriveProgramDataAddress`.

### 3.6 Account decoders

- `decode_pa_state(bytes) -> PAStateAccount` decodes the state account of the adapter.
  - In Rust, it first refuses a schema version other than the `SCHEMA_VERSION` of the IDL, because the adapter refuses every instruction on such an account. Then it reads the generated `PAStateAccount` and checks its discriminator.
  - In TypeScript, `coder.accounts.decode("PAStateAccount", data)` decodes it and checks the discriminator. The instance (§3.13) also refuses another schema version.
- The `VerifierEntry` of the verifier router (`selector: [u8; 4]`, `verifier`, `estopped: bool`) gives the verifier program that a settlement passes for the selector of the build. In Rust, it is the generated `verifier_router::accounts::VerifierEntry`, from the router IDL that the adapter repository commits (`solana-pa-prototype/idls/verifier_router.json`).
- The schema comes from the PA repository at the commit that the version of this package tags. When the struct of the PA changes, the next release ships the changed struct.

### 3.7 Event decoders

- The package decodes each Anchor event that the PA emits, as the IDL declares it:
  - `ResourcePayload`, `DiscoveryPayload`, `ExternalPayload`, `ApplicationPayload` — `{ tag: [u8; 32], index: u256, blob: Vec<u8> }`. The index is `U256LeBytes` (its 32 little-endian bytes) in Rust, and the `bigint` of the coder in TypeScript.
  - `ActionExecuted { action_tree_root, nullifiers, consumed_logic_refs, commitments, created_logic_refs }`
  - `TransactionExecuted { transaction_id: [u8; 32] }` — the hash that the delta proof signs: the Keccak-256 of the concatenated action tree roots, then the x and y coordinates of the transaction delta
  - `ForwarderCallExecuted { untrusted_forwarder, input, output }`
  - `CommitmentTreeRootAdded { root }`, `KindTreeRootUpdated { kind_tree_root }`, `LogicRefDenied { logic_ref, consumed }`
  - `Paused { account }`, `Unpaused { account }`
  - `OwnershipTransferred { previous_owner, new_owner }`, `Initialized { version: u64 }`, `Upgraded { implementation_hash: [u8; 32] }`
- The PA emits each event as a self-invocation (Anchor `#[event_cpi]`), never in the program log. The data of one such inner instruction is the 8-byte event tag, then the discriminator, then the Borsh body.
  - **Rust.** The event types are the generated ones. The framing code is hand-written and has no list of events.
    - `cpi_event_discriminator` takes the data of one inner instruction and returns its discriminator. A caller compares it with the `DISCRIMINATOR` of the generated types.
    - `decode_cpi_event::<E>` returns the event `E`, or `None` when the data holds another event. It refuses data without the tag, a body that is not one `E`, and trailing bytes.
  - **TypeScript.** `decodeCpiEvent(data)` checks the tag (`EVENT_IX_TAG`) and decodes the remaining bytes with the coder. It returns the IDL name of the event and its fields under their IDL names. It refuses these inputs with `EventDecodeError`:
    - data without the tag;
    - a discriminator that no IDL event has;
    - a body that does not decode or is too short;
    - bytes after the body.
- The IDL file (`rust/idls/protocol_adapter.json`) lets a consumer do the same decoding in languages other than Rust and TypeScript.

### 3.8 Errors

- The package gives each error that the PA returns, by the custom program error code that a failed transaction reports. That code is the Anchor `6000` plus the number of the error in the `PAError` of the program. The number of a removed error is not used again.
  - In Rust, it is the generated `ProtocolAdapterError`, with `TryFrom<u32>` and `u32::from` for its code.
  - In TypeScript, it is the `errors` of the IDL (`idl.errors`), which `parseIdlErrors` and `translateError` of `@anchor-lang/core` read.
- A test checks the Rust mapping against the names and codes of the IDL. Thus a caller matches errors by type, never by name or log text.

### 3.9 External call construction

- `SolanaExternalCall { program_id: [u8; 32], instruction_data: Vec<u8>, expected_output: Vec<u8>, output_mode: OutputMode, num_accounts: u8 }` is an exact match for the struct in `solana-pa-prototype/programs/solana-pa-prototype/src/types.rs` of the PA.
- `OutputMode = ReturnData`.

### 3.10 Commitment tree primitives

- `hash_two(left: &[u8; 32], right: &[u8; 32]) -> [u8; 32]` is SHA-256 over the concatenation. It matches the `hash_two` of the PA.
- `PADDING_LEAF: [u8; 32]`.
- `zero_hashes()` gives the zero-hash sequence `[H_0, H_1, ..., H_32]`. It has one hash for each level of the deepest tree (`MAX_TREE_DEPTH`, 33), and the package computes it once.
- The `CommitmentTreeState` type holds `{ root, next_index, current_depth, frontier }`. Its method `append(commitment)` adds the commitment and updates the state, `root` included. It returns `Result<(), MerkleError>`, and it refuses the commitment before any change when the tree already holds `MAX_LEAF_COUNT` leaves. The backend uses it to derive the new root-marker PDA of a settlement.

### 3.11 Constants

- `SETTLE_COMPUTE_UNIT_LIMIT` is the number of compute units that the settlement transaction requests (currently 500,000). This package is the source of truth for it.
- `SETTLE_HEAP_FRAME_BYTES` is the heap frame that the settlement transaction requests (currently 262,144). This package is the source of truth for it.
- `UPLOAD_COMPUTE_UNIT_LIMIT` is the number of compute units that the other transactions of an upload request (currently 200,000, the default of the runtime for one instruction).
- `MAX_LOADED_ACCOUNTS_DATA_SIZE_BYTES` is the account data that each transaction can load (64 MiB, the maximum of the runtime).
- `TXDATA_CHUNK_SIZE` is the chunk size for `txdata_write`. It is the largest size whose write transaction fits a v1 transaction (currently 3,856).
- When these values change in the PA, they must change here. The integrator imports them. A PA release without a release of this package is an error in the release process.

### 3.12 IDL files

- `rust/idls/protocol_adapter.json` is the Anchor IDL of the PA program at this version. `rust/idls/verifier_router.json` is the IDL of the verifier router. Both are byte-for-byte copies of the files in the adapter commit in `PA_COMMIT.txt`, and a test checks this. `declare_program!` reads them from the `idls/` directory beside the manifest of the crate.
- Each release copies them from the PA repository again. A consumer that does not use Rust or TypeScript can read the files directly.
- The `copy-data` script of the TS package copies `protocol_adapter.json` and `rust/deployments.json` into `ts/src/data/`, which git ignores. It runs on `npm install` and `npm pack`, and before each build, type check and test. Thus the package ships, and its tests read, the files that the Rust crate is built from.

### 3.13 Deployments and the adapter instance

- **The deployment record.** `rust/deployments.json` records the adapter program of each environment (`staging` on devnet, `production` on mainnet-beta) on each cluster.
  - It identifies each cluster by its CAIP-2 chain id: `solana:` and the first 32 characters of the genesis hash (CAIP-30).
  - Each entry has the slot of the first deployment of the program, or `null` until the program is deployed. An entry with a `null` slot is not a deployment.
  - When the package loads the record, it refuses these errors, and the error names the entry:
    - a chain id that is not the chain id of a known cluster;
    - a program id that does not parse;
    - a cluster that one environment records twice.
- **The module `addresses`** (TypeScript: `addresses.ts`) is the counterpart of `addresses` in pa-evm.
  - `protocol_adapter_address(environment, cluster)` (TypeScript: `protocolAdapterAddress`) gives the program that the environment records on a cluster. The cluster is a `solana-cluster-type` `ClusterType` (TypeScript: `"mainnet-beta" | "testnet" | "devnet"`).
  - `protocol_adapter_deployments_map(environment)` (TypeScript: `protocolAdapterDeploymentsMap`) gives each recorded program by cluster. In Rust, it is a list of pairs, because `ClusterType` implements neither `Hash` nor `Ord`.
  - In Rust, the reader is public, and it reads the record of any program in this format. `DeploymentRecord::parse(json)` gives the record that `json` holds. `of(environment)` gives its deployed programs by cluster, and `address(environment, cluster)` gives the program on one cluster. `clusters()` gives each `ClusterType`. A client uses it to find the cluster behind an RPC by its genesis hash.
- **The module `contract`** (TypeScript: `contract.ts`) is the counterpart of `contract` in pa-evm.
  - `protocol_adapter(rpc, environment)` (TypeScript: `protocolAdapter(rpc, environment)`, over a `@solana/kit` `Rpc`) gives the `ProtocolAdapterInstance` that the environment records on the cluster behind the RPC. It finds the cluster by its genesis hash. It fails with `ChainIdUnknown` when the genesis hash is not the genesis hash of a known cluster. It fails with `UnsupportedChain(cluster)` when the environment records no deployed adapter on that cluster.
  - `ProtocolAdapterInstance::new(address, rpc)` (TypeScript: `new ProtocolAdapterInstance(address, rpc)`) gives the adapter at a given address. `address()` (TypeScript: `address`) gives that address.
  - When the creation of an instance fails, it fails with the `BindingsError` of the module `error` (TypeScript: `error.ts`; Rust: with `BindingsResult<T>`), as in pa-evm. The cases are `ChainIdUnknown`, `RpcTransportError` and `UnsupportedChain`.
  - The reads of an instance fail as the instance calls of alloy fail with the `contract::Error` of alloy. They fail with `contract::Error` (Rust: with `contract::Result<T>`; TypeScript: `ContractError`). The cases are `TransportError`, `AccountMissing`, `Decode` and `Simulation`.
  - The reads have the names of pa-evm, in snake case in Rust and in camel case in TypeScript. The names are `paused`, `riscZeroVerifierPaused`, `RISC_ZERO_VERIFIER_ROUTER`, `RISC_ZERO_VERIFIER_SELECTOR`, `commitmentCount`, `commitmentTreeDepth`, `commitmentTreeCapacity`, `commitmentTreeLeftSiblings`, `commitmentTreeEmptySubtreeRoots`, `latestCommitmentTreeRoot`, `isCommitmentTreeRootHistorical`, `isNullifierContained`, `getKindTreeRoot`, `EMPTY_KIND_TREE_ROOT`, `isLogicRefDenied` and `owner`.
  - The Rust instance also has `get_implementation`, the counterpart of `getImplementation`. It gives the hash of the code that the adapter runs, which is the hash in the `Upgraded` event. `implementation_hash(rpc, program)` gives the hash for any upgradeable program.
  - The instance simulates `riscZeroVerifierPaused`, `RISC_ZERO_VERIFIER_ROUTER` and `RISC_ZERO_VERIFIER_SELECTOR` with a fee payer, as an `eth_call`. The reason is that the build holds the router and the selector, as the implementation of pa-evm holds its immutables.
  - In TypeScript, these values are `bigint`:
    - the u64 reads (`commitmentCount`, `commitmentTreeCapacity`);
    - the u64 arguments of the builders;
    - the integers of the events that `decodeCpiEvent` returns. Each address is a `@solana/kit` `Address`.
  - In both languages, the instance builds the instructions of the adapter at its address (`initialize_ix` / `initializeIx` and the others). In TypeScript, each builder uses `coder.instruction.encode`, with its accounts in the order of the IDL and with the flags of the IDL. Both packages check their builders against `fixtures/instructions_fixture.json`. That file holds the bytes and accounts that the builders of the Rust crate make for fixed inputs.
- **The module `helpers`** (Rust, the `rpc` feature) is the counterpart of `helpers` in pa-evm.
  - `alchemy_url(cluster)` gives the Alchemy RPC URL of a cluster, with the `ALCHEMY_API_KEY` of the environment. If the environment does not have the key, it loads a `.env` file.
  - `alchemy_subdomain(cluster)` gives `solana-mainnet` or `solana-devnet`.
  - They fail with `AlchemyError`. It has the three cases of pa-evm, and `EnvFileError` for a `.env` file that does not load.

---

## 4. Non-functional requirements

### 4.1 Versioning

- Use SemVer. Increase the major version for each PA change that is incompatible on the wire.
- The version of the Rust crate and the version of the TS package must be the same in each release.
- Git tags have the form `bindings/vMAJOR.MINOR.PATCH`.
- The Rust crate goes to crates.io at the version of the tag, and Rust consumers depend on it there.
- The npm package goes to no registry. The release workflow runs `npm pack` and attaches the tarball to the GitHub release of the tag. Its consumers install that tarball by its URL.

### 4.2 Source-of-truth coupling to the PA

- This package pairs with one PA commit. `PA_COMMIT.txt` records the commit, and the adapter IDL is the IDL in that commit.
- A PA security or feature release that changes anything in §3 starts a new release of this package against the changed PA commit.
- The package does not follow the `main` branch of the PA. Its releases are explicit, tagged and reviewed.

### 4.3 Generation vs hand-writing

- Generate everything that Anchor can generate (instruction discriminators, account decoders, types from the IDL). Do not type it by hand.
- You can write code by hand for orchestration (the assembly of settle transactions), helpers, and constants that the IDL does not express.
- Each piece of hand-written code that copies an on-chain shape must have a round-trip test against the on-chain serializer.

### 4.4 Testing

- Unit tests for each PDA derivation, each account decoder and each instruction builder.
- Integration tests: a local validator with the PA deployed, which settles transactions from end to end with the helpers of this package. The test must fail with a clear error if the package and the PA disagree on any wire-level detail.
- CI runs the Rust and TS tests against the same pinned PA commit on each push.

### 4.5 Documentation

- Each exported function has a doc comment or TSDoc. It explains the purpose of the function and the PA invariant that the function enforces.
- Release notes for each release, as pa-evm has. The release workflow writes them: GitHub generates the list of the pull requests that the release contains.

---

## 5. Out of scope

These items are **not** in this package, even if it is convenient to put them in it:

- **Proof generation.** The backend sends proof jobs to the AnomaPay workers queue.
- **Sending transactions.** Signing and retry logic belong to the integrator. The `rpc` feature only reads accounts and simulates reads, through `solana-rpc-client`. The `estimate` feature runs settlements locally. An integrator with another RPC client uses the planners without the `rpc` feature.
- **Confirming transactions in Rust.** The Rust crate does not confirm transactions. The TypeScript package has one confirmation helper for the frontend, `confirmTransactionWithBlockhash`. It polls the signature status and fails when the blockhash expires first.
- **Wallet integration.** The use of `@solana/wallet-adapter`, behavior specific to Phantom, and the wallet UI belong to the frontend.
- **Indexer sync mechanics.** Cursor management, rate-limit handling and the choice of hosted indexer belong to the indexer. This package supplies only the IDL.
- **Merkle tree replay.** The backend replays the commitment tree of the PA to derive the next root-marker PDA. This package supplies `hash_two`, `PADDING_LEAF` and `CommitmentTreeState` as primitives. The backend decides how to *use* them: when to replay, and how to coordinate concurrent submissions.

---

## 6. Release process

1. **Trigger.** A PA pull request changes an item in §3.
2. **Pin update.** Set `PA_COMMIT.txt` in this repository to the head commit of that pull request. The adapter merges the pull request with a merge commit after this release, so the commit stays in its history.
3. **Regenerate.** Copy the adapter IDL at that commit to `rust/idls/protocol_adapter.json`. `declare_program!` generates the Rust bindings again from it. Review the hand-written items against the changed PA source.
4. **Test.** Get a full CI pass: unit, round-trip and integration tests against the changed PA commit.
5. **Tag.** Make a SemVer release. Increase the major version for changes that are incompatible on the wire.
6. **Notify integrators.** Send a release notification to the maintainers of the backend, the frontend and the indexer. Include the link to the release notes and a summary of the fields and values that changed.

Integrators update their dependency when they choose. The release of this package is the one event that coordinates the change. Thus integrators do not need to follow patches across many repositories and teams.

---

## 7. Design questions

Question 1 is open. The other questions are resolved.

1. **Maintainer.** Does the PA team own this package directly, or does it share the package with the integrator teams? Recommendation: the PA team owns it, because it has the source of truth for each contract in §3. Integrators add the helpers that they need through pull requests.
2. **Generated and hand-written items.** Resolved: `declare_program!` generates the bindings from the IDL (§3.1), and `decode_pa_state` reads the generated `PAStateAccount`. §4.3 states which items are hand-written.
3. **Workspace organization.** Resolved: `rust/` is a single crate. The Cargo workspace holds that crate and `tools/settle-fixture`. A workspace of sub-crates (`pa-instructions`, `pa-accounts` and others) would let the indexer depend only on the subset for event decoding. Split the crate only if a real consumer gets an advantage from it.
4. **TS package name.** Resolved: `@anomaorg/pa-solana-client`. This is the scope that the organization publishes under (`@anomaorg/anoma-app-sdk`, `@anomaorg/arm-bindings`).
5. **Anchor version compatibility.** Resolved: each release pins one Anchor version for each language. The Rust crate uses `anchor-lang` 1.2.2, and the TS package uses `@anchor-lang/core` 2.
6. **Solana SDK version.** Resolved: the crate does not depend on `solana-sdk`. It depends on the component crates of the Solana SDK, for example `solana-pubkey` 3 and `solana-message` 4. Only the `settle-fixture` tool uses `solana-sdk` (version 4).
7. **CI for cross-package consistency.** Resolved: `fixtures/instructions_fixture.json` and `fixtures/events_fixture.json` hold the bytes that the Rust crate makes. The tests of both packages check their instruction builders and event decoders against these fixtures.
8. **License.** Resolved: MIT, as the pa-evm bindings. The crate and the npm package each ship the license text (`rust/LICENSE`, `ts/LICENSE`).

---

## 8. Initial scope for v0.1

Version 0.1 was the smallest useful version. It had to contain these items so that integrators could start to use the package:

- The program ID constant of the PA (with devnet as the default).
- The instruction discriminators of the four PA instructions.
- The PDA derivation helpers for the PDAs in §3.5.
- The cursor-based `decode_pa_state` decoder.
- The `SolanaExternalCall` type and the `OutputMode` enum.
- The constants in §3.11.
- The IDL files in `rust/idls/`.
- A basic README that points to this REQUIREMENTS.md.

These items were for v0.2 or later:

- the full settle-transaction orchestrator;
- the commitment-tree replay primitives;
- the full set of event decoders, with dispatch on log lines.

---

## 9. Acceptance criteria for v0.1

- `anomapay-backend` can replace its inline PA instruction builders and PDA derivation code with imports from this crate, with no change in behavior.
- `pay-interface-app` can replace its inline PA state decoder with imports from this package.
- Both packages give output that is byte-identical to the output of the existing inline implementations on a fixed test vector.
- All §4.4 tests pass in CI against the pinned PA commit.
