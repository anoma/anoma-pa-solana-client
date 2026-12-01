//! The Alchemy RPC URL of a cluster, as pa-evm's bindings' `helpers` give
//! a chain's.

use std::env;

use solana_cluster_type::ClusterType;
use thiserror::Error;
use url::Url;

pub type AlchemyResult<T> = Result<T, AlchemyError>;

#[derive(Error, Debug, Clone)]
pub enum AlchemyError {
    #[error("The alchemy subdomain was not found for this chain.")]
    SubdomainNotFound,
    #[error("The Alchemy API key is not set in the environment.")]
    ApiKeyEnvVarNotSet,
    #[error("The url could not be parsed.")]
    UrlParsingError,
    /// The environment has no key and a `.env` file exists but does not
    /// load; pa-evm's helper ignores this.
    #[error("The .env file could not be loaded: {0}")]
    EnvFileError(String),
}

/// Returns the Alchemy RPC URL for the given cluster, with the
/// `ALCHEMY_API_KEY` of the environment, or of a `.env` file when the
/// environment has none.
pub fn alchemy_url(cluster: &ClusterType) -> AlchemyResult<Url> {
    format!(
        "https://{subdomain}.g.alchemy.com/v2/{api_key}",
        subdomain = alchemy_subdomain(cluster)?,
        api_key = api_key()?
    )
    .parse()
    .map_err(|_| AlchemyError::UrlParsingError)
}

/// `ALCHEMY_API_KEY` from the environment, else from a `.env` file. A
/// missing `.env` file is the normal case; one that does not load fails.
fn api_key() -> AlchemyResult<String> {
    if let Ok(key) = env::var("ALCHEMY_API_KEY") {
        return Ok(key);
    }
    if let Err(error) = dotenvy::dotenv() {
        if !error.not_found() {
            return Err(AlchemyError::EnvFileError(error.to_string()));
        }
    }
    env::var("ALCHEMY_API_KEY").map_err(|_| AlchemyError::ApiKeyEnvVarNotSet)
}

/// Returns the Alchemy subdomain for the given cluster.
pub fn alchemy_subdomain(cluster: &ClusterType) -> AlchemyResult<&'static str> {
    match cluster {
        ClusterType::MainnetBeta => Ok("solana-mainnet"),
        ClusterType::Devnet => Ok("solana-devnet"),
        ClusterType::Testnet | ClusterType::Development => Err(AlchemyError::SubdomainNotFound),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn testnet_and_a_local_cluster_have_no_subdomain() {
        for cluster in [ClusterType::Testnet, ClusterType::Development] {
            let found = alchemy_subdomain(&cluster);
            println!("{cluster:?}: {found:?}");
            assert!(
                matches!(found, Err(AlchemyError::SubdomainNotFound)),
                "{cluster:?}: {found:?}"
            );
        }
    }

    #[test]
    fn the_url_carries_the_subdomain_and_the_environments_key() {
        // SAFETY: this crate's only test that touches the environment.
        unsafe { env::set_var("ALCHEMY_API_KEY", "test-key") };
        let url = alchemy_url(&ClusterType::Devnet);
        println!("{url:?}");
        assert_eq!(
            url.map(String::from).ok().as_deref(),
            Some("https://solana-devnet.g.alchemy.com/v2/test-key")
        );
    }
}
