//! Manifest signatures over raw bytes (design §9.1).

use js_sys::Uint8Array;
use manifest_signature::{PublicKey, SecretKey, Signature, SignatureAlgorithm, SignatureError};
use wasm_bindgen::JsCast as _;
use wasm_bindgen::prelude::*;

use crate::bridge::decode;
use crate::error::{error, invalid_input};

/// Signs the bytes of a manifest file with a secret key in its algorithm's
/// text format, such as the contents of a minisign `.key` file. An encrypted
/// key needs its passphrase. Returns the detached signature text to publish
/// beside the file. Signatures are randomized.
#[wasm_bindgen(js_name = sign)]
pub fn sign(
    #[wasm_bindgen(unchecked_param_type = "SignatureAlgorithm")] algorithm: JsValue,
    #[wasm_bindgen(unchecked_param_type = "string")] secret_key: JsValue,
    #[wasm_bindgen(unchecked_param_type = "string | null")] passphrase: JsValue,
    #[wasm_bindgen(unchecked_param_type = "Uint8Array")] message: JsValue,
) -> Result<String, JsValue> {
    let algorithm: SignatureAlgorithm = decode(&algorithm, "arg.algorithm")?;
    let secret_key: String = decode(&secret_key, "arg.secret_key")?;
    let passphrase: Option<String> = decode(&passphrase, "arg.passphrase")?;
    let message = bytes(&message, "arg.message")?;
    let key = SecretKey::parse(algorithm, &secret_key, passphrase.as_deref())
        .map_err(|source| signature_error(&source, source.path()))?;
    let signature = manifest_signature::sign(&key, &message)
        .map_err(|source| signature_error(&source, source.path()))?;
    Ok(signature.to_text())
}

/// Verifies a detached signature over the bytes of a manifest file before
/// they are decoded. Succeeds when a trusted public key with the signature's
/// key ID verifies it, in any order; a key that cannot be parsed is located as
/// `arg.trusted[<i>]`.
#[wasm_bindgen(js_name = verifySign)]
pub fn verify_sign(
    #[wasm_bindgen(unchecked_param_type = "SignatureAlgorithm")] algorithm: JsValue,
    #[wasm_bindgen(unchecked_param_type = "string[]")] trusted: JsValue,
    #[wasm_bindgen(unchecked_param_type = "Uint8Array")] message: JsValue,
    #[wasm_bindgen(unchecked_param_type = "string")] signature: JsValue,
) -> Result<(), JsValue> {
    let algorithm: SignatureAlgorithm = decode(&algorithm, "arg.algorithm")?;
    let trusted: Vec<String> = decode(&trusted, "arg.trusted")?;
    let message = bytes(&message, "arg.message")?;
    let signature: String = decode(&signature, "arg.signature")?;
    let trusted = trusted
        .iter()
        .enumerate()
        .map(|(index, text)| {
            PublicKey::parse(algorithm, text)
                .map_err(|source| signature_error(&source, &format!("arg.trusted[{index}]")))
        })
        .collect::<Result<Vec<_>, _>>()?;
    let signature = Signature::parse(algorithm, &signature)
        .map_err(|source| signature_error(&source, source.path()))?;
    manifest_signature::verify_sign(&trusted, &message, &signature)
        .map_err(|source| signature_error(&source, source.path()))
}

fn bytes(value: &JsValue, path: &str) -> Result<Vec<u8>, JsValue> {
    value
        .dyn_ref::<Uint8Array>()
        .map(Uint8Array::to_vec)
        .ok_or_else(|| invalid_input(path, "expected a Uint8Array"))
}

fn signature_error(source: &SignatureError, path: &str) -> JsValue {
    error(source.code(), path, source, source.fields())
}
