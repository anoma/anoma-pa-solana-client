//! The transactions of one settlement: one v1 transaction carrying the
//! adapter's `execute` of the transaction when it fits, otherwise the
//! transaction uploaded in chunks and executed from the upload.

use std::collections::BTreeSet;

use anchor::AnchorSerialize;

use solana_instruction::{AccountMeta, Instruction};
use solana_message::v1::{self, TransactionConfig};
use solana_message::{CompileError, Hash};
use solana_pubkey::Pubkey;

use crate::constants::{
    MAX_LOADED_ACCOUNTS_DATA_SIZE_BYTES, SETTLE_COMPUTE_UNIT_LIMIT, SETTLE_HEAP_FRAME_BYTES,
    TXDATA_CHUNK_SIZE, UPLOAD_COMPUTE_UNIT_LIMIT,
};
use crate::external_call::SolanaExternalCall;
use crate::generated::protocol_adapter::accounts::PAStateAccount;
use crate::generated::protocol_adapter::types::{ResourceInstance, Transaction};
use crate::instructions::{
    execute_from_txdata_ix, execute_ix, txdata_close_ix, txdata_init_ix, txdata_write_ix,
    SettlementAccounts,
};
use crate::merkle::{CommitmentTreeState, MerkleError, PADDING_LEAF};
use crate::pda::{
    derive_nullifier_pda, derive_pa_state_pda, derive_root_marker_pda, derive_verifier_router_pdas,
    AdapterVerifier,
};

/// The v1 transaction settings of a settlement transaction: its compute and
/// heap budgets, and the runtime's maximum of loaded account data, which a v1
/// transaction states rather than defaults to.
pub(crate) const SETTLE_TRANSACTION_CONFIG: TransactionConfig = TransactionConfig {
    priority_fee: None,
    compute_unit_limit: Some(SETTLE_COMPUTE_UNIT_LIMIT),
    loaded_accounts_data_size_limit: Some(MAX_LOADED_ACCOUNTS_DATA_SIZE_BYTES),
    heap_size: Some(SETTLE_HEAP_FRAME_BYTES),
};

/// The v1 transaction settings of an upload's init, write and close
/// transactions, each one adapter instruction.
const UPLOAD_TRANSACTION_CONFIG: TransactionConfig = TransactionConfig {
    priority_fee: None,
    compute_unit_limit: Some(UPLOAD_COMPUTE_UNIT_LIMIT),
    loaded_accounts_data_size_limit: Some(MAX_LOADED_ACCOUNTS_DATA_SIZE_BYTES),
    heap_size: None,
};

/// One transaction of a settlement: its instructions and the v1 settings it
/// is sent with.
#[derive(Debug, PartialEq)]
pub struct PlannedTransaction {
    pub instructions: Vec<Instruction>,
    pub config: TransactionConfig,
}

impl PlannedTransaction {
    /// Its v1 message, paid for and signed by `payer`.
    pub fn message(&self, payer: &Pubkey, blockhash: Hash) -> Result<v1::Message, CompileError> {
        v1::Message::try_compile_with_config(payer, &self.instructions, blockhash, self.config)
    }
}

/// The bytes the v1 transaction of `message` takes on the wire: the version
/// byte, the message, then one 64-byte signature per signer. A transaction
/// fits when this is at most `v1::MAX_TRANSACTION_SIZE`.
pub fn transaction_size(message: &v1::Message) -> usize {
    1 + message.size() + 64 * usize::from(message.header.num_required_signatures)
}

/// The index of the first preceding instruction (`CallAccounts::preceding`)
/// in a settlement transaction: the planners place them first.
pub const PRECEDING_START: usize = 0;

/// What a settlement passes the forwarders for their calls.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct CallAccounts {
    /// Each call's CPI segment, in call order: the forwarder program, then
    /// the accounts its instruction takes.
    pub segments: Vec<Vec<AccountMeta>>,
    /// Instructions the settlement transaction carries first, before the
    /// adapter's (an ed25519 signature check, an account a call needs), in the
    /// order the calls' instruction data names them.
    pub preceding: Vec<Instruction>,
}

/// What one settlement needs.
pub struct SettlementRequest<'a> {
    pub pa_program: Pubkey,
    /// Pays for the settlement (and owns the upload, when there is one), and
    /// signs every transaction.
    pub payer: Pubkey,
    /// The transaction the adapter executes (`conversion`, or a fixture's).
    pub transaction: &'a Transaction,
    /// The adapter's state before the settlement.
    pub state: &'a PAStateAccount,
    /// The verifier the adapter build verifies with.
    pub verifier: AdapterVerifier,
    /// The verifier program the router's entry for the build's selector names.
    pub verifier_program: Pubkey,
    /// The external calls' account segments and the instructions that
    /// precede the adapter's.
    pub accounts: CallAccounts,
}

/// The upload a settlement too large for one transaction reads its input
/// from.
#[derive(Debug, PartialEq)]
pub struct Upload {
    /// Creates the upload.
    pub init: PlannedTransaction,
    /// Fill the upload, one chunk each. Each write names its offset, so they
    /// land in any order.
    pub writes: Vec<PlannedTransaction>,
    /// Closes the upload, whatever the settlement's outcome.
    pub close: PlannedTransaction,
}

impl Upload {
    /// The transactions that fill the upload before the settlement: its init,
    /// then its writes.
    pub fn filling(&self) -> impl Iterator<Item = &PlannedTransaction> {
        std::iter::once(&self.init).chain(&self.writes)
    }
}

/// One settlement's transactions.
#[derive(Debug)]
pub struct SettlementPlan {
    /// The upload to fill before `execute` and close after it; `None` when
    /// `execute` carries the transaction itself.
    pub upload: Option<Upload>,
    /// The settlement transaction: the preceding instructions, then the
    /// adapter's `execute` of the transaction, or `execute_from_txdata` of
    /// the upload.
    pub execute: PlannedTransaction,
    /// The root the adapter holds after the settlement; `None` when it creates
    /// nothing and so produces no root.
    pub new_root: Option<[u8; 32]>,
}

impl SettlementPlan {
    /// How many transactions it sends, each signed by the payer alone: the
    /// settlement, and the upload's init, writes and close when it has one.
    pub fn transaction_count(&self) -> usize {
        1 + self
            .upload
            .as_ref()
            .map_or(0, |upload| 2 + upload.writes.len())
    }
}

/// Why a settlement cannot be planned.
#[derive(Debug)]
pub enum PlanError {
    /// The commitments it creates overflow the commitment tree.
    Merkle(MerkleError),
    /// Its transaction cannot be compiled.
    Compile(CompileError),
    /// Its settlement transaction names more accounts than a transaction can
    /// lock.
    TooManyAccounts { accounts: usize },
    /// Its settlement transaction is larger than a transaction, even with the
    /// transaction it executes uploaded.
    TooLarge { bytes: usize },
    /// An external payload of the transaction is no external call.
    ExternalCall(String),
}

impl core::fmt::Display for PlanError {
    fn fmt(&self, f: &mut core::fmt::Formatter<'_>) -> core::fmt::Result {
        match self {
            PlanError::Merkle(e) => write!(f, "the settlement's commitments: {e}"),
            PlanError::Compile(e) => write!(f, "the settlement transaction: {e}"),
            PlanError::TooManyAccounts { accounts } => write!(
                f,
                "the settlement transaction names {accounts} accounts; a transaction locks at most {}",
                v1::MAX_ADDRESSES
            ),
            PlanError::TooLarge { bytes } => write!(
                f,
                "the settlement transaction takes {bytes} bytes with its input uploaded; a transaction takes at most {}",
                v1::MAX_TRANSACTION_SIZE
            ),
            PlanError::ExternalCall(e) => write!(f, "an external payload is no external call: {e}"),
        }
    }
}

impl core::error::Error for PlanError {}

impl From<MerkleError> for PlanError {
    fn from(e: MerkleError) -> Self {
        PlanError::Merkle(e)
    }
}

impl From<CompileError> for PlanError {
    fn from(e: CompileError) -> Self {
        PlanError::Compile(e)
    }
}

/// What every transaction settling one request carries: the adapter's
/// accounts and remaining accounts, the transaction it executes, and the
/// instructions before the adapter's.
struct Settling<'a> {
    pa_program: Pubkey,
    payer: Pubkey,
    accounts: SettlementAccounts,
    /// The root the settlement produces; `None` when it creates nothing.
    new_root: Option<[u8; 32]>,
    transaction: &'a Transaction,
    preceding: Vec<Instruction>,
}

/// The Borsh encoding of `transaction`, what an upload holds.
pub fn encoded(transaction: &Transaction) -> Vec<u8> {
    let mut bytes = Vec::new();
    transaction
        .serialize(&mut bytes)
        .expect("a transaction encodes into memory");
    bytes
}

/// The resources of `transaction`, in its actions' order, each action's in
/// the order it lists them.
fn resources(transaction: &Transaction) -> impl Iterator<Item = &ResourceInstance> {
    transaction
        .actions
        .iter()
        .flat_map(|action| &action.resources)
}

/// The resources a settlement consumes and creates: the consumed resources'
/// nullifiers and the roots their proofs were made against, and the created
/// commitments, each in the transaction's order.
#[derive(Debug, PartialEq, Eq)]
pub struct SettledResources {
    pub nullifiers: Vec<[u8; 32]>,
    pub consumed_roots: Vec<[u8; 32]>,
    pub created: Vec<[u8; 32]>,
}

/// The resources executing `transaction` consumes and creates.
pub fn settled_resources(transaction: &Transaction) -> SettledResources {
    let (consumed, created): (Vec<_>, Vec<_>) =
        resources(transaction).partition(|resource| resource.consumed);
    SettledResources {
        nullifiers: consumed.iter().map(|resource| resource.tag).collect(),
        consumed_roots: consumed
            .iter()
            .map(|resource| resource.commitment_tree_root)
            .collect(),
        created: created.iter().map(|resource| resource.tag).collect(),
    }
}

/// The external calls the adapter runs when it executes `transaction`, in
/// the order it runs them: for each action, its resources' calls in the
/// order the action lists its resources, each resource's in the order its
/// external payload lists them. The proof commits each call; the accounts
/// of its CPI segment are the submitter's to supply.
pub fn external_calls(transaction: &Transaction) -> Result<Vec<SolanaExternalCall>, PlanError> {
    resources(transaction)
        .flat_map(|resource| &resource.app_data.external_payload)
        .map(|payload| {
            SolanaExternalCall::decode(&payload.blob)
                .map_err(|e| PlanError::ExternalCall(e.to_string()))
        })
        .collect()
}

/// What settling `request` carries.
///
/// The settlement's remaining accounts are the nullifier PDAs, then the call
/// segments, then the root marker of every consumed root other than the
/// padding leaf. The adapter accepts its current root without a marker; the
/// marker is passed anyway, so the settlement still lands when another one
/// moves the root first.
fn settling(request: SettlementRequest<'_>) -> Result<Settling<'_>, PlanError> {
    let SettlementRequest {
        pa_program,
        payer,
        transaction,
        state,
        verifier,
        verifier_program,
        accounts:
            CallAccounts {
                segments: call_segments,
                preceding,
            },
    } = request;
    let (pa_state, _) = derive_pa_state_pda(&pa_program);
    let SettledResources {
        nullifiers,
        consumed_roots,
        created,
    } = settled_resources(transaction);

    let new_root = if created.is_empty() {
        None
    } else {
        let mut tree = CommitmentTreeState::from(state);
        for leaf in &created {
            tree.append(*leaf)?;
        }
        Some(tree.root)
    };
    let new_root_marker =
        new_root.map(|root| derive_root_marker_pda(&pa_program, &pa_state, &root).0);

    let mut remaining: Vec<AccountMeta> = nullifiers
        .iter()
        .map(|nf| AccountMeta::new(derive_nullifier_pda(&pa_program, &pa_state, nf).0, false))
        .collect();
    remaining.extend(call_segments.into_iter().flatten());
    let roots: BTreeSet<[u8; 32]> = consumed_roots
        .into_iter()
        .filter(|root| *root != PADDING_LEAF)
        .collect();
    remaining.extend(roots.iter().map(|root| {
        AccountMeta::new_readonly(
            derive_root_marker_pda(&pa_program, &pa_state, root).0,
            false,
        )
    }));

    let (router, verifier_entry) = derive_verifier_router_pdas(&verifier.router, verifier.selector);
    Ok(Settling {
        pa_program,
        payer,
        accounts: SettlementAccounts {
            new_root_marker,
            verifier_router_program: verifier.router,
            router,
            verifier_entry,
            verifier_program,
            remaining_accounts: remaining,
        },
        new_root,
        transaction,
        preceding,
    })
}

/// Refuses a settlement transaction, `message`, that names more accounts
/// than a transaction locks or is larger than a transaction.
fn within_limits(message: &v1::Message) -> Result<(), PlanError> {
    let accounts = message.account_keys.len();
    if accounts > usize::from(v1::MAX_ADDRESSES) {
        return Err(PlanError::TooManyAccounts { accounts });
    }
    let bytes = transaction_size(message);
    if bytes > v1::MAX_TRANSACTION_SIZE {
        return Err(PlanError::TooLarge { bytes });
    }
    Ok(())
}

/// The transactions of one settlement: one v1 transaction carrying the
/// adapter's transaction inline when that fits `v1::MAX_TRANSACTION_SIZE`,
/// otherwise the upload's transactions, of its Borsh encoding, and the
/// execution from the upload. A settlement whose transaction names more
/// accounts than a transaction locks, or is too large even with the
/// adapter's transaction uploaded, is refused.
///
/// `upload_id` tells the payer's concurrent uploads apart, and
/// `expires_slot` is the slot after which the upload may be reclaimed; both
/// are used only when the transaction is uploaded.
pub fn plan_settlement(
    request: SettlementRequest<'_>,
    upload_id: u64,
    expires_slot: u64,
) -> Result<SettlementPlan, PlanError> {
    let s = settling(request)?;
    let mut instructions = s.preceding;
    instructions.push(execute_ix(
        &s.pa_program,
        &s.payer,
        s.transaction,
        s.accounts.clone(),
    ));
    let mut execute = PlannedTransaction {
        instructions,
        config: SETTLE_TRANSACTION_CONFIG,
    };
    // The blockhash is a fixed 32 bytes, so any one gives the size.
    let mut message = execute.message(&s.payer, Hash::default())?;
    let upload = if transaction_size(&message) <= v1::MAX_TRANSACTION_SIZE {
        None
    } else {
        let input = encoded(s.transaction);
        execute.instructions.pop();
        execute.instructions.push(execute_from_txdata_ix(
            &s.pa_program,
            &s.payer,
            upload_id,
            s.accounts,
        ));
        message = execute.message(&s.payer, Hash::default())?;
        let upload_transaction = |ix| PlannedTransaction {
            instructions: vec![ix],
            config: UPLOAD_TRANSACTION_CONFIG,
        };
        Some(Upload {
            init: upload_transaction(txdata_init_ix(
                &s.pa_program,
                &s.payer,
                upload_id,
                input.len() as u32,
                expires_slot,
            )),
            writes: input
                .chunks(TXDATA_CHUNK_SIZE)
                .enumerate()
                .map(|(i, chunk)| {
                    upload_transaction(txdata_write_ix(
                        &s.pa_program,
                        &s.payer,
                        upload_id,
                        (i * TXDATA_CHUNK_SIZE) as u32,
                        chunk,
                    ))
                })
                .collect(),
            close: upload_transaction(txdata_close_ix(
                &s.pa_program,
                &s.payer,
                &s.payer,
                upload_id,
            )),
        })
    };
    within_limits(&message)?;
    Ok(SettlementPlan {
        upload,
        execute,
        new_root: s.new_root,
    })
}

#[cfg(test)]
pub(crate) mod tests {
    use super::*;
    use crate::constants::MOCK_SELECTOR;
    use crate::generated::protocol_adapter::client::args;
    use crate::generated::protocol_adapter::constants::SCHEMA_VERSION;
    use crate::generated::protocol_adapter::types::{
        Action, AppData, DeletionCriterion, Delta, ExpirableBlob,
    };
    use crate::pda::derive_tx_data_pda;
    use anchor::Discriminator;

    fn key(n: u8) -> Pubkey {
        Pubkey::new_from_array([n; 32])
    }

    pub(crate) fn state_with(leaves: &[[u8; 32]]) -> PAStateAccount {
        let tree = CommitmentTreeState::over(leaves).unwrap();
        PAStateAccount {
            schema_version: SCHEMA_VERSION,
            bump: 255,
            owner: key(1),
            kind_tree_root: [0; 32],
            paused: false,
            root: tree.root,
            next_index: tree.next_index,
            current_depth: tree.current_depth,
            frontier: tree.frontier,
            min_expiry_slots: 10,
            max_expiry_slots: 1000,
            denied_consumed_logic_refs: vec![],
            denied_created_logic_refs: vec![],
        }
    }

    /// The verifier the tests' adapter build verifies with: router `key(2)`,
    /// the mock selector.
    pub(crate) const VERIFIER: AdapterVerifier = AdapterVerifier {
        router: Pubkey::new_from_array([2; 32]),
        selector: MOCK_SELECTOR,
    };

    /// The resource a test transaction consumes or creates, by its tag.
    fn resource(consumed: bool, tag: [u8; 32], root: [u8; 32]) -> ResourceInstance {
        ResourceInstance {
            consumed,
            tag,
            logic_ref: [0; 32],
            commitment_tree_root: root,
            app_data: AppData {
                resource_payload: vec![],
                discovery_payload: vec![],
                external_payload: vec![],
                application_payload: vec![],
            },
        }
    }

    /// A transaction of one action consuming a resource for each
    /// `(nullifier, root)` of `consumed` and creating one for each commitment
    /// of `created`, whose delta proof is `padding` bytes: its encoding grows
    /// byte for byte with it.
    fn transaction(
        consumed: &[([u8; 32], [u8; 32])],
        created: &[[u8; 32]],
        padding: usize,
    ) -> Transaction {
        let resources = consumed
            .iter()
            .map(|(nf, root)| resource(true, *nf, *root))
            .chain(created.iter().map(|cm| resource(false, *cm, [0; 32])))
            .collect::<Vec<_>>();
        Transaction {
            actions: if resources.is_empty() {
                vec![]
            } else {
                vec![Action {
                    resources,
                    unit_delta: Delta {
                        x: Default::default(),
                        y: Default::default(),
                    },
                    action_tree_root: [0; 32],
                }]
            },
            delta_proof: vec![1; padding],
            aggregation_proof: vec![],
            kind_tree_root: [0; 32],
        }
    }

    /// A transaction consuming a resource for each of `nullifiers`, at the
    /// padding leaf.
    fn consuming(nullifiers: &[[u8; 32]], padding: usize) -> Transaction {
        let consumed: Vec<_> = nullifiers.iter().map(|nf| (*nf, PADDING_LEAF)).collect();
        transaction(&consumed, &[], padding)
    }

    fn request<'a>(
        state: &'a PAStateAccount,
        transaction: &'a Transaction,
        call_segments: Vec<Vec<AccountMeta>>,
    ) -> SettlementRequest<'a> {
        SettlementRequest {
            pa_program: key(9),
            payer: key(8),
            transaction,
            state,
            verifier: VERIFIER,
            verifier_program: key(6),
            accounts: CallAccounts {
                segments: call_segments,
                preceding: vec![],
            },
        }
    }

    /// What `plan_settlement` returned, briefly.
    fn outcome(result: &Result<SettlementPlan, PlanError>) -> String {
        match result {
            Ok(plan) => format!(
                "a plan with {} upload",
                if plan.upload.is_some() { "an" } else { "no" }
            ),
            Err(e) => e.to_string(),
        }
    }

    /// The adapter's instruction in `plan`'s settlement transaction, and how
    /// many named accounts precede its remaining ones: `execute_from_txdata`
    /// names the upload as well.
    fn execute_instruction(plan: &SettlementPlan) -> (&Instruction, usize) {
        let named = if plan.upload.is_some() { 11 } else { 10 };
        (plan.execute.instructions.last().unwrap(), named)
    }

    /// The size of the inline transaction executing a transaction of nothing
    /// but a `padding`-byte delta proof.
    fn inline_size(state: &PAStateAccount, padding: usize) -> usize {
        let tx = transaction(&[], &[], padding);
        let plan = plan_settlement(request(state, &tx, vec![]), 7, 500).unwrap();
        assert!(plan.upload.is_none(), "{padding} bytes of padding upload");
        transaction_size(&plan.execute.message(&key(8), Hash::default()).unwrap())
    }

    #[test]
    fn the_remaining_accounts_are_nullifiers_then_call_segments_then_root_markers() {
        let leaves = [[3; 32], [4; 32]];
        let earlier_root = CommitmentTreeState::over(&leaves[..1]).unwrap().root;
        let state = state_with(&leaves);
        // The current root, a historical one twice, and the padding leaf.
        let consumed = [
            ([10; 32], state.root),
            ([11; 32], earlier_root),
            ([12; 32], PADDING_LEAF),
            ([13; 32], earlier_root),
        ];
        let segment = vec![
            AccountMeta::new_readonly(key(20), false),
            AccountMeta::new(key(21), false),
        ];
        let (pa_state, _) = derive_pa_state_pda(&key(9));
        let mut expected: Vec<AccountMeta> = consumed
            .iter()
            .map(|(nf, _)| AccountMeta::new(derive_nullifier_pda(&key(9), &pa_state, nf).0, false))
            .collect();
        expected.extend(segment.clone());
        // One marker per distinct root other than the padding leaf, the current root included.
        let mut markers: Vec<[u8; 32]> = vec![state.root, earlier_root];
        markers.sort();
        expected.extend(markers.iter().map(|root| {
            AccountMeta::new_readonly(derive_root_marker_pda(&key(9), &pa_state, root).0, false)
        }));

        // The same remaining accounts whether the transaction is inline or uploaded.
        for padding in [5, v1::MAX_TRANSACTION_SIZE] {
            let tx = transaction(&consumed, &[], padding);
            let plan =
                plan_settlement(request(&state, &tx, vec![segment.clone()]), 7, 500).unwrap();
            let (execute, named) = execute_instruction(&plan);
            assert_eq!(
                execute.accounts[named..],
                expected[..],
                "padding of {padding} bytes"
            );
        }
    }

    #[test]
    fn a_settlement_that_creates_commitments_names_the_marker_of_the_root_it_produces() {
        let state = state_with(&[[3; 32]]);
        let tx = transaction(&[], &[[5; 32], [6; 32]], 5);
        let plan = plan_settlement(request(&state, &tx, vec![]), 7, 500).unwrap();
        let expected_root = CommitmentTreeState::over(&[[3; 32], [5; 32], [6; 32]])
            .unwrap()
            .root;
        assert_eq!(plan.new_root, Some(expected_root));
        let (pa_state, _) = derive_pa_state_pda(&key(9));
        let marker = derive_root_marker_pda(&key(9), &pa_state, &expected_root).0;
        // new_root_marker follows pa_state, the payer and the system program.
        let (execute, _) = execute_instruction(&plan);
        assert_eq!(execute.accounts[3], AccountMeta::new(marker, false));

        let nothing = transaction(&[], &[], 5);
        let none = plan_settlement(request(&state, &nothing, vec![]), 7, 500).unwrap();
        assert_eq!(none.new_root, None);
        // Anchor marks an absent optional account by the program's own address.
        let (execute, _) = execute_instruction(&none);
        assert_eq!(
            execute.accounts[3],
            AccountMeta::new_readonly(key(9), false)
        );
    }

    #[test]
    fn a_settlement_that_fits_one_transaction_carries_its_transaction_inline() {
        let state = state_with(&[]);
        let preceding = Instruction::new_with_bytes(key(30), b"check", vec![]);
        let tx = transaction(&[], &[], 5);
        let mut req = request(&state, &tx, vec![]);
        req.accounts.preceding = vec![preceding.clone()];
        let plan = plan_settlement(req, 7, 500).unwrap();
        assert!(plan.upload.is_none(), "a small transaction uploads");
        assert_eq!(plan.transaction_count(), 1);
        assert_eq!(plan.execute.config, SETTLE_TRANSACTION_CONFIG);
        let instructions = &plan.execute.instructions;
        // The preceding instructions first, then `execute` of the transaction.
        assert_eq!(instructions.len(), 2);
        assert_eq!(instructions[0], preceding);
        let execute = &instructions[1];
        assert_eq!(&execute.data[..8], args::Execute::DISCRIMINATOR);
        assert_eq!(execute.data[8..], encoded(&tx)[..]);
        let router_program = VERIFIER.router;
        let (router, entry) = derive_verifier_router_pdas(&router_program, VERIFIER.selector);
        for k in [router_program, router, entry, key(6)] {
            assert!(
                execute.accounts.iter().any(|a| a.pubkey == k),
                "execute names {k}"
            );
        }
    }

    #[test]
    fn the_largest_inline_transaction_is_the_v1_limit_and_one_byte_more_uploads() {
        let state = state_with(&[]);
        // Each byte of padding adds one byte to the transaction.
        let largest = v1::MAX_TRANSACTION_SIZE - inline_size(&state, 0);
        assert_eq!(inline_size(&state, largest), v1::MAX_TRANSACTION_SIZE);
        let tx = transaction(&[], &[], largest + 1);
        let plan = plan_settlement(request(&state, &tx, vec![]), 7, 500).unwrap();
        assert!(
            plan.upload.is_some(),
            "a transaction one byte over the inline limit is uploaded"
        );
    }

    #[test]
    fn a_settlement_too_large_for_one_transaction_is_uploaded_in_chunks_at_their_offsets() {
        let state = state_with(&[]);
        // A transaction of no actions encodes as the empty action list (4
        // bytes), the delta proof (4 + padding), the aggregation proof (4)
        // and the kind tree root (32).
        let tx = transaction(&[], &[], 2 * TXDATA_CHUNK_SIZE + 5 - 44);
        let input = encoded(&tx);
        assert_eq!(input.len(), 2 * TXDATA_CHUNK_SIZE + 5);
        let preceding = Instruction::new_with_bytes(key(30), b"check", vec![]);
        let mut req = request(&state, &tx, vec![]);
        req.accounts.preceding = vec![preceding.clone()];
        let plan = plan_settlement(req, 7, 500).unwrap();
        // The init, three writes, the settlement and the close.
        assert_eq!(plan.transaction_count(), 6);
        let Some(Upload {
            init,
            writes,
            close,
        }) = plan.upload
        else {
            panic!("a transaction of two chunks settles inline");
        };
        let upload_transaction = |ix| PlannedTransaction {
            instructions: vec![ix],
            config: UPLOAD_TRANSACTION_CONFIG,
        };
        let (tx_data, _) = derive_tx_data_pda(&key(9), &key(8), 7);
        assert_eq!(
            init,
            upload_transaction(txdata_init_ix(&key(9), &key(8), 7, input.len() as u32, 500))
        );
        // Two full chunks, then the 5-byte rest.
        let c = TXDATA_CHUNK_SIZE;
        let expected: Vec<PlannedTransaction> = [(0, c), (c, 2 * c), (2 * c, 2 * c + 5)]
            .iter()
            .map(|&(start, end)| {
                upload_transaction(txdata_write_ix(
                    &key(9),
                    &key(8),
                    7,
                    start as u32,
                    &input[start..end],
                ))
            })
            .collect();
        assert_eq!(writes, expected);
        // The preceding instructions first, then `execute_from_txdata` of the upload.
        assert_eq!(plan.execute.config, SETTLE_TRANSACTION_CONFIG);
        let execute = &plan.execute.instructions;
        assert_eq!(execute.len(), 2);
        assert_eq!(execute[0], preceding);
        assert_eq!(
            &execute[1].data[..8],
            args::ExecuteFromTxdata::DISCRIMINATOR
        );
        assert_eq!(
            execute[1].accounts[1],
            AccountMeta::new_readonly(tx_data, false)
        );
        assert_eq!(
            close,
            upload_transaction(txdata_close_ix(&key(9), &key(8), &key(8), 7))
        );
    }

    /// `n` distinct nullifiers.
    fn nullifiers(n: usize) -> Vec<[u8; 32]> {
        (0..n)
            .map(|i| {
                let mut nf = [0u8; 32];
                nf[..8].copy_from_slice(&(i as u64).to_le_bytes());
                nf
            })
            .collect()
    }

    #[test]
    fn a_settlement_naming_more_accounts_than_a_transaction_locks_is_refused() {
        let state = state_with(&[]);
        let tx = consuming(&nullifiers(usize::from(v1::MAX_ADDRESSES)), 5);
        let result = plan_settlement(request(&state, &tx, vec![]), 7, 500);
        assert!(
            matches!(result, Err(PlanError::TooManyAccounts { accounts }) if accounts > usize::from(v1::MAX_ADDRESSES)),
            "{}",
            outcome(&result)
        );
    }

    #[test]
    fn an_upload_whose_settlement_names_one_account_too_many_is_refused() {
        let state = state_with(&[]);
        // Each nullifier names one account; the padding uploads every one of
        // these transactions, so `execute_from_txdata` names the upload too.
        let uploaded = |n: usize| consuming(&nullifiers(n), v1::MAX_TRANSACTION_SIZE);
        let accounts = |n: usize| {
            let tx = uploaded(n);
            let plan = plan_settlement(request(&state, &tx, vec![]), 7, 500).unwrap();
            assert!(plan.upload.is_some(), "{n} nullifiers settle inline");
            plan.execute
                .message(&key(8), Hash::default())
                .unwrap()
                .account_keys
                .len()
        };
        // Enough nullifiers that the upload's settlement names exactly the
        // most accounts a transaction locks, then one more.
        let n = usize::from(v1::MAX_ADDRESSES) - accounts(0);
        assert_eq!(accounts(n), usize::from(v1::MAX_ADDRESSES));
        let tx = uploaded(n + 1);
        let result = plan_settlement(request(&state, &tx, vec![]), 7, 500);
        assert!(
            matches!(result, Err(PlanError::TooManyAccounts { accounts }) if accounts == usize::from(v1::MAX_ADDRESSES) + 1),
            "an upload whose settlement names {} accounts is planned: {}",
            usize::from(v1::MAX_ADDRESSES) + 1,
            outcome(&result)
        );
    }

    #[test]
    fn a_settlement_transaction_too_large_even_from_an_upload_is_refused() {
        let state = state_with(&[]);
        let tx = transaction(&[], &[], 5);
        // Preceding instructions that alone overflow a transaction.
        let mut req = request(&state, &tx, vec![]);
        req.accounts.preceding = vec![Instruction::new_with_bytes(
            key(30),
            &vec![0u8; v1::MAX_TRANSACTION_SIZE],
            vec![],
        )];
        let result = plan_settlement(req, 7, 500);
        assert!(
            matches!(result, Err(PlanError::TooLarge { bytes }) if bytes > v1::MAX_TRANSACTION_SIZE),
            "a settlement transaction over {} bytes is planned: {}",
            v1::MAX_TRANSACTION_SIZE,
            outcome(&result)
        );
    }

    #[test]
    fn a_full_chunk_is_the_largest_whose_write_transaction_fits() {
        let size = |len: usize| {
            let write = txdata_write_ix(&key(9), &key(8), 7, 0, &vec![0u8; len]);
            let transaction = PlannedTransaction {
                instructions: vec![write],
                config: UPLOAD_TRANSACTION_CONFIG,
            };
            transaction_size(&transaction.message(&key(8), Hash::default()).unwrap())
        };
        assert!(size(TXDATA_CHUNK_SIZE) <= v1::MAX_TRANSACTION_SIZE);
        assert!(size(TXDATA_CHUNK_SIZE + 1) > v1::MAX_TRANSACTION_SIZE);
    }

    #[test]
    fn the_transaction_size_is_the_serialized_message_and_its_signatures() {
        let state = state_with(&[]);
        let tx = transaction(&[], &[], 5);
        let plan = plan_settlement(request(&state, &tx, vec![]), 7, 500).unwrap();
        let message = plan.execute.message(&key(8), Hash::default()).unwrap();
        assert_eq!(
            transaction_size(&message),
            message.serialize().len() + 64 * usize::from(message.header.num_required_signatures)
        );
    }

    #[test]
    fn the_external_calls_are_each_actions_resources_calls_in_list_order() {
        let call = |n: u8| SolanaExternalCall {
            program_id: [n; 32],
            instruction_data: vec![n; n as usize],
            expected_output: vec![1],
            output_mode: crate::external_call::OutputMode::ReturnData,
            num_accounts: n,
        };
        let blob = |bytes: Vec<u8>| ExpirableBlob {
            deletion_criterion: DeletionCriterion::Immediately,
            blob: bytes,
        };
        let mut tx = transaction(&[([2; 32], PADDING_LEAF)], &[[1; 32], [3; 32]], 0);
        let mut second = tx.actions[0].clone();
        tx.actions[0].resources.rotate_right(1);
        assert_eq!(
            tx.actions[0]
                .resources
                .iter()
                .map(|r| r.consumed)
                .collect::<Vec<_>>(),
            [false, true, false],
            "the action lists a created resource, the consumed one, a created one"
        );
        second.resources.truncate(2);
        tx.actions.push(second);
        // Each resource lists its calls in run order; the created resources
        // around the consumed one run before and after it.
        let first = &mut tx.actions[0].resources;
        first[0].app_data.external_payload = vec![blob(call(1).encode()), blob(call(2).encode())];
        first[1].app_data.external_payload = vec![blob(call(3).encode())];
        first[2].app_data.external_payload = vec![blob(call(4).encode())];
        tx.actions[1].resources[1].app_data.external_payload = vec![blob(call(5).encode())];
        let calls = external_calls(&tx).expect("external calls");
        println!("{calls:?}");
        assert_eq!(calls, (1..=5).map(call).collect::<Vec<_>>());

        tx.actions[1].resources[0].app_data.external_payload = vec![blob(vec![0xff; 4])];
        let refused = external_calls(&tx);
        println!("{refused:?}");
        assert!(
            matches!(refused, Err(PlanError::ExternalCall(_))),
            "{refused:?}"
        );
    }
}
