//! Signing and verification of published manifest bytes (design §9.1).
//!
//! The signature covers the raw bytes of a published manifest file and is
//! published beside it as a detached signature. Callers choose an algorithm
//! and supply keys and signatures in that algorithm's standard text formats;
//! the implementation behind an algorithm stays private to this crate. The
//! crate does no IO: hosts read key material and signatures and pass them in.

use std::error::Error as StdError;
use std::fmt;
use std::io::Cursor;

use ct_codecs::{Base64, Decoder as _};
use serde::{Deserialize, Serialize};
use serde_json::{Value, json};
use snafu::{IntoError as _, ResultExt as _, Snafu};
use specta::Type;

/// Comments written into every signature. The trusted comment is covered by
/// the signature; neither carries information a verifier relies on.
const TRUSTED_COMMENT: &str = "resources manifest";
const UNTRUSTED_COMMENT: &str = "signature from manifest-signature";

/// A signature scheme. Each key and signature remembers its algorithm.
#[derive(
    Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize, Type, strum::IntoStaticStr,
)]
#[non_exhaustive]
#[strum(serialize_all = "lowercase")]
pub enum SignatureAlgorithm {
    #[serde(rename = "minisign")]
    Minisign,
}

impl SignatureAlgorithm {
    #[must_use]
    pub fn as_str(self) -> &'static str {
        self.into()
    }
}

/// A public key trusted to verify signatures.
#[derive(Debug, Clone)]
pub struct PublicKey {
    inner: minisign::PublicKey,
}

impl PublicKey {
    /// Parses a public key: for minisign, the contents of a `.pub` file or
    /// its bare base64 line.
    ///
    /// # Errors
    ///
    /// `signature.invalid_public_key` when the text is not a public key.
    pub fn parse(algorithm: SignatureAlgorithm, text: &str) -> Result<Self, SignatureError> {
        match algorithm {
            SignatureAlgorithm::Minisign => {
                let text = text.trim();
                let parsed = if text.lines().count() == 1 {
                    minisign::PublicKey::from_base64(text)
                } else {
                    minisign::PublicKeyBox::from_string(text)
                        .and_then(minisign::PublicKeyBox::into_public_key)
                };
                let inner = parsed.boxed().context(ParsePublicKeySnafu)?;
                Ok(Self { inner })
            }
        }
    }

    #[must_use]
    pub fn algorithm(&self) -> SignatureAlgorithm {
        SignatureAlgorithm::Minisign
    }
}

/// A secret key, decrypted and ready to sign.
pub struct SecretKey {
    inner: minisign::SecretKey,
}

impl fmt::Debug for SecretKey {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        formatter.debug_struct("SecretKey").finish_non_exhaustive()
    }
}

impl SecretKey {
    /// Parses a secret key: for minisign, the contents of a `.key` file. An
    /// encrypted key needs its passphrase; an unencrypted key takes none. The
    /// passphrase is never read interactively.
    ///
    /// # Errors
    ///
    /// `signature.invalid_secret_key` for malformed text,
    /// `signature.passphrase_required` for an encrypted key without a
    /// passphrase, `signature.unexpected_passphrase` for an unencrypted key
    /// with one, and `signature.wrong_passphrase` when decryption fails.
    pub fn parse(
        algorithm: SignatureAlgorithm,
        text: &str,
        passphrase: Option<&str>,
    ) -> Result<Self, SignatureError> {
        match algorithm {
            SignatureAlgorithm::Minisign => {
                let key_box = minisign::SecretKeyBox::from_string(text)
                    .boxed()
                    .context(ParseSecretKeySnafu)?;
                // Decide encryption from the key itself: minisign prompts on a
                // terminal when an encrypted key comes without a passphrase.
                let decoded = text
                    .lines()
                    .nth(1)
                    .and_then(|line| Base64::decode_to_vec(line.trim(), None).ok())
                    .and_then(|bytes| minisign::SecretKey::from_bytes(&bytes).ok())
                    .ok_or_else(|| ParseSecretKeySnafu.into_error(malformed()))?;
                let inner = match (decoded.is_encrypted(), passphrase) {
                    (true, None) => return RequirePassphraseSnafu.fail(),
                    (false, Some(_)) => return RejectPassphraseSnafu.fail(),
                    // The minisign tool leaves the checksum of an unencrypted
                    // key zeroed, which the crate's box parser rejects. A
                    // damaged key only makes signatures that do not verify.
                    (false, None) => decoded,
                    (true, Some(passphrase)) => {
                        minisign::SecretKey::from_box(key_box, Some(passphrase.to_owned()))
                            .map_err(|error| match error.kind() {
                                // The decrypted checksum does not match.
                                minisign::ErrorKind::Verify => {
                                    DecryptSecretKeySnafu.into_error(Box::new(error))
                                }
                                _ => ParseSecretKeySnafu.into_error(Box::new(error)),
                            })?
                    }
                };
                Ok(Self { inner })
            }
        }
    }

    #[must_use]
    pub fn algorithm(&self) -> SignatureAlgorithm {
        SignatureAlgorithm::Minisign
    }
}

/// A detached signature.
#[derive(Clone)]
pub struct Signature {
    inner: minisign::SignatureBox,
}

impl fmt::Debug for Signature {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        formatter
            .debug_struct("Signature")
            .field("text", &self.to_text())
            .finish()
    }
}

impl Signature {
    /// Parses a signature: for minisign, the contents of a `.minisig` file.
    ///
    /// # Errors
    ///
    /// `signature.invalid_signature` when the text is not a signature.
    pub fn parse(algorithm: SignatureAlgorithm, text: &str) -> Result<Self, SignatureError> {
        match algorithm {
            SignatureAlgorithm::Minisign => {
                let inner = minisign::SignatureBox::from_string(text)
                    .boxed()
                    .context(ParseSignatureSnafu)?;
                Ok(Self { inner })
            }
        }
    }

    #[must_use]
    pub fn algorithm(&self) -> SignatureAlgorithm {
        SignatureAlgorithm::Minisign
    }

    /// The signature in its algorithm's text format, ready to publish.
    #[must_use]
    pub fn to_text(&self) -> String {
        self.inner.to_string()
    }
}

/// Signs `message`. Signatures are randomized: signing the same message twice
/// gives different signatures that both verify.
///
/// # Errors
///
/// `signature.sign_failed` when no randomness is available.
pub fn sign(key: &SecretKey, message: &[u8]) -> Result<Signature, SignatureError> {
    let inner = minisign::sign(
        None,
        &key.inner,
        Cursor::new(message),
        Some(TRUSTED_COMMENT),
        Some(UNTRUSTED_COMMENT),
    )
    .boxed()
    .context(SignSnafu)?;
    Ok(Signature { inner })
}

/// Verifies `signature` over `message` against the trusted keys. It succeeds
/// when a trusted key with the signature's key ID verifies both the signature
/// and its trusted comment, regardless of the keys' order, so overlapping keys
/// can be trusted during a rotation.
///
/// # Errors
///
/// `signature.no_trusted_keys` when `trusted` is empty,
/// `signature.untrusted_key` when no trusted key has the signature's key ID,
/// and `signature.verification_failed` when the signature does not verify.
pub fn verify_sign(
    trusted: &[PublicKey],
    message: &[u8],
    signature: &Signature,
) -> Result<(), SignatureError> {
    if trusted.is_empty() {
        return NoTrustedKeysSnafu.fail();
    }
    let key_id = signature.inner.keynum();
    let candidates: Vec<_> = trusted
        .iter()
        .filter(|key| key.inner.keynum() == key_id)
        .collect();
    let key_id = format_key_id(key_id);
    if candidates.is_empty() {
        return FindTrustedKeySnafu { key_id }.fail();
    }
    let verified = candidates.into_iter().any(|key| {
        minisign::verify(
            &key.inner,
            &signature.inner,
            Cursor::new(message),
            true,
            false,
            false,
        )
        .is_ok()
    });
    if verified {
        Ok(())
    } else {
        VerifySignatureSnafu { key_id }.fail()
    }
}

/// A key ID as minisign prints it: the little-endian number in uppercase hex.
fn format_key_id(key_id: &[u8]) -> String {
    let bytes: [u8; 8] = key_id.try_into().expect("minisign key IDs have 8 bytes");
    format!("{:016X}", u64::from_le_bytes(bytes))
}

fn malformed() -> BoxedError {
    "malformed secret key".into()
}

type BoxedError = Box<dyn StdError + Send + Sync>;

/// A signing or verification failure with a stable code, structured fields,
/// and the locator of the argument at fault.
#[derive(Debug, Snafu)]
#[snafu(visibility(pub(crate)))]
#[non_exhaustive]
pub enum SignatureError {
    #[snafu(display("invalid public key: {source}"))]
    ParsePublicKey { source: BoxedError },
    #[snafu(display("invalid secret key: {source}"))]
    ParseSecretKey { source: BoxedError },
    #[snafu(display("the secret key is encrypted and needs a passphrase"))]
    RequirePassphrase,
    #[snafu(display("the secret key is not encrypted, but a passphrase was given"))]
    RejectPassphrase,
    #[snafu(display("cannot decrypt the secret key: {source}"))]
    DecryptSecretKey { source: BoxedError },
    #[snafu(display("invalid signature: {source}"))]
    ParseSignature { source: BoxedError },
    #[snafu(display("no public key is trusted"))]
    NoTrustedKeys,
    #[snafu(display("no trusted public key has the signature's key ID {key_id}"))]
    FindTrustedKey { key_id: String },
    #[snafu(display("the signature by key {key_id} does not verify"))]
    VerifySignature { key_id: String },
    #[snafu(display("cannot sign: {source}"))]
    Sign { source: BoxedError },
}

impl SignatureError {
    #[must_use]
    pub fn code(&self) -> &'static str {
        match self {
            Self::ParsePublicKey { .. } => "signature.invalid_public_key",
            Self::ParseSecretKey { .. } => "signature.invalid_secret_key",
            Self::RequirePassphrase => "signature.passphrase_required",
            Self::RejectPassphrase => "signature.unexpected_passphrase",
            Self::DecryptSecretKey { .. } => "signature.wrong_passphrase",
            Self::ParseSignature { .. } => "signature.invalid_signature",
            Self::NoTrustedKeys => "signature.no_trusted_keys",
            Self::FindTrustedKey { .. } => "signature.untrusted_key",
            Self::VerifySignature { .. } => "signature.verification_failed",
            Self::Sign { .. } => "signature.sign_failed",
        }
    }

    /// The argument at fault, named after the parameters of this crate's
    /// functions. A host that parses several public keys locates the failing
    /// one itself, for example as `arg.trusted[1]`.
    #[must_use]
    pub fn path(&self) -> &'static str {
        match self {
            Self::ParsePublicKey { .. } => "arg.public_key",
            Self::ParseSecretKey { .. } => "arg.secret_key",
            Self::RequirePassphrase | Self::RejectPassphrase | Self::DecryptSecretKey { .. } => {
                "arg.passphrase"
            }
            Self::NoTrustedKeys => "arg.trusted",
            Self::ParseSignature { .. }
            | Self::FindTrustedKey { .. }
            | Self::VerifySignature { .. } => "arg.signature",
            Self::Sign { .. } => "arg.message",
        }
    }

    #[must_use]
    pub fn fields(&self) -> Value {
        match self {
            Self::FindTrustedKey { key_id } | Self::VerifySignature { key_id } => {
                json!({ "key_id": key_id })
            }
            _ => json!({}),
        }
    }
}
