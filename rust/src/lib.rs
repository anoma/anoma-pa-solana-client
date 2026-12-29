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
