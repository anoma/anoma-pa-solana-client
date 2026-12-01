//! The vendored IDLs, which `declare_program!` generates the client from, are
//! the ones in the adapter commit `PA_COMMIT.txt` names.

use std::process::Command;

const REPO: &str = "repos/anoma/solana-protocol-adapter";

/// Each vendored IDL in `idls/`, and its path in the adapter repository.
const IDLS: [(&str, &str); 2] = [
    (
        "protocol_adapter.json",
        "solana-pa-prototype/idl/protocol_adapter.json",
    ),
    (
        "verifier_router.json",
        "solana-pa-prototype/idls/verifier_router.json",
    ),
];

/// `gh api` of `endpoint`, with `accept` as the media type: its stdout, or a
/// panic naming `what` with gh's stderr.
fn gh_api(endpoint: &str, accept: &str, what: &str) -> Vec<u8> {
    let output = Command::new("gh")
        .args(["api", "-H", &format!("Accept: {accept}"), endpoint])
        .output()
        .unwrap_or_else(|e| panic!("run gh (the GitHub CLI) for {what}: {e}"));
    assert!(
        output.status.success(),
        "{what}: gh api {endpoint} exited with {}: {}",
        output.status,
        String::from_utf8_lossy(&output.stderr)
    );
    output.stdout
}

#[test]
fn the_vendored_idl_is_the_one_at_its_commit() {
    let commit_file = concat!(env!("CARGO_MANIFEST_DIR"), "/../PA_COMMIT.txt");
    let commit = std::fs::read_to_string(commit_file).expect("read PA_COMMIT.txt");
    let commit = commit.trim();
    println!("adapter commit: {commit}");
    assert!(
        commit.len() == 40 && commit.bytes().all(|b| b.is_ascii_hexdigit()),
        "PA_COMMIT.txt must hold a full 40-digit commit id, got {commit:?}"
    );

    gh_api(
        &format!("{REPO}/git/commits/{commit}"),
        "application/vnd.github+json",
        &format!("look up commit {commit} in anoma/solana-protocol-adapter"),
    );
    for (file, path) in IDLS {
        let at_commit = gh_api(
            &format!("{REPO}/contents/{path}?ref={commit}"),
            "application/vnd.github.raw",
            &format!("{path} at {commit}"),
        );
        let vendored = std::fs::read(format!("{}/idls/{file}", env!("CARGO_MANIFEST_DIR")))
            .unwrap_or_else(|e| panic!("read idls/{file}: {e}"));
        println!(
            "{path} at {commit}: {} bytes; idls/{file}: {} bytes",
            at_commit.len(),
            vendored.len()
        );

        let first_difference = at_commit
            .iter()
            .zip(&vendored)
            .position(|(a, b)| a != b)
            .or((at_commit.len() != vendored.len()).then(|| at_commit.len().min(vendored.len())));
        assert_eq!(
            first_difference, None,
            "idls/{file} differs from {path} at {commit} from byte offset {first_difference:?}"
        );
    }
}
