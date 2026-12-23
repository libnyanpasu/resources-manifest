//! Runs `conformance/signature/`. Signatures are randomized, so sign cases
//! check that a fresh signature verifies rather than comparing its text.

use std::fs;
use std::path::{Path, PathBuf};

use manifest_signature::{PublicKey, Signature, SignatureAlgorithm, SignatureError, verify_sign};
#[cfg(feature = "signing")]
use manifest_signature::{SecretKey, sign};
use serde::Deserialize;
use serde_json::{Value, json};

fn record_case(name: &str) {
    use std::io::Write;
    static LOCK: std::sync::Mutex<()> = std::sync::Mutex::new(());
    if let Some(path) = std::env::var_os("MANIFEST_CONFORMANCE_LIST") {
        let _guard = LOCK.lock().expect("case list lock poisoned");
        let mut file = fs::OpenOptions::new()
            .create(true)
            .append(true)
            .open(path)
            .expect("case list is writable");
        writeln!(file, "{}", serde_json::to_string(name).unwrap()).unwrap();
    }
}

fn root() -> PathBuf {
    Path::new(env!("CARGO_MANIFEST_DIR")).join("../../conformance")
}

#[derive(Deserialize)]
struct Case {
    name: String,
    input: Value,
    expect: Value,
}

fn cases(file: &str) -> Vec<Case> {
    let text = fs::read_to_string(root().join("signature").join(file)).unwrap();
    serde_json::from_str(&text).unwrap()
}

/// Reads `<field>_file` (a path under `conformance/`) or the inline `<field>`.
fn bytes(input: &Value, field: &str) -> Option<Vec<u8>> {
    if let Some(file) = input[format!("{field}_file")].as_str() {
        return Some(fs::read(root().join(file)).unwrap());
    }
    input[field].as_str().map(|text| text.as_bytes().to_vec())
}

fn text(input: &Value, field: &str) -> String {
    String::from_utf8(bytes(input, field).expect("field is present")).unwrap()
}

/// Reads a list of `{ file }` or `{ text }` entries.
fn texts(entries: &Value) -> Vec<String> {
    entries
        .as_array()
        .unwrap()
        .iter()
        .map(|entry| match entry["file"].as_str() {
            Some(file) => fs::read_to_string(root().join(file)).unwrap(),
            None => entry["text"].as_str().unwrap().to_owned(),
        })
        .collect()
}

fn algorithm(input: &Value) -> SignatureAlgorithm {
    serde_json::from_value(input["algorithm"].clone()).unwrap()
}

fn error_value(error: &SignatureError, path: &str) -> Value {
    json!({ "code": error.code(), "path": path, "fields": error.fields() })
}

/// Parses trusted keys as a host does, locating a bad key by its index.
fn trusted(algorithm: SignatureAlgorithm, entries: &Value) -> Result<Vec<PublicKey>, Value> {
    texts(entries)
        .iter()
        .enumerate()
        .map(|(index, text)| {
            PublicKey::parse(algorithm, text)
                .map_err(|error| error_value(&error, &format!("arg.trusted[{index}]")))
        })
        .collect()
}

fn verify(input: &Value) -> Result<(), Value> {
    let algorithm = algorithm(input);
    let trusted = trusted(algorithm, &input["trusted"])?;
    let message = bytes(input, "message").unwrap();
    let signature = Signature::parse(algorithm, &text(input, "signature"))
        .map_err(|error| error_value(&error, error.path()))?;
    verify_sign(&trusted, &message, &signature).map_err(|error| error_value(&error, error.path()))
}

#[cfg(feature = "signing")]
fn sign_and_check(input: &Value) -> Result<(), Value> {
    let algorithm = algorithm(input);
    let passphrase = input["passphrase"].as_str();
    let key = SecretKey::parse(algorithm, &text(input, "secret_key"), passphrase)
        .map_err(|error| error_value(&error, error.path()))?;
    let message = bytes(input, "message").unwrap();
    let signature = sign(&key, &message).map_err(|error| error_value(&error, error.path()))?;
    // The published text parses back and verifies with the matching key.
    let published = Signature::parse(algorithm, &signature.to_text()).unwrap();
    let trusted = trusted(algorithm, &input["verify_with"]).unwrap();
    verify_sign(&trusted, &message, &published).unwrap();
    Ok(())
}

fn run(file: &str, operation: fn(&Value) -> Result<(), Value>) {
    for case in cases(file) {
        let actual = match operation(&case.input) {
            Ok(()) => json!({ "ok": true }),
            Err(error) => json!({ "error": error }),
        };
        assert_eq!(actual, case.expect, "{}", case.name);
        record_case(&case.name);
    }
}

#[test]
fn verify_cases() {
    run("verify.json", verify);
}

#[cfg(feature = "signing")]
#[test]
fn sign_cases() {
    run("sign.json", sign_and_check);
}
