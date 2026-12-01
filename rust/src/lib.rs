//! Client bindings for the Solana Anoma Protocol Adapter.
//!
//! See `REQUIREMENTS.md` at the repository root for the full surface specification.
//! The adapter's id, accounts, events, types, constants, errors and instruction
//! accounts and arguments are generated from its IDL (`generated`); the rest is
//! what the IDL does not describe: settlement planning, the CPI event framing,
//! the PDAs the instructions take as remaining accounts, the Merkle helpers, the
//! conversion of an ARM transaction (`conversion`), RPC submission, the external
//! calls' wire format, the
//! deployment record (`addresses`), and the adapter instance (`contract`), as
//! pa-evm's bindings name them, with its errors (`error`).

pub mod constants;
pub mod external_call;
pub mod merkle;

#[cfg(feature = "solana")]
pub mod accounts;
#[cfg(feature = "solana")]
pub mod addresses;
#[cfg(feature = "rpc")]
pub mod contract;
#[cfg(feature = "arm")]
pub mod conversion;
#[cfg(feature = "rpc")]
pub mod error;
#[cfg(feature = "estimate")]
pub mod estimate;
#[cfg(feature = "solana")]
pub mod events;
#[cfg(feature = "rpc")]
pub mod forwarders;
#[cfg(feature = "solana")]
pub mod generated;
#[cfg(feature = "rpc")]
pub mod helpers;
#[cfg(feature = "solana")]
pub mod instructions;
#[cfg(feature = "solana")]
pub mod pda;
#[cfg(feature = "solana")]
pub mod settlement;
#[cfg(feature = "rpc")]
pub mod submission;

pub use constants::*;
pub use external_call::{OutputMode, SolanaExternalCall};
pub use merkle::{
    depth_for_leaves, hash_two, merkle_path, path_root, zero_hashes, CommitmentTreeState,
    MerkleError, PADDING_LEAF,
};

#[cfg(feature = "solana")]
pub use accounts::{decode_pa_state, StateDecodeError};
#[cfg(feature = "solana")]
pub use events::{cpi_event_discriminator, decode_cpi_event, EventDecodeError};
#[cfg(feature = "solana")]
pub use instructions::{
    deny_logic_refs_ix, execute_from_txdata_ix, execute_ix, initialize_ix, migrate_state_ix,
    pause_ix, renounce_ownership_ix, risc_zero_verifier_paused_ix, risc_zero_verifier_router_ix,
    risc_zero_verifier_selector_ix, set_kind_tree_root_ix, transfer_ownership_ix,
    txdata_close_expired_ix, txdata_close_ix, txdata_extend_ix, txdata_init_ix, txdata_write_ix,
    unpause_ix, update_expiry_config_ix, upgrade_ix, version_ix, SettlementAccounts,
};
#[cfg(feature = "solana")]
pub use pda::{
    derive_event_authority_pda, derive_nullifier_pda, derive_pa_state_pda,
    derive_program_data_address, derive_root_marker_pda, derive_tx_data_pda,
    derive_upgrade_authority_pda, derive_verifier_entry_pda, derive_verifier_router_pdas,
    AdapterVerifier,
};
#[cfg(feature = "solana")]
pub use settlement::{
    external_calls, plan_settlement, settled_resources, transaction_size, PlanError,
    PlannedTransaction, SettledResources, SettlementPlan, SettlementRequest, Upload,
};
