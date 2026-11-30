//! The conversion of an aggregated ARM transaction into the adapter's
//! `Transaction`, as pa-evm's bindings' `conversion` converts it into
//! pa-evm's: the aggregation instance's actions in pa-evm's types, the delta
//! proof's 65 bytes, and the aggregation proof re-encoded as the seal the
//! verifier router takes.

use std::fmt;

use anoma_rm_risc0::aggregation_instance::{ActionAggregated, AggregationResourceInstance};
use anoma_rm_risc0::logic_instance::{AppData, ExpirableBlob};
use anoma_rm_risc0::proving_system::encode_seal;
use anoma_rm_risc0::transaction::{Delta as ArmDelta, Transaction};
use anoma_rm_risc0::utils::words_to_bytes;
use risc0_zkvm::sha::{Digest, Digestible};
use risc0_zkvm::InnerReceipt;

use crate::constants::MOCK_SELECTOR;
use crate::generated::protocol_adapter::types;
use crate::generated::U256LeBytes;

/// The verifier parameters of a Groth16 receipt that holds a claim digest
/// instead of a proof, as pa-testkit's local prover produces it.
const MOCK_VERIFIER_PARAMETERS: Digest = Digest::new([u32::MAX; 8]);

/// The bytes of the router seal a proof becomes: the selector, then a Groth16
/// proof (a: 64 bytes, b: 128, c: 64).
const ROUTER_SEAL_LEN: usize = 4 + 64 + 128 + 64;

/// Why an ARM transaction has no adapter `Transaction`.
#[derive(Debug, PartialEq, Eq)]
pub enum ConversionError {
    /// The transaction carries no aggregation proof.
    NoAggregation,
    /// The transaction carries the delta witness, not its proof.
    DeltaWitness,
    /// The aggregation proof is not a bincode-encoded risc0 receipt.
    Receipt(String),
    /// arm could not encode the receipt as a seal.
    Seal(String),
}

impl fmt::Display for ConversionError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::NoAggregation => write!(f, "the transaction carries no aggregation proof"),
            Self::DeltaWitness => write!(f, "the transaction carries a delta witness, not a proof"),
            Self::Receipt(e) => write!(f, "the aggregation proof is not a risc0 receipt: {e}"),
            Self::Seal(e) => write!(f, "encoding the seal: {e}"),
        }
    }
}

impl std::error::Error for ConversionError {}

impl From<&ExpirableBlob> for types::ExpirableBlob {
    fn from(blob: &ExpirableBlob) -> Self {
        Self {
            deletion_criterion: match blob.deletion_criterion {
                0 => types::DeletionCriterion::Immediately,
                _ => types::DeletionCriterion::Never,
            },
            blob: words_to_bytes(&blob.blob).to_vec(),
        }
    }
}

impl From<&AppData> for types::AppData {
    fn from(app_data: &AppData) -> Self {
        let blobs = |payload: &[ExpirableBlob]| payload.iter().map(Into::into).collect();
        Self {
            resource_payload: blobs(&app_data.resource_payload),
            discovery_payload: blobs(&app_data.discovery_payload),
            external_payload: blobs(&app_data.external_payload),
            application_payload: blobs(&app_data.application_payload),
        }
    }
}

/// A created resource's commitment tree root is zero, as pa-evm's bindings
/// make it.
impl From<&AggregationResourceInstance> for types::ResourceInstance {
    fn from(resource: &AggregationResourceInstance) -> Self {
        Self {
            consumed: resource.is_consumed(),
            tag: resource.tag().into(),
            logic_ref: resource.logic_ref().into(),
            commitment_tree_root: resource.commitment_tree_root().map_or([0; 32], Into::into),
            app_data: resource.app_data().into(),
        }
    }
}

/// The delta's coordinates are the big-endian integers of their words'
/// bytes, as pa-evm's bindings read them.
impl From<&ActionAggregated> for types::Action {
    fn from(action: &ActionAggregated) -> Self {
        let coordinate = |words: &[u32; 8]| {
            let mut little_endian: [u8; 32] = words_to_bytes(words)
                .try_into()
                .expect("8 words are 32 bytes");
            little_endian.reverse();
            U256LeBytes(little_endian)
        };
        Self {
            resources: action.resource_instances.iter().map(Into::into).collect(),
            unit_delta: types::Delta {
                x: coordinate(&action.delta_x),
                y: coordinate(&action.delta_y),
            },
            action_tree_root: action.action_tree_root.into(),
        }
    }
}

/// The transaction the adapter executes: its aggregation proof re-encoded as
/// the router seal (selector ‖ Groth16 a, b, c), its delta proof's
/// `r ‖ s ‖ v` bytes.
impl TryFrom<Transaction> for types::Transaction {
    type Error = ConversionError;

    fn try_from(tx: Transaction) -> Result<Self, ConversionError> {
        let aggregation = tx
            .aggregation
            .as_ref()
            .ok_or(ConversionError::NoAggregation)?;
        let proof = router_seal(&aggregation.proof)?;
        with_aggregation_proof(&tx, proof)
    }
}

/// `tx` as the adapter would execute it once proven, with a placeholder in
/// place of the router seal: `selector`, the adapter's proof selector, then
/// a zero Groth16 proof. It has the proven transaction's length, as pa-evm's
/// estimates carry a placeholder seal of the real length; whatever proof `tx`
/// carries is replaced.
pub fn placeholder_transaction(
    tx: &Transaction,
    selector: [u8; 4],
) -> Result<types::Transaction, ConversionError> {
    let mut seal = selector.to_vec();
    seal.resize(ROUTER_SEAL_LEN, 0);
    with_aggregation_proof(tx, seal)
}

fn with_aggregation_proof(
    tx: &Transaction,
    aggregation_proof: Vec<u8>,
) -> Result<types::Transaction, ConversionError> {
    let ArmDelta::Proof(delta_proof) = &tx.delta_proof else {
        return Err(ConversionError::DeltaWitness);
    };
    let instance = &tx
        .aggregation
        .as_ref()
        .ok_or(ConversionError::NoAggregation)?
        .instance;
    Ok(types::Transaction {
        actions: instance.actions.iter().map(Into::into).collect(),
        delta_proof: delta_proof.to_bytes().to_vec(),
        aggregation_proof,
        kind_tree_root: instance.kind_tree_root.into(),
    })
}

/// A real Groth16 receipt becomes arm's seal; a receipt holding a claim digest
/// (a dev-mode receipt, or pa-testkit's local proof) becomes the mock seal of
/// that digest, as arm's `encode_seal` re-encodes a receipt for the EVM
/// adapter. Whether the seal proves the transaction's claim is the verifier's
/// to decide.
fn router_seal(proof: &[u8]) -> Result<Vec<u8>, ConversionError> {
    let receipt: InnerReceipt =
        bincode::deserialize(proof).map_err(|e| ConversionError::Receipt(e.to_string()))?;
    let claim = match receipt {
        InnerReceipt::Fake(fake) => fake.claim.digest(),
        InnerReceipt::Groth16(receipt)
            if receipt.verifier_parameters == MOCK_VERIFIER_PARAMETERS =>
        {
            Digest::try_from(receipt.seal.as_slice()).map_err(|_| {
                ConversionError::Receipt(format!(
                    "a mock Groth16 receipt holds a {}-byte claim digest, not 32 bytes",
                    receipt.seal.len()
                ))
            })?
        }
        _ => return encode_seal(proof).map_err(|e| ConversionError::Seal(format!("{e:?}"))),
    };
    Ok(mock_seal(claim))
}

/// The mock seal in the router seal's layout: the mock selector, then a
/// Groth16 proof (a: 64 bytes, b: 128, c: 64) that is zero but for the claim
/// digest at the start of c, where the mock verifier reads it (the adapter
/// negates a before it calls the router).
pub(crate) fn mock_seal(claim: Digest) -> Vec<u8> {
    let mut seal = Vec::with_capacity(ROUTER_SEAL_LEN);
    seal.extend(MOCK_SELECTOR);
    seal.extend([0u8; 64 + 128]);
    seal.extend(claim.as_bytes());
    seal.extend([0u8; 32]);
    seal
}

#[cfg(test)]
pub(crate) mod tests {
    use super::*;
    use anoma_pa_testkit::environment::Prover;
    use anoma_pa_testkit::fixtures::{action, trivial};
    use anoma_pa_testkit::prover::LocalProver;
    use anoma_pa_testkit::witness::ActionWitnesses;
    use anoma_rm_risc0::constants::BATCH_AGGREGATION_VK;
    use anoma_rm_risc0::delta_proof::DeltaWitness;
    use risc0_zkvm::sha::Sha256;
    use risc0_zkvm::{FakeReceipt, MaybePruned, ReceiptClaim};

    /// A resource of a trivial action: consumed, with its seed, or created.
    #[derive(Clone, Copy)]
    enum Trivial {
        Consumed(u8),
        Created,
    }

    /// The witnesses of one action of trivial resources, in `resources`'
    /// order.
    fn trivial_action(resources: &[Trivial]) -> ActionWitnesses {
        action::build(resources.iter().map(|resource| match *resource {
            Trivial::Consumed(seed) => trivial::consumed(seed, trivial::Overrides::default()),
            Trivial::Created => trivial::created(),
        }))
        .expect("trivial action")
    }

    async fn proven(actions: &[ActionWitnesses]) -> Transaction {
        LocalProver
            .prove(&actions.iter().collect::<Vec<_>>())
            .await
            .expect("local proof")
            .into_arm()
    }

    /// A locally proven transaction of one action consuming and creating
    /// `count` resources each.
    pub(crate) async fn proven_trivial_transaction(count: u8) -> Transaction {
        let consumed = (0..count).map(Trivial::Consumed);
        let created = std::iter::repeat_n(Trivial::Created, count.into());
        proven(&[trivial_action(&consumed.chain(created).collect::<Vec<_>>())]).await
    }

    fn claim_of(tx: &Transaction) -> Digest {
        let journal = tx.aggregation.as_ref().unwrap().instance.to_journal();
        ReceiptClaim::ok(
            BATCH_AGGREGATION_VK,
            MaybePruned::Pruned(*risc0_zkvm::sha::Impl::hash_bytes(&journal)),
        )
        .digest()
    }

    /// selector ‖ Groth16 a (64) ‖ b (128) ‖ c (64), the claim digest at the
    /// start of c: the layout written out independently of `mock_seal`.
    fn expected_mock_seal(claim: Digest) -> Vec<u8> {
        let mut seal = vec![0xff; 4];
        seal.extend([0u8; 192]);
        seal.extend(claim.as_bytes());
        seal.extend([0u8; 32]);
        seal
    }

    fn converted(tx: Transaction) -> types::Transaction {
        types::Transaction::try_from(tx).expect("the transaction converts")
    }

    #[tokio::test]
    async fn the_actions_are_the_instances_in_pa_evms_types_in_list_order() {
        use Trivial::{Consumed, Created};
        let tx = proven(&[
            trivial_action(&[Consumed(1), Created]),
            trivial_action(&[Created, Consumed(4), Created, Consumed(6)]),
        ])
        .await;
        let instance = tx.aggregation.as_ref().unwrap().instance.clone();
        let ArmDelta::Proof(delta_proof) = &tx.delta_proof else {
            panic!("a proven transaction carries the delta proof");
        };
        let delta_proof = delta_proof.to_bytes().to_vec();
        let typed = converted(tx);
        println!("{typed:?}");
        assert_eq!(
            typed.kind_tree_root,
            <[u8; 32]>::from(instance.kind_tree_root)
        );
        assert_eq!(
            typed.delta_proof, delta_proof,
            "the delta proof's r ‖ s ‖ v"
        );
        assert_eq!(typed.actions.len(), instance.actions.len());
        for (action, aggregated) in typed.actions.iter().zip(&instance.actions) {
            assert_eq!(
                action.action_tree_root,
                <[u8; 32]>::from(aggregated.action_tree_root)
            );
            let mut x = action.unit_delta.x.0;
            x.reverse();
            assert_eq!(
                x,
                words_to_bytes(&aggregated.delta_x),
                "the x coordinate is the big-endian integer of the words' bytes"
            );
            for (resource, aggregated) in
                action.resources.iter().zip(&aggregated.resource_instances)
            {
                assert_eq!(resource.consumed, aggregated.is_consumed());
                assert_eq!(resource.tag, <[u8; 32]>::from(aggregated.tag()));
                assert_eq!(resource.logic_ref, <[u8; 32]>::from(aggregated.logic_ref()));
                assert_eq!(
                    resource.commitment_tree_root,
                    aggregated
                        .commitment_tree_root()
                        .map_or([0; 32], Into::into),
                    "a created resource's root is zero"
                );
            }
        }
    }

    #[tokio::test]
    async fn a_transaction_without_an_aggregation_or_with_a_delta_witness_does_not_convert() {
        let tx = proven_trivial_transaction(1).await;
        let mut no_aggregation = tx.clone();
        no_aggregation.aggregation = None;
        assert_eq!(
            types::Transaction::try_from(no_aggregation).map(|_| ()),
            Err(ConversionError::NoAggregation)
        );
        let mut witness = tx;
        witness.delta_proof = ArmDelta::Witness(DeltaWitness::from_bytes(&[1; 32]).unwrap());
        assert_eq!(
            types::Transaction::try_from(witness).map(|_| ()),
            Err(ConversionError::DeltaWitness)
        );
    }

    #[tokio::test]
    async fn a_tampered_local_proof_keeps_its_digest_for_the_verifier_to_refuse() {
        let built = trivial_action(&[Trivial::Consumed(1), Trivial::Created]);
        let mut proven = LocalProver.prove(&[&built]).await.expect("local proof");
        let mut tampered = claim_of(proven.as_arm()).as_bytes().to_vec();
        tampered[0] ^= 0xff;
        proven
            .tamper_aggregation_seal()
            .expect("tamper the aggregation seal");
        assert_eq!(
            converted(proven.into_arm()).aggregation_proof,
            expected_mock_seal(Digest::try_from(tampered.as_slice()).unwrap()),
            "the conversion re-encodes the receipt; refusing it is the verifier's job"
        );
    }

    #[tokio::test]
    async fn a_placeholder_transaction_is_the_proven_ones_with_a_zero_proof() {
        let tx = proven_trivial_transaction(1).await;
        let selector = [0x73, 0xc4, 0x57, 0xba];
        let placeholder = placeholder_transaction(&tx, selector).expect("placeholder");
        let mut expected_seal = selector.to_vec();
        expected_seal.extend([0u8; 64 + 128 + 64]);
        assert_eq!(placeholder.aggregation_proof, expected_seal);
        let mut proven = converted(tx);
        assert_eq!(
            proven.aggregation_proof.len(),
            placeholder.aggregation_proof.len(),
            "the placeholder seal is the proven seal's length"
        );
        proven.aggregation_proof = placeholder.aggregation_proof.clone();
        assert_eq!(
            crate::settlement::encoded(&proven),
            crate::settlement::encoded(&placeholder),
            "only the aggregation proof differs"
        );
    }

    #[tokio::test]
    async fn a_pa_testkit_local_proof_becomes_the_mock_router_seal() {
        let tx = proven_trivial_transaction(1).await;
        let claim = claim_of(&tx);
        assert_eq!(converted(tx).aggregation_proof, expected_mock_seal(claim));
    }

    #[tokio::test]
    async fn a_dev_mode_receipt_becomes_the_mock_router_seal_of_its_claim() {
        let mut tx = proven_trivial_transaction(1).await;
        let journal = tx.aggregation.as_ref().unwrap().instance.to_journal();
        let claim = ReceiptClaim::ok(BATCH_AGGREGATION_VK, journal);
        let digest = claim.digest();
        tx.aggregation.as_mut().unwrap().proof =
            bincode::serialize(&InnerReceipt::Fake(FakeReceipt::new(claim))).unwrap();
        assert_eq!(
            converted(tx.clone()).aggregation_proof,
            expected_mock_seal(digest)
        );
        assert_eq!(digest, claim_of(&tx));
    }
}
