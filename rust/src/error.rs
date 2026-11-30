//! Why an instance could not be made, as pa-evm's bindings' `error`: the
//! instance's own reads fail with `contract::Error`, as alloy's instance
//! calls fail with alloy's `contract::Error`.

use solana_cluster_type::ClusterType;
use solana_rpc_client_api::client_error::Error as ClientError;
use thiserror::Error;

pub type BindingsResult<T> = Result<T, BindingsError>;

#[derive(Error, Debug)]
pub enum BindingsError {
    #[error(
        "The genesis hash returned by the RPC transport is not in the list of known clusters."
    )]
    ChainIdUnknown,
    #[error("The RPC transport returned an error.")]
    RpcTransportError(ClientError),
    #[error(
        "The current protocol adapter version has not been deployed on the provided chain \
         '{0:?}'."
    )]
    UnsupportedChain(ClusterType),
}
