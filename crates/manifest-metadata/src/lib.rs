//! Meta types for the variant-aware resource manifest (schema v2).
//!
//! The wire format mirrors `files/scripts/resource-template.ts`: field names
//! are snake_case, tagged enums use a `type` discriminant and checksums are
//! serialized as `<algorithm>:<hex>`. Every type is annotated with `serde`
//! (which `schemars` also reads for the JSON schema export) plus a derived
//! `specta::Type` for the TypeScript export.
//!
//! Two invariants are part of the type definitions themselves rather than a
//! separate validator: `manifest_version` only accepts canonical versions within
//! [`MANIFEST_MAJOR`], and [`ResourceChecksum`] only accepts the
//! normalized `<algorithm>:<hex>` serialization. Cross-field rules from the
//! design document (tag keys, default variants, registry references, …) are
//! enforced by the compiler/validator, not by these types.
//!
//! `Option` fields use `skip_serializing_if` so they are omitted from JSON
//! when absent. `specta-serde`'s unified format rejects that attribute, so
//! `crates/manifest-schema-generator` strips it from the exported type graph
//! (marking the field optional instead) before handing the graph to the
//! serde-aware TypeScript exporter.
//!
//! On input, these Rust types deliberately stay lenient: serde maps an
//! explicit `null` for an `Option` field to `None`, even though the published
//! TypeScript and JSON schema contracts only accept "absent or concrete
//! value". Serialization never produces `null`. Consumers that must reject
//! `null` should validate against the JSON schema (or a future validator);
//! the types here prioritize ergonomic parsing.

use std::borrow::Cow;
use std::collections::BTreeMap;
use std::fmt;
use std::marker::PhantomData;
use std::str::FromStr;

use manifest_parser::{RemoteChecksumParser, RemoteVersionParser, ResourceChecksum};
use schemars::{JsonSchema, Schema};
use serde::de::{IgnoredAny, IntoDeserializer, MapAccess, Visitor, value::StringDeserializer};
use serde::{Deserialize, Deserializer, Serialize, Serializer};
use snafu::Snafu;
use specta::datatype::DataType;
use specta::{Type, Types};

use crate::buffered::Buffered;

mod buffered;

/// Manifest schema version produced by the generator.
pub const RESOURCE_MANIFEST_VERSION: &str = "2.0";

pub const MANIFEST_MAJOR: u32 = 2;
pub const CURRENT_MINOR: u32 = 0;

/// The `manifest_version` field accepts canonical versions within [`MANIFEST_MAJOR`].
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub struct ManifestVersion {
    minor: u32,
}

impl ManifestVersion {
    #[must_use]
    pub const fn current() -> Self {
        Self {
            minor: CURRENT_MINOR,
        }
    }

    #[must_use]
    pub const fn minor(&self) -> u32 {
        self.minor
    }

    #[must_use]
    pub const fn is_newer_minor(&self) -> bool {
        self.minor > CURRENT_MINOR
    }
}

impl Default for ManifestVersion {
    fn default() -> Self {
        Self::current()
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Snafu)]
#[non_exhaustive]
pub enum ParseManifestVersionError {
    #[snafu(display("manifest.invalid_version_format at manifest_version"))]
    InvalidVersionFormat {},
    #[snafu(display("manifest.unsupported_major at manifest_version: {major}"))]
    UnsupportedMajor { major: u32 },
}

impl ParseManifestVersionError {
    #[must_use]
    pub const fn code(&self) -> &'static str {
        match self {
            Self::InvalidVersionFormat {} => "manifest.invalid_version_format",
            Self::UnsupportedMajor { .. } => "manifest.unsupported_major",
        }
    }

    #[must_use]
    pub const fn path(&self) -> &'static str {
        "manifest_version"
    }
}

impl FromStr for ManifestVersion {
    type Err = ParseManifestVersionError;

    fn from_str(value: &str) -> Result<Self, Self::Err> {
        let (major, minor) = value
            .split_once('.')
            .ok_or(ParseManifestVersionError::InvalidVersionFormat {})?;
        for part in [major, minor] {
            if part.is_empty()
                || (part.len() > 1 && part.starts_with('0'))
                || !part.bytes().all(|byte| byte.is_ascii_digit())
            {
                return Err(ParseManifestVersionError::InvalidVersionFormat {});
            }
        }
        let major = major
            .parse::<u32>()
            .map_err(|_| ParseManifestVersionError::InvalidVersionFormat {})?;
        let minor = minor
            .parse::<u32>()
            .map_err(|_| ParseManifestVersionError::InvalidVersionFormat {})?;
        if major != MANIFEST_MAJOR {
            return Err(ParseManifestVersionError::UnsupportedMajor { major });
        }
        Ok(Self { minor })
    }
}

impl TryFrom<&str> for ManifestVersion {
    type Error = ParseManifestVersionError;

    fn try_from(value: &str) -> Result<Self, Self::Error> {
        value.parse()
    }
}

impl Serialize for ManifestVersion {
    fn serialize<S: Serializer>(&self, serializer: S) -> Result<S::Ok, S::Error> {
        serializer.collect_str(&format_args!("{MANIFEST_MAJOR}.{}", self.minor))
    }
}

impl<'de> Deserialize<'de> for ManifestVersion {
    fn deserialize<D: Deserializer<'de>>(deserializer: D) -> Result<Self, D::Error> {
        let value = String::deserialize(deserializer).map_err(|_| {
            serde::de::Error::custom(ParseManifestVersionError::InvalidVersionFormat {})
        })?;
        value.parse().map_err(serde::de::Error::custom)
    }
}

impl JsonSchema for ManifestVersion {
    fn schema_name() -> Cow<'static, str> {
        "ManifestVersion".into()
    }

    fn json_schema(_generator: &mut schemars::SchemaGenerator) -> Schema {
        schemars::json_schema!({
            "type": "string",
            "pattern": r"^2\.(0|[1-9][0-9]*)$",
        })
    }
}

impl Type for ManifestVersion {
    fn definition(types: &mut Types) -> DataType {
        // Placeholder shape; the schema generator rewrites this to the
        // TypeScript template literal `2.${number}` during export.
        String::definition(types)
    }
}

/// Platforms an artifact may target, serialized in `{os}-{arch}` form.
#[derive(
    Debug,
    Clone,
    Copy,
    PartialEq,
    Eq,
    PartialOrd,
    Ord,
    Hash,
    Serialize,
    Deserialize,
    JsonSchema,
    Type,
    strum::IntoStaticStr,
    strum::VariantArray,
)]
#[strum(serialize_all = "kebab-case")]
pub enum SupportedPlatform {
    #[serde(rename = "windows-x86_64")]
    #[strum(serialize = "windows-x86_64")]
    WindowsX86_64,
    #[serde(rename = "windows-arm64")]
    WindowsArm64,
    #[serde(rename = "linux-aarch64")]
    LinuxAarch64,
    #[serde(rename = "linux-amd64")]
    LinuxAmd64,
    #[serde(rename = "darwin-arm64")]
    DarwinArm64,
    #[serde(rename = "darwin-x64")]
    DarwinX64,
}

impl SupportedPlatform {
    #[must_use]
    pub fn as_str(self) -> &'static str {
        self.into()
    }
}

/// The `any` key of a template artifact map.
#[derive(
    Debug,
    Clone,
    Copy,
    PartialEq,
    Eq,
    PartialOrd,
    Ord,
    Hash,
    Serialize,
    Deserialize,
    JsonSchema,
    Type,
    strum::EnumString,
    strum::IntoStaticStr,
)]
#[strum(serialize_all = "lowercase")]
pub enum AnyPlatform {
    #[serde(rename = "any")]
    Any,
}

/// A key of a template artifact map: one platform, or `any` for every
/// supported platform without its own entry. Compilation expands `any`, so
/// compiled manifests only have platform keys.
#[derive(
    Debug,
    Clone,
    Copy,
    PartialEq,
    Eq,
    PartialOrd,
    Ord,
    Hash,
    Serialize,
    JsonSchema,
    Type,
    strum::IntoStaticStr,
)]
#[serde(untagged)]
pub enum TemplatePlatform {
    #[strum(transparent)]
    Any(AnyPlatform),
    #[strum(transparent)]
    Platform(SupportedPlatform),
}

// Hand-written so an unknown key reports the platform error naming it, which
// an untagged derive would replace with a generic mismatch.
impl<'de> Deserialize<'de> for TemplatePlatform {
    fn deserialize<D: Deserializer<'de>>(deserializer: D) -> Result<Self, D::Error> {
        let key = String::deserialize(deserializer)?;
        if let Ok(any) = key.parse::<AnyPlatform>() {
            return Ok(Self::Any(any));
        }
        SupportedPlatform::deserialize(key.into_deserializer()).map(Self::Platform)
    }
}

impl TemplatePlatform {
    #[must_use]
    pub fn as_str(self) -> &'static str {
        self.into()
    }
}

/// URL template variables, for example owner/repository identity or a release
/// tag that differs from the version.
pub type SourceVariables = BTreeMap<String, String>;

/// A static, traceable release entry.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, JsonSchema, Type)]
pub struct ResourceStaticReleaseTemplate {
    pub version: String,
    #[serde(skip_serializing_if = "Option::is_none")]
    #[specta(optional)]
    pub checksum: Option<ResourceChecksum>,
    #[serde(skip_serializing_if = "Option::is_none")]
    #[specta(optional)]
    pub published_at: Option<String>,
    /// Per-release variables, for example a release tag that differs from version.
    #[serde(skip_serializing_if = "Option::is_none")]
    #[specta(optional)]
    pub source: Option<SourceVariables>,
}

/// A remote metadata request described declaratively.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, JsonSchema, Type)]
pub struct RemoteResourceTemplate {
    /// Named registry used to create the canonical metadata URL.
    pub registry: String,
    /// Optional virtual artifact/path consumed by the registry template.
    #[serde(skip_serializing_if = "Option::is_none")]
    #[specta(optional)]
    pub artifact: Option<String>,
    /// Variables merged on top of resource/variant/artifact source variables.
    #[serde(skip_serializing_if = "Option::is_none")]
    #[specta(optional)]
    pub source: Option<SourceVariables>,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, JsonSchema, Type)]
pub struct RemoteVersionResourceTemplate {
    pub resource: RemoteResourceTemplate,
    pub parser: RemoteVersionParser,
}

/// How a remote artifact's version is requested and parsed.
///
/// Decoding picks the composite form when the object has a `format` key and
/// the single-response form otherwise (design §9.2).
#[derive(Debug, Clone, PartialEq, Serialize, JsonSchema, Type)]
#[serde(untagged)]
pub enum RemoteVersionTemplate {
    /// One response parsed by one version parser.
    Single(RemoteVersionResourceTemplate),
    /// Several responses, each parsed by its own part, combined by `format`.
    Composite {
        /// Part name → request and parser.
        parts: BTreeMap<String, RemoteVersionResourceTemplate>,
        /// Authored template that references every part by name.
        format: String,
    },
}

impl RemoteVersionTemplate {
    /// The requests in plan order: the unnamed single part, or the named
    /// parts in code-point order.
    pub fn parts(&self) -> impl Iterator<Item = (Option<&str>, &RemoteVersionResourceTemplate)> {
        let (single, parts) = match self {
            Self::Single(part) => (Some((None, part)), None),
            Self::Composite { parts, .. } => (None, Some(parts)),
        };
        single.into_iter().chain(
            parts
                .into_iter()
                .flatten()
                .map(|(name, part)| (Some(name.as_str()), part)),
        )
    }
}

impl<'de> Deserialize<'de> for RemoteVersionTemplate {
    fn deserialize<D: Deserializer<'de>>(deserializer: D) -> Result<Self, D::Error> {
        // The form depends only on whether a `format` key is present, so the
        // object is buffered first. `Buffered` keeps duplicate keys, so each
        // form reports the same errors as decoding the input directly, and
        // ignores the other form's fields like any unknown field.
        #[derive(Deserialize)]
        struct Composite {
            parts: BTreeMap<String, RemoteVersionResourceTemplate>,
            format: String,
        }

        let value = Buffered::deserialize(deserializer)?;
        if value.has_key("format") {
            let Composite { parts, format } = Composite::deserialize(value.into_deserializer())?;
            Ok(Self::Composite { parts, format })
        } else {
            RemoteVersionResourceTemplate::deserialize(value.into_deserializer()).map(Self::Single)
        }
    }
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, JsonSchema, Type)]
pub struct RemoteChecksumResourceTemplate {
    pub resource: RemoteResourceTemplate,
    pub parser: RemoteChecksumParser,
}

/// How an artifact's version is resolved.
///
/// The `Remote` plan is intentionally inlined: these types describe a wire
/// format, not a hot data structure.
#[allow(clippy::large_enum_variant)]
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, JsonSchema, Type)]
#[serde(tag = "type", rename_all = "snake_case")]
pub enum ResourceArtifactVersionTemplate {
    /// The manifest contains a bounded, traceable release history.
    Static {
        latest: String,
        /// Ordered history; the latest entry need not be first, but must exist.
        releases: Vec<ResourceStaticReleaseTemplate>,
    },
    /// The manifest tells the backend which URLs to request and how to parse
    /// the latest version and checksum.
    Remote {
        /// Snapshot generated with the manifest; consumers should still query remote.
        #[serde(skip_serializing_if = "Option::is_none")]
        #[specta(optional)]
        fallback: Option<ResourceStaticReleaseTemplate>,
        /// How the latest version is requested and parsed.
        latest: RemoteVersionTemplate,
        #[serde(skip_serializing_if = "Option::is_none")]
        #[specta(optional)]
        checksum: Option<RemoteChecksumResourceTemplate>,
    },
}

/// A platform artifact. The historical string shorthand is intentionally not
/// modeled; the compiler rejects it.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, JsonSchema, Type)]
pub struct ResourceArtifactTemplate {
    pub artifact: String,
    /// Relative executable member of a zip or tar.gz archive, before rendering.
    #[serde(skip_serializing_if = "Option::is_none")]
    #[specta(optional)]
    pub binary: Option<String>,
    /// Artifact-level URL variables.
    #[serde(skip_serializing_if = "Option::is_none")]
    #[specta(optional)]
    pub source: Option<SourceVariables>,
    /// Static traceable versions, or a remote version/checksum resolution plan.
    pub version: ResourceArtifactVersionTemplate,
}

/// A tag without its identifier, used by the per-resource tag catalog.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, JsonSchema, Type)]
#[serde(deny_unknown_fields)]
pub struct ResourceTagDefinition {
    pub name: String,
    #[serde(skip_serializing_if = "Option::is_none")]
    #[specta(optional)]
    pub group: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    #[specta(optional)]
    pub description: Option<String>,
}

/// A tag with its identifier, as embedded in compiled variants.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, JsonSchema, Type)]
pub struct ResourceTag {
    pub id: String,
    pub name: String,
    #[serde(skip_serializing_if = "Option::is_none")]
    #[specta(optional)]
    pub group: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    #[specta(optional)]
    pub description: Option<String>,
}

fn deserialize_known_platforms<'de, D, V>(
    deserializer: D,
) -> Result<BTreeMap<SupportedPlatform, V>, D::Error>
where
    D: Deserializer<'de>,
    V: Deserialize<'de>,
{
    struct PlatformMapVisitor<V>(PhantomData<V>);

    impl<'de, V: Deserialize<'de>> Visitor<'de> for PlatformMapVisitor<V> {
        type Value = BTreeMap<SupportedPlatform, V>;

        fn expecting(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
            formatter.write_str("a map of platform keys to values")
        }

        fn visit_map<A: MapAccess<'de>>(self, mut map: A) -> Result<Self::Value, A::Error> {
            let mut platforms = BTreeMap::new();
            while let Some(key) = map.next_key::<String>()? {
                match SupportedPlatform::deserialize(StringDeserializer::<A::Error>::new(key)) {
                    Ok(platform) => {
                        platforms.insert(platform, map.next_value()?);
                    }
                    Err(_) => {
                        map.next_value::<IgnoredAny>()?;
                    }
                }
            }
            Ok(platforms)
        }
    }

    deserializer.deserialize_map(PlatformMapVisitor(PhantomData))
}

fn deserialize_template_artifacts<'de, D: Deserializer<'de>>(
    deserializer: D,
) -> Result<BTreeMap<TemplatePlatform, TemplateArtifact>, D::Error> {
    let artifacts = BTreeMap::<TemplatePlatform, TemplateArtifact>::deserialize(deserializer)?;
    for artifact in artifacts.values() {
        if let TemplateArtifactVersion::Remote {
            latest, checksum, ..
        } = &artifact.version
        {
            for (_, part) in latest.parts() {
                if let RemoteVersionParser::Unsupported { parser_type } = &part.parser {
                    return Err(serde::de::Error::custom(format!(
                        "unsupported version parser type {parser_type:?} in template"
                    )));
                }
            }
            if let Some(checksum) = checksum
                && let RemoteChecksumParser::Unsupported { parser_type } = &checksum.parser
            {
                return Err(serde::de::Error::custom(format!(
                    "unsupported checksum parser type {parser_type:?} in template"
                )));
            }
            if let Some(checksum) = checksum
                && let RemoteChecksumParser::Header { name, .. } = &checksum.parser
                && (name.is_empty()
                    || !name.bytes().all(|byte| {
                        byte.is_ascii_alphanumeric() || b"!#$%&'*+-.^_`|~".contains(&byte)
                    }))
            {
                return Err(serde::de::Error::custom(format!(
                    "invalid checksum header name {name:?} in template"
                )));
            }
        }
    }
    Ok(artifacts)
}

/// Where a resource's releases come from; the generator reads them from the
/// GitHub repository named by the resource's `source.owner` and `source.repo`.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, JsonSchema, Type)]
#[serde(tag = "type", rename_all = "snake_case", deny_unknown_fields)]
pub enum TemplateReleaseSource {
    /// The newest `limit` non-draft, non-prerelease releases.
    History { limit: HistoryLimit },
    /// One release by tag, usually a mutable prerelease.
    Tag { tag: String },
}

/// The largest [`HistoryLimit`].
pub const MAX_HISTORY_LIMIT: u32 = 50;

/// How many releases a history source keeps: 1 to [`MAX_HISTORY_LIMIT`].
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(try_from = "u32", into = "u32")]
pub struct HistoryLimit(u32);

/// Error returned for a history limit outside 1 to [`MAX_HISTORY_LIMIT`].
#[derive(Debug, Clone, Copy, PartialEq, Eq, Snafu)]
#[snafu(display("history limit must be between 1 and {MAX_HISTORY_LIMIT}, got {limit}"))]
pub struct HistoryLimitError {
    limit: u32,
}

impl HistoryLimit {
    pub fn new(limit: u32) -> Result<Self, HistoryLimitError> {
        if (1..=MAX_HISTORY_LIMIT).contains(&limit) {
            Ok(Self(limit))
        } else {
            Err(HistoryLimitError { limit })
        }
    }

    #[must_use]
    pub fn get(self) -> u32 {
        self.0
    }
}

impl TryFrom<u32> for HistoryLimit {
    type Error = HistoryLimitError;

    fn try_from(limit: u32) -> Result<Self, Self::Error> {
        Self::new(limit)
    }
}

impl From<HistoryLimit> for u32 {
    fn from(limit: HistoryLimit) -> Self {
        limit.0
    }
}

impl JsonSchema for HistoryLimit {
    fn schema_name() -> Cow<'static, str> {
        "HistoryLimit".into()
    }

    fn json_schema(_generator: &mut schemars::SchemaGenerator) -> Schema {
        schemars::json_schema!({
            "type": "integer",
            "minimum": 1,
            "maximum": MAX_HISTORY_LIMIT,
        })
    }

    fn inline_schema() -> bool {
        true
    }
}

impl Type for HistoryLimit {
    fn definition(types: &mut Types) -> DataType {
        u32::definition(types)
    }
}

/// A platform artifact as authored in the template.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, JsonSchema, Type)]
#[serde(deny_unknown_fields)]
pub struct TemplateArtifact {
    pub artifact: String,
    /// Relative executable member of a zip or tar.gz archive, before rendering.
    #[serde(skip_serializing_if = "Option::is_none")]
    #[specta(optional)]
    pub binary: Option<String>,
    /// Artifact-level URL variables.
    #[serde(skip_serializing_if = "Option::is_none")]
    #[specta(optional)]
    pub source: Option<SourceVariables>,
    pub version: TemplateArtifactVersion,
}

/// How an authored artifact is versioned. Static history and remote fallbacks
/// come from the release snapshot at compile time.
#[allow(clippy::large_enum_variant)]
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, JsonSchema, Type)]
#[serde(tag = "type", rename_all = "snake_case", deny_unknown_fields)]
pub enum TemplateArtifactVersion {
    /// Bounded history from a `history` release source.
    Static {
        /// Release source ID.
        releases: String,
    },
    /// Remote resolution; the fallback comes from a `tag` release source.
    Remote {
        /// Release source ID.
        releases: String,
        /// How the latest version is requested and parsed.
        latest: RemoteVersionTemplate,
        #[serde(skip_serializing_if = "Option::is_none")]
        #[specta(optional)]
        checksum: Option<RemoteChecksumResourceTemplate>,
    },
}

/// A variant as authored in the template.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, JsonSchema, Type)]
#[serde(deny_unknown_fields)]
pub struct ResourceVariantTemplate {
    /// A stable, human-readable alias. The semantic identity is still the exact
    /// set of tags, exposed as `tag_key` in the compiled manifest.
    #[serde(skip_serializing_if = "Option::is_none")]
    #[specta(optional)]
    pub id: Option<String>,
    pub name: String,
    pub tags: Vec<String>,
    /// Channel/release variables belong here when channels share one resource.
    #[serde(skip_serializing_if = "Option::is_none")]
    #[specta(optional)]
    pub source: Option<SourceVariables>,
    /// Platform artifacts; an `any` entry covers every supported platform
    /// without its own entry.
    #[serde(deserialize_with = "deserialize_template_artifacts")]
    #[specta(type = BTreeMap<TemplatePlatform, TemplateArtifact>)]
    pub artifacts: BTreeMap<TemplatePlatform, TemplateArtifact>,
}

/// A variant in the compiled manifest, with expanded tags.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, JsonSchema, Type)]
pub struct ResourceVariant {
    pub id: String,
    /// Canonical, order-independent key derived from the exact tag combination.
    pub tag_key: String,
    pub name: String,
    /// Expanded definitions let every variant display its own tags directly.
    pub tags: Vec<ResourceTag>,
    #[serde(skip_serializing_if = "Option::is_none")]
    #[specta(optional)]
    pub source: Option<SourceVariables>,
    #[serde(deserialize_with = "deserialize_known_platforms")]
    #[specta(type = BTreeMap<SupportedPlatform, ResourceArtifactTemplate>)]
    pub artifacts: BTreeMap<SupportedPlatform, ResourceArtifactTemplate>,
}

/// A registry produces canonical download/metadata URLs.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, JsonSchema, Type)]
pub struct RegistryDefinition {
    pub name: String,
    /// Template for a canonical URL. Artifact registries normally use
    /// `{artifact}`; metadata registries may instead expose a release page/API.
    pub url_template: String,
    #[serde(skip_serializing_if = "Option::is_none")]
    #[specta(optional)]
    pub variables: Option<SourceVariables>,
}

/// Error returned for NaN or infinite numbers, which JSON cannot represent.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct NonFiniteF64Error;

impl fmt::Display for NonFiniteF64Error {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str("number must be finite")
    }
}

impl std::error::Error for NonFiniteF64Error {}

/// A finite `f64`, serialized like a JavaScript number: integral values
/// without a fraction (matching `JSON.stringify`), and NaN/infinity are
/// rejected instead of silently becoming `null`.
#[derive(Debug, Clone, Copy, PartialEq, PartialOrd, Type)]
#[specta(inline)]
pub struct FiniteF64(f64);

impl FiniteF64 {
    pub fn new(value: f64) -> Result<Self, NonFiniteF64Error> {
        if value.is_finite() {
            Ok(FiniteF64(value))
        } else {
            Err(NonFiniteF64Error)
        }
    }

    pub fn get(self) -> f64 {
        self.0
    }
}

impl From<FiniteF64> for f64 {
    fn from(value: FiniteF64) -> Self {
        value.0
    }
}

impl Serialize for FiniteF64 {
    fn serialize<S: Serializer>(&self, serializer: S) -> Result<S::Ok, S::Error> {
        const MAX_SAFE_INTEGER: f64 = 9_007_199_254_740_991.0;
        if self.0.fract() == 0.0 && self.0.abs() <= MAX_SAFE_INTEGER {
            serializer.serialize_i64(self.0 as i64)
        } else {
            serializer.serialize_f64(self.0)
        }
    }
}

impl<'de> Deserialize<'de> for FiniteF64 {
    fn deserialize<D: Deserializer<'de>>(deserializer: D) -> Result<Self, D::Error> {
        FiniteF64::new(f64::deserialize(deserializer)?).map_err(serde::de::Error::custom)
    }
}

impl JsonSchema for FiniteF64 {
    fn schema_name() -> Cow<'static, str> {
        "FiniteF64".into()
    }

    fn json_schema(_generator: &mut schemars::SchemaGenerator) -> Schema {
        schemars::json_schema!({ "type": "number" })
    }

    fn inline_schema() -> bool {
        true
    }
}

/// A mirror transforms a canonical URL into an accelerated/alternative URL.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, JsonSchema, Type)]
pub struct MirrorDefinition {
    pub name: String,
    /// Template for an accelerated/alternative URL. It may use source variables
    /// and URL components such as `{url}`, `{url_encoded}`, `{host}`, `{path}`
    /// and `{path_and_query}`.
    pub url_template: String,
    /// Limit this mirror to specific registry IDs.
    #[serde(skip_serializing_if = "Option::is_none")]
    #[specta(optional)]
    pub registries: Option<Vec<String>>,
    /// Lower values are preferred when a caller builds an automatic strategy.
    /// Any finite number is accepted.
    #[serde(skip_serializing_if = "Option::is_none")]
    #[specta(optional)]
    pub priority: Option<FiniteF64>,
}

/// A resource as authored in the template.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, JsonSchema, Type)]
#[serde(deny_unknown_fields)]
pub struct ResourceTemplate {
    pub name: String,
    /// Namespace consumers filter resources by, such as `core` or `geodata`.
    /// The ID uses the tag ID syntax and is a translation key for display.
    pub category: String,
    pub registry: String,
    /// Resource-wide variables, normally owner/repository identity.
    #[serde(skip_serializing_if = "Option::is_none")]
    #[specta(optional)]
    pub source: Option<SourceVariables>,
    /// Catalog used by variants. Compiled variants contain expanded tag data.
    pub tags: BTreeMap<String, ResourceTagDefinition>,
    /// Platform-specific defaults. A default is inferred when a platform has
    /// only one compatible variant; otherwise an explicit value is required.
    #[serde(skip_serializing_if = "Option::is_none")]
    #[specta(optional)]
    pub default_variants: Option<BTreeMap<SupportedPlatform, String>>,
    /// Release source ID → where the releases come from.
    pub releases: BTreeMap<String, TemplateReleaseSource>,
    pub variants: Vec<ResourceVariantTemplate>,
}

/// A resource in the compiled manifest.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, JsonSchema, Type)]
pub struct ResourceDefinition {
    pub name: String,
    /// Namespace consumers filter resources by, such as `core` or `geodata`.
    /// The ID uses the tag ID syntax and is a translation key for display.
    pub category: String,
    pub registry: String,
    #[serde(skip_serializing_if = "Option::is_none")]
    #[specta(optional)]
    pub source: Option<SourceVariables>,
    /// All tags available to this resource, useful for filters.
    pub tags: Vec<ResourceTag>,
    #[serde(deserialize_with = "deserialize_known_platforms")]
    #[specta(type = BTreeMap<SupportedPlatform, String>)]
    pub default_variants: BTreeMap<SupportedPlatform, String>,
    pub variants: Vec<ResourceVariant>,
}

/// The authored resource manifest template, input of the compiler.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, JsonSchema, Type)]
#[serde(deny_unknown_fields)]
pub struct ResourceManifestTemplate {
    pub manifest_version: ManifestVersion,
    pub registries: BTreeMap<String, RegistryDefinition>,
    #[serde(skip_serializing_if = "Option::is_none")]
    #[specta(optional)]
    pub mirrors: Option<BTreeMap<String, MirrorDefinition>>,
    pub resources: BTreeMap<String, ResourceTemplate>,
}

/// Releases captured by the generator, the second input of the compiler.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, JsonSchema, Type)]
#[serde(deny_unknown_fields)]
pub struct ManifestSnapshot {
    /// RFC 3339 UTC time the capture started.
    pub observed_at: String,
    /// Resource ID → release source ID → captured records.
    pub resources: BTreeMap<String, BTreeMap<String, ReleaseSourceSnapshot>>,
}

/// The records captured for one release source.
#[allow(clippy::large_enum_variant)]
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, JsonSchema, Type)]
#[serde(tag = "type", rename_all = "snake_case", deny_unknown_fields)]
pub enum ReleaseSourceSnapshot {
    /// Newest first.
    History { releases: Vec<ReleaseSnapshot> },
    /// `version` is observed through the artifacts' remote version plans; a
    /// snapshot without it compiles only to a provisional manifest.
    Tag {
        #[serde(skip_serializing_if = "Option::is_none")]
        #[specta(optional)]
        version: Option<String>,
        release: ReleaseSnapshot,
    },
}

/// One captured GitHub release.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, JsonSchema, Type)]
#[serde(deny_unknown_fields)]
pub struct ReleaseSnapshot {
    /// GitHub ID as a decimal string.
    #[serde(deserialize_with = "deserialize_decimal_id")]
    #[specta(type = String)]
    #[schemars(regex(pattern = r"^[0-9]+$"))]
    pub id: String,
    pub tag: String,
    /// API URL the record was read from.
    pub url: String,
    #[serde(skip_serializing_if = "Option::is_none")]
    #[specta(optional)]
    pub published_at: Option<String>,
    /// Sorted by name in code-point order.
    pub assets: Vec<AssetSnapshot>,
}

/// One captured release asset.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, JsonSchema, Type)]
#[serde(deny_unknown_fields)]
pub struct AssetSnapshot {
    /// GitHub ID as a decimal string.
    #[serde(deserialize_with = "deserialize_decimal_id")]
    #[specta(type = String)]
    #[schemars(regex(pattern = r"^[0-9]+$"))]
    pub id: String,
    pub name: String,
    #[serde(skip_serializing_if = "Option::is_none")]
    #[specta(optional)]
    pub digest: Option<ResourceChecksum>,
    pub updated_at: String,
}

/// IDs are decimal strings: a JS number cannot hold every `u64`.
fn deserialize_decimal_id<'de, D: Deserializer<'de>>(deserializer: D) -> Result<String, D::Error> {
    let id = String::deserialize(deserializer)?;
    if !id.is_empty() && id.bytes().all(|byte| byte.is_ascii_digit()) {
        Ok(id)
    } else {
        Err(serde::de::Error::custom(format!(
            "ID must be a decimal string, got {id:?}"
        )))
    }
}

/// The compiled resource manifest consumed by downloaders and UIs.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, JsonSchema, Type)]
pub struct ResourceManifest {
    pub manifest_version: ManifestVersion,
    pub registries: BTreeMap<String, RegistryDefinition>,
    pub mirrors: BTreeMap<String, MirrorDefinition>,
    pub resources: BTreeMap<String, ResourceDefinition>,
    #[serde(skip_serializing_if = "Option::is_none")]
    #[specta(optional)]
    pub updated_at: Option<String>,
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::{Value, json};

    #[test]
    fn platform_as_str_matches_serde_names() {
        use strum::VariantArray as _;

        for platform in SupportedPlatform::VARIANTS {
            assert_eq!(
                serde_json::to_value(platform).unwrap(),
                json!(platform.as_str())
            );
        }
    }

    fn sample_manifest_json() -> Value {
        json!({
            "manifest_version": "2.0",
            "registries": {
                "github-release": {
                    "name": "GitHub Releases",
                    "url_template": "https://github.com/{owner}/{repo}/releases/download/{release}/{artifact}"
                }
            },
            "mirrors": {},
            "resources": {
                "mihomo": {
                    "name": "Mihomo",
                    "category": "core",
                    "registry": "github-release",
                    "source": { "owner": "MetaCubeX", "repo": "mihomo" },
                    "tags": [
                        { "id": "channel:alpha", "name": "Alpha", "group": "channel" },
                        { "id": "channel:stable", "name": "Stable", "group": "channel" }
                    ],
                    "default_variants": { "windows-x86_64": "alpha-goamd64-v2" },
                    "variants": [
                        {
                            "id": "alpha-goamd64-v2",
                            "tag_key": "channel:alpha",
                            "name": "Alpha · GOAMD64 v2",
                            "tags": [
                                { "id": "channel:alpha", "name": "Alpha", "group": "channel" }
                            ],
                            "source": { "release": "Prerelease-Alpha" },
                            "artifacts": {
                                "windows-x86_64": {
                                    "artifact": "mihomo-windows-amd64-v2-{version}.zip",
                                    "version": {
                                        "type": "remote",
                                        "fallback": { "version": "alpha-e911985" },
                                        "latest": {
                                            "resource": {
                                                "registry": "github-release",
                                                "artifact": "version.txt"
                                            },
                                            "parser": { "type": "text", "trim": true }
                                        },
                                        "checksum": {
                                            "resource": { "registry": "github-release" },
                                            "parser": { "type": "github-release-assets" }
                                        }
                                    }
                                }
                            }
                        },
                        {
                            "id": "stable-goamd64-v2",
                            "tag_key": "channel:stable",
                            "name": "Stable · GOAMD64 v2",
                            "tags": [
                                { "id": "channel:stable", "name": "Stable", "group": "channel" }
                            ],
                            "source": { "release": "{version}" },
                            "artifacts": {
                                "windows-x86_64": {
                                    "artifact": "mihomo-windows-amd64-v2-{version}.zip",
                                    "version": {
                                        "type": "static",
                                        "latest": "v1.19.28",
                                        "releases": [
                                            {
                                                "version": "v1.19.28",
                                                "checksum": "sha256:0123456789abcdef0123456789abcdef0123456789abcdef0123456789abcdef",
                                                "published_at": "2026-07-08T00:34:23Z"
                                            }
                                        ]
                                    }
                                }
                            }
                        }
                    ]
                }
            },
            "updated_at": "2026-07-19T00:00:00Z"
        })
    }

    #[test]
    fn manifest_roundtrips_reference_shape() {
        let expected = sample_manifest_json();
        let manifest: ResourceManifest =
            serde_json::from_value(expected.clone()).expect("deserialize manifest");
        assert_eq!(manifest.manifest_version, ManifestVersion::current());
        let serialized = serde_json::to_value(&manifest).expect("serialize manifest");
        assert_eq!(serialized, expected);
    }

    #[test]
    fn optional_fields_are_omitted_from_json() {
        // `skip_serializing_if` means `None` never appears as a `null` value.
        let release = ResourceStaticReleaseTemplate {
            version: "v1.0.0".into(),
            checksum: None,
            published_at: None,
            source: None,
        };
        let serialized = serde_json::to_value(&release).unwrap();
        assert_eq!(serialized, json!({ "version": "v1.0.0" }));

        let mirror = MirrorDefinition {
            name: "m".into(),
            url_template: "{url}".into(),
            registries: None,
            priority: None,
        };
        let serialized = serde_json::to_value(&mirror).unwrap();
        assert_eq!(serialized, json!({ "name": "m", "url_template": "{url}" }));
        // Missing fields deserialize back to `None`.
        let parsed: MirrorDefinition = serde_json::from_value(serialized).unwrap();
        assert_eq!(parsed, mirror);
    }

    #[test]
    fn explicit_null_is_lenient_input() {
        // Deliberate (see module docs): explicit `null` parses as `None` even
        // though the TypeScript and JSON schema contracts reject it. Strict
        // consumers must validate against the schema, not just these types.
        let parsed: MirrorDefinition = serde_json::from_value(
            json!({ "name": "m", "url_template": "{url}", "priority": null }),
        )
        .unwrap();
        assert_eq!(parsed.priority, None);

        let parsed: ResourceStaticReleaseTemplate = serde_json::from_value(
            json!({ "version": "v1.0.0", "checksum": null, "source": null }),
        )
        .unwrap();
        assert_eq!(parsed.checksum, None);
        assert_eq!(parsed.source, None);
    }

    #[test]
    fn template_roundtrips_reference_shape() {
        let template_json = json!({
            "manifest_version": "2.0",
            "registries": {},
            "resources": {},
            "mirrors": {
                "nyanpasu": {
                    "name": "Nyanpasu GitHub mirror",
                    "url_template": "https://example.com{path_and_query}",
                    "registries": ["github-release"],
                    "priority": 10
                }
            }
        });
        let template: ResourceManifestTemplate =
            serde_json::from_value(template_json.clone()).expect("deserialize template");
        let serialized = serde_json::to_value(&template).expect("serialize template");
        assert_eq!(serialized, template_json);
    }

    #[test]
    fn template_rejects_unknown_fields() {
        let template_json = json!({
            "manifest_version": "2.0",
            "registries": {},
            "resources": {
                "example": {
                    "name": "Example",
                    "category": "core",
                    "registry": "example",
                    "tags": { "stable": { "name": "Stable" } },
                    "releases": {
                        "stable": { "type": "history", "limit": 8 },
                        "alpha": { "type": "tag", "tag": "Prerelease-Alpha" }
                    },
                    "variants": [{
                        "name": "Stable",
                        "tags": ["stable"],
                        "artifacts": {
                            "windows-x86_64": {
                                "artifact": "example-{version}.zip",
                                "version": { "type": "static", "releases": "stable" }
                            },
                            "linux-amd64": {
                                "artifact": "example-{version}.gz",
                                "version": {
                                    "type": "remote",
                                    "releases": "alpha",
                                    "latest": {
                                        "resource": { "registry": "example", "artifact": "version.txt" },
                                        "parser": { "type": "text" }
                                    }
                                }
                            }
                        }
                    }]
                }
            }
        });
        serde_json::from_value::<ResourceManifestTemplate>(template_json.clone())
            .expect("deserialize valid template");

        for path in [
            "",
            "/resources/example",
            "/resources/example/variants/0",
            "/resources/example/tags/stable",
            "/resources/example/releases/stable",
            "/resources/example/releases/alpha",
            "/resources/example/variants/0/artifacts/windows-x86_64",
            "/resources/example/variants/0/artifacts/windows-x86_64/version",
            "/resources/example/variants/0/artifacts/linux-amd64/version",
        ] {
            let mut invalid = template_json.clone();
            invalid
                .pointer_mut(path)
                .expect("template object exists")
                .as_object_mut()
                .expect("template node is an object")
                .insert("unknown_field".into(), json!(true));
            let error = serde_json::from_value::<ResourceManifestTemplate>(invalid)
                .expect_err("unknown template field must be rejected");
            assert!(
                error.to_string().contains("unknown field `unknown_field`"),
                "unexpected error at {path}: {error}"
            );
        }
    }

    #[test]
    fn manifest_version_accepts_supported_major_and_preserves_minor() {
        assert_eq!(
            RESOURCE_MANIFEST_VERSION,
            format!("{MANIFEST_MAJOR}.{CURRENT_MINOR}")
        );
        assert_eq!(ManifestVersion::default(), ManifestVersion::current());
        for (version, minor) in [("2.0", 0), ("2.7", 7), ("2.4294967295", u32::MAX)] {
            let parsed = ManifestVersion::try_from(version).expect("valid version");
            assert_eq!(parsed.minor(), minor);
            assert_eq!(parsed.is_newer_minor(), minor > CURRENT_MINOR);
            assert_eq!(serde_json::to_value(parsed).unwrap(), json!(version));
            assert_eq!(
                serde_json::from_value::<ManifestVersion>(json!(version)).unwrap(),
                parsed
            );
        }
    }

    #[test]
    fn manifest_version_rejects_unsupported_majors() {
        for major in [0, 1, 3, u32::MAX] {
            let version = format!("{major}.0");
            let error = version.parse::<ManifestVersion>().unwrap_err();
            assert_eq!(error, ParseManifestVersionError::UnsupportedMajor { major });
            assert_eq!(error.code(), "manifest.unsupported_major");
            assert_eq!(error.path(), "manifest_version");
            let serde_error = serde_json::from_value::<ManifestVersion>(json!(version))
                .expect_err("unsupported major");
            assert!(serde_error.to_string().contains(error.code()));
        }
    }

    #[test]
    fn manifest_version_rejects_malformed_input() {
        for version in [
            "",
            "2",
            "2.07",
            "02.0",
            "2.00",
            "2.",
            ".0",
            "2.0.0",
            "2.+1",
            "+2.0",
            "2.-1",
            "-2.0",
            " 2.0",
            "2.0 ",
            "2.0\n",
            "2. 0",
            "2.1e2",
            "2.１",
            "2.4294967296",
            "4294967296.0",
            "3.07",
            "3.4294967296",
        ] {
            let error = version.parse::<ManifestVersion>().unwrap_err();
            assert_eq!(
                error,
                ParseManifestVersionError::InvalidVersionFormat {},
                "{version:?}"
            );
            assert_eq!(error.code(), "manifest.invalid_version_format");
            assert_eq!(error.path(), "manifest_version");
            let serde_error = serde_json::from_value::<ManifestVersion>(json!(version))
                .expect_err("malformed version");
            assert!(
                serde_error.to_string().contains(error.code()),
                "{version:?}"
            );
        }
        for value in [
            json!(2),
            json!(2.0),
            json!(null),
            json!(true),
            json!([]),
            json!({}),
        ] {
            let error = serde_json::from_value::<ManifestVersion>(value.clone()).unwrap_err();
            assert!(
                error
                    .to_string()
                    .contains("manifest.invalid_version_format"),
                "{value}"
            );
            assert!(error.to_string().contains("manifest_version"), "{value}");
        }
    }

    #[test]
    fn manifest_version_matches_compatibility_cases() {
        let cases: Vec<Value> =
            serde_json::from_str(include_str!("../../../conformance/compat/manifest.json"))
                .expect("compatibility cases");
        for case in cases.iter().filter(|case| {
            case["name"]
                .as_str()
                .unwrap()
                .starts_with("compat.version.")
        }) {
            let version = case["input"]["manifest_version"].clone();
            let parsed = serde_json::from_value::<ManifestVersion>(version.clone());
            if let Some(expected) = case["expect"].get("error") {
                let error = parsed.expect_err("version must be rejected");
                assert!(
                    error
                        .to_string()
                        .contains(expected["code"].as_str().unwrap())
                );
                assert_eq!(expected["path"], "manifest_version");
                if let Some(version) = version.as_str() {
                    let error = version.parse::<ManifestVersion>().unwrap_err();
                    assert_eq!(error.code(), expected["code"]);
                    assert_eq!(error.path(), expected["path"]);
                    let fields = match error {
                        ParseManifestVersionError::UnsupportedMajor { major } => {
                            json!({"major": major})
                        }
                        ParseManifestVersionError::InvalidVersionFormat {} => json!({}),
                    };
                    assert_eq!(fields, expected["fields"]);
                }
            } else {
                let parsed = parsed.expect("version must be accepted");
                assert_eq!(
                    json!(parsed.is_newer_minor()),
                    case["expect"]["ok"]["newer_minor"]
                );
            }
        }
    }

    #[test]
    fn finite_f64_serializes_safe_integer_boundaries() {
        for value in [
            -9_007_199_254_740_994.0,
            -9_007_199_254_740_992.0,
            -9_007_199_254_740_991.0,
            9_007_199_254_740_991.0,
            9_007_199_254_740_992.0,
            9_007_199_254_740_994.0,
        ] {
            let finite = FiniteF64::new(value).unwrap();
            let serialized = serde_json::to_value(finite).unwrap();
            assert_eq!(serialized.is_i64(), value.abs() < 9_007_199_254_740_992.0);
            assert_eq!(serialized.as_f64(), Some(value));
            let parsed: FiniteF64 = serde_json::from_value(serialized).unwrap();
            assert_eq!(parsed, finite);
        }
    }

    #[test]
    fn priority_behaves_like_a_javascript_number() {
        let mirror = |priority: Option<FiniteF64>| MirrorDefinition {
            name: "m".into(),
            url_template: "{url}".into(),
            registries: None,
            priority,
        };

        // Integral values serialize without a fraction, like JSON.stringify.
        assert_eq!(
            serde_json::to_value(mirror(Some(FiniteF64::new(10.0).unwrap()))).unwrap()["priority"],
            json!(10)
        );
        assert_eq!(
            serde_json::to_value(mirror(Some(FiniteF64::new(0.5).unwrap()))).unwrap()["priority"],
            json!(0.5)
        );
        // Fractional and large finite values roundtrip.
        for value in [0.5, -3.25, 1e15] {
            let parsed: MirrorDefinition = serde_json::from_value(
                json!({"name": "m", "url_template": "{url}", "priority": value}),
            )
            .unwrap();
            assert_eq!(parsed.priority.map(FiniteF64::get), Some(value));
        }
        // Non-finite values are rejected, never silently serialized as null.
        assert!(FiniteF64::new(f64::NAN).is_err());
        assert!(FiniteF64::new(f64::INFINITY).is_err());
        assert!(serde_json::from_str::<FiniteF64>("1e400").is_err());
    }

    #[test]
    fn template_release_sources_bound_the_history_limit() {
        for limit in [0, MAX_HISTORY_LIMIT + 1] {
            assert_eq!(
                HistoryLimit::new(limit),
                Err(HistoryLimitError { limit }),
                "native construction rejects {limit}"
            );
        }
        for limit in [1, MAX_HISTORY_LIMIT] {
            let source: TemplateReleaseSource =
                serde_json::from_value(json!({ "type": "history", "limit": limit })).unwrap();
            assert_eq!(
                source,
                TemplateReleaseSource::History {
                    limit: HistoryLimit::new(limit).unwrap()
                }
            );
            assert_eq!(
                serde_json::to_value(&source).unwrap(),
                json!({ "type": "history", "limit": limit })
            );
        }
        for limit in [0, MAX_HISTORY_LIMIT + 1] {
            let error = serde_json::from_value::<TemplateReleaseSource>(
                json!({ "type": "history", "limit": limit }),
            )
            .unwrap_err();
            assert!(error.to_string().contains("history limit"), "{error}");
        }
    }

    #[test]
    fn snapshots_round_trip_and_reject_unknown_fields_and_numeric_ids() {
        let asset = json!({
            "id": "301",
            "name": "pkg-v1.zip",
            "digest": format!("sha256:{}", "ab".repeat(32)),
            "updated_at": "2026-11-09T00:00:00Z",
        });
        let release = json!({
            "id": "9007199254740993",
            "tag": "v1",
            "url": "https://api.github.com/repos/o/r/releases/1",
            "published_at": "2026-11-08T00:00:00Z",
            "assets": [asset],
        });
        let snapshot = json!({
            "observed_at": "2026-11-09T00:00:00Z",
            "resources": { "sample": {
                "stable": { "type": "history", "releases": [release] },
                "alpha": { "type": "tag", "version": "alpha-1", "release": release },
            } },
        });
        let parsed: ManifestSnapshot = serde_json::from_value(snapshot.clone()).unwrap();
        assert_eq!(serde_json::to_value(&parsed).unwrap(), snapshot);

        let mut provisional = snapshot.clone();
        provisional["resources"]["sample"]["alpha"]
            .as_object_mut()
            .unwrap()
            .remove("version");
        let parsed: ManifestSnapshot = serde_json::from_value(provisional).unwrap();
        assert!(matches!(
            &parsed.resources["sample"]["alpha"],
            ReleaseSourceSnapshot::Tag { version: None, .. }
        ));

        for path in [
            "",
            "/resources/sample/stable",
            "/resources/sample/stable/releases/0",
            "/resources/sample/stable/releases/0/assets/0",
        ] {
            let mut invalid = snapshot.clone();
            invalid
                .pointer_mut(path)
                .unwrap()
                .as_object_mut()
                .unwrap()
                .insert("unknown_field".into(), json!(true));
            assert!(
                serde_json::from_value::<ManifestSnapshot>(invalid).is_err(),
                "unknown field at {path} must be rejected"
            );
        }
        for (path, id) in [
            ("/resources/sample/stable/releases/0/id", json!(1)),
            ("/resources/sample/stable/releases/0/id", json!("")),
            (
                "/resources/sample/stable/releases/0/assets/0/id",
                json!("0x1"),
            ),
        ] {
            let mut invalid = snapshot.clone();
            *invalid.pointer_mut(path).unwrap() = id.clone();
            assert!(
                serde_json::from_value::<ManifestSnapshot>(invalid).is_err(),
                "ID {id} at {path} must be rejected"
            );
        }
    }

    #[test]
    fn remote_version_form_follows_the_format_key() {
        let part = json!({
            "resource": { "registry": "api", "artifact": "a" },
            "parser": { "type": "text" },
        });
        let single: RemoteVersionTemplate = serde_json::from_value(part.clone()).unwrap();
        assert!(matches!(single, RemoteVersionTemplate::Single(_)));
        assert_eq!(
            single.parts().map(|(name, _)| name).collect::<Vec<_>>(),
            [None]
        );
        assert_eq!(serde_json::to_value(&single).unwrap(), part);

        let composite_json = json!({ "parts": { "b": part, "a": part }, "format": "{a}{b}" });
        let composite: RemoteVersionTemplate =
            serde_json::from_value(composite_json.clone()).unwrap();
        assert_eq!(
            composite.parts().map(|(name, _)| name).collect::<Vec<_>>(),
            [Some("a"), Some("b")]
        );
        assert_eq!(serde_json::to_value(&composite).unwrap(), composite_json);

        // A `format` key selects the composite form, whatever its value.
        for format in [json!("{a}"), json!(null), json!(1)] {
            let mut ambiguous = part.clone();
            ambiguous["format"] = format.clone();
            assert!(
                serde_json::from_value::<RemoteVersionTemplate>(ambiguous).is_err(),
                "format {format} must not decode as a single response"
            );
        }

        // Each form ignores the other form's fields, valid or not.
        let mut single_extra = part.clone();
        single_extra["parts"] = json!(42);
        assert_eq!(
            serde_json::from_value::<RemoteVersionTemplate>(single_extra).unwrap(),
            single
        );
        let mut composite_extra = composite_json;
        composite_extra["parser"] = json!(42);
        composite_extra["resource"] = json!("x");
        assert_eq!(
            serde_json::from_value::<RemoteVersionTemplate>(composite_extra).unwrap(),
            composite
        );

        // Duplicate keys are still rejected inside both forms, with the error of
        // direct decoding. The duplicates are identical, so collapsing them
        // would decode successfully.
        let duplicate = r#"{"resource":{"registry":"api"},"parser":{"type":"text","type":"text"}}"#;
        let composite = format!(r#"{{"parts":{{"a":{duplicate}}},"format":"{{a}}"}}"#);
        for input in [duplicate, &composite] {
            let error = serde_json::from_str::<RemoteVersionTemplate>(input).unwrap_err();
            assert!(
                error.to_string().contains("duplicate field `type`"),
                "{error}"
            );
        }

        // Sequences and maps must be consumed entirely, as in direct decoding.
        let trailing = r#"{"resource":["api",null,null,42],"parser":{"type":"text"}}"#;
        assert!(serde_json::from_str::<RemoteVersionResourceTemplate>(trailing).is_err());
        assert!(serde_json::from_str::<RemoteVersionTemplate>(trailing).is_err());
        let exact = r#"{"resource":["api",null,null],"parser":{"type":"text"}}"#;
        assert!(serde_json::from_str::<RemoteVersionTemplate>(exact).is_ok());
    }

    #[test]
    fn compiled_manifest_ignores_unknown_fields() {
        let reference: Value =
            serde_json::from_str(include_str!("../tests/fixtures/resources.json"))
                .expect("deserialize reference JSON");
        let expected: ResourceManifest =
            serde_json::from_value(reference.clone()).expect("deserialize reference manifest");
        for path in [
            "",
            "/resources/clash_rs",
            "/resources/clash_rs/variants/0",
            "/resources/clash_rs/variants/0/artifacts/windows-x86_64",
            "/registries/github-release",
            "/mirrors/direct",
        ] {
            let mut extended = reference.clone();
            extended
                .pointer_mut(path)
                .expect("fixture node exists")
                .as_object_mut()
                .expect("fixture node is an object")
                .insert("unknown_field".into(), json!(true));
            let parsed: ResourceManifest = serde_json::from_value(extended)
                .unwrap_or_else(|error| panic!("unknown field at {path} must be ignored: {error}"));
            assert_eq!(parsed, expected, "known fields at {path} must be preserved");
        }
    }

    #[test]
    fn template_shared_types_ignore_unknown_fields() {
        let template = json!({
            "manifest_version": "2.0",
            "registries": { "example": { "name": "Example", "url_template": "https://example.com/{artifact}" } },
            "mirrors": { "direct": { "name": "Direct", "url_template": "{url}" } },
            "resources": {
                "example": {
                    "name": "Example",
                    "category": "core",
                    "registry": "example",
                    "tags": {},
                    "releases": { "alpha": { "type": "tag", "tag": "alpha" } },
                    "variants": [{
                        "name": "Default",
                        "tags": [],
                        "artifacts": { "windows-x86_64": {
                            "artifact": "example.zip",
                            "version": {
                                "type": "remote",
                                "releases": "alpha",
                                "latest": {
                                    "resource": { "registry": "example", "artifact": "version.txt" },
                                    "parser": { "type": "text" }
                                },
                                "checksum": {
                                    "resource": { "registry": "example" },
                                    "parser": { "type": "github-release-assets" }
                                }
                            }
                        } }
                    }]
                }
            }
        });
        let expected: ResourceManifestTemplate =
            serde_json::from_value(template.clone()).expect("deserialize valid template");
        let version = "/resources/example/variants/0/artifacts/windows-x86_64/version";
        for path in [
            "/registries/example".to_owned(),
            "/mirrors/direct".to_owned(),
            format!("{version}/latest"),
            format!("{version}/latest/resource"),
            format!("{version}/checksum"),
            format!("{version}/checksum/resource"),
        ] {
            let mut extended = template.clone();
            extended
                .pointer_mut(&path)
                .expect("template node exists")
                .as_object_mut()
                .expect("template node is an object")
                .insert("unknown_field".into(), json!(true));
            let parsed: ResourceManifestTemplate =
                serde_json::from_value(extended).unwrap_or_else(|error| {
                    panic!("unknown shared field at {path} must be ignored: {error}")
                });
            assert_eq!(parsed, expected, "known fields at {path} must be preserved");
        }
    }

    #[test]
    fn compiled_platform_maps_skip_unknown_values_and_preserve_known_data() {
        let mut input = sample_manifest_json();
        input["manifest_version"] = json!("2.7");
        let expected: ResourceManifest = serde_json::from_value(input.clone()).unwrap();
        for value in [
            json!(null),
            json!(42),
            json!({"version": {"type": "future"}}),
        ] {
            let mut extended = input.clone();
            extended["resources"]["mihomo"]["default_variants"]["future-os-cpu"] = value.clone();
            extended["resources"]["mihomo"]["variants"][0]["artifacts"]["future-os-cpu"] = value;
            let parsed: ResourceManifest = serde_json::from_value(extended)
                .expect("unknown platform values must be skipped without decoding");
            assert!(parsed.manifest_version.is_newer_minor());
            assert_eq!(parsed, expected);
        }
        for path in [
            "/resources/mihomo/default_variants/windows-x86_64",
            "/resources/mihomo/variants/0/artifacts/windows-x86_64",
        ] {
            let mut invalid = input.clone();
            *invalid.pointer_mut(path).unwrap() = json!(42);
            assert!(
                serde_json::from_value::<ResourceManifest>(invalid).is_err(),
                "{path}"
            );
        }
    }

    #[test]
    fn compiled_compatibility_cases_preserve_known_fields_and_unknown_tags() {
        let cases: Vec<Value> =
            serde_json::from_str(include_str!("../../../conformance/compat/manifest.json"))
                .unwrap();
        for case in cases
            .iter()
            .filter(|case| case["expect"].get("ok").is_some())
        {
            let parsed: ResourceManifest = serde_json::from_value(case["input"].clone())
                .unwrap_or_else(|error| panic!("{}: {error}", case["name"]));
            assert_eq!(
                json!(parsed.manifest_version.is_newer_minor()),
                case["expect"]["ok"]["newer_minor"]
            );
            let mut expected = case["input"].clone();
            let resource = &mut expected["resources"]["sample"];
            resource["default_variants"]
                .as_object_mut()
                .unwrap()
                .remove("future-os-cpu");
            let artifacts = resource["variants"][0]["artifacts"]
                .as_object_mut()
                .unwrap();
            artifacts.remove("future-os-cpu");
            for artifact in artifacts.values_mut() {
                for path in ["/version/latest/parser", "/version/checksum/parser"] {
                    if let Some(parser) = artifact.pointer_mut(path) {
                        let tag = parser["type"].as_str().unwrap();
                        if tag.starts_with("future-") {
                            *parser = json!({"type": tag});
                        }
                    }
                }
            }
            assert_eq!(
                serde_json::to_value(&parsed).unwrap(),
                expected,
                "{}",
                case["name"]
            );
            assert_eq!(
                serde_json::to_value(&parsed.resources["sample"].default_variants).unwrap(),
                case["expect"]["ok"]["default_variants"]
            );
        }
    }

    #[test]
    fn newer_minor_accepts_both_unknown_parsers_and_platforms() {
        let cases: Vec<Value> =
            serde_json::from_str(include_str!("../../../conformance/compat/manifest.json"))
                .unwrap();
        let mut input = cases
            .iter()
            .find(|case| case["name"] == "compat.newer_minor.unknown_platform_and_parser")
            .unwrap()["input"]
            .clone();
        let parser_path =
            "/resources/sample/variants/0/artifacts/windows-x86_64/version/checksum/parser";
        *input.pointer_mut(parser_path).unwrap() =
            json!({"type": "future-checksum-parser", "algorithm": 42});
        let parsed: ResourceManifest = serde_json::from_value(input.clone()).unwrap();
        assert_eq!(parsed.manifest_version.minor(), 7);
        assert!(parsed.manifest_version.is_newer_minor());
        let resource = &parsed.resources["sample"];
        assert_eq!(resource.default_variants.len(), 2);
        let artifacts = &resource.variants[0].artifacts;
        assert_eq!(artifacts.len(), 2);
        let ResourceArtifactVersionTemplate::Remote {
            latest: version,
            checksum,
            ..
        } = &artifacts[&SupportedPlatform::WindowsX86_64].version
        else {
            panic!("remote artifact expected");
        };
        let RemoteVersionTemplate::Single(version) = version else {
            panic!("single-response version expected");
        };
        assert_eq!(
            version.parser,
            RemoteVersionParser::Unsupported {
                parser_type: "future-version-parser".into()
            }
        );
        assert_eq!(
            checksum.as_ref().unwrap().parser,
            RemoteChecksumParser::Unsupported {
                parser_type: "future-checksum-parser".into()
            }
        );
        let serialized = serde_json::to_value(&parsed).unwrap();
        assert_eq!(
            serialized["resources"]["sample"]["variants"][0]["artifacts"]["linux-amd64"],
            input["resources"]["sample"]["variants"][0]["artifacts"]["linux-amd64"]
        );
        input["resources"]["sample"]["default_variants"]
            .as_object_mut()
            .unwrap()
            .remove("future-os-cpu");
        input["resources"]["sample"]["variants"][0]["artifacts"]
            .as_object_mut()
            .unwrap()
            .remove("future-os-cpu");
        for path in [
            parser_path,
            "/resources/sample/variants/0/artifacts/windows-x86_64/version/latest/parser",
        ] {
            let parser = input.pointer_mut(path).unwrap();
            *parser = json!({"type": parser["type"]});
        }
        assert_eq!(serialized, input);
    }

    /// The authored form of a compiled remote artifact: no fallback, bound to
    /// the `alpha` release source.
    fn template_artifact(compiled: &Value) -> Value {
        let mut artifact = compiled.clone();
        let version = artifact["version"].as_object_mut().unwrap();
        version.remove("fallback");
        version.insert("releases".into(), json!("alpha"));
        artifact
    }

    #[test]
    fn parser_decoding_rejects_duplicate_keys_in_compiled_manifests_and_templates() {
        let compiled = sample_manifest_json();
        let artifact =
            compiled["resources"]["mihomo"]["variants"][0]["artifacts"]["windows-x86_64"].clone();
        let template = json!({
            "manifest_version": "2.0",
            "registries": {},
            "resources": {"mihomo": {
                "name": "Mihomo", "category": "core", "registry": "github-release", "tags": {},
                "releases": {"alpha": {"type": "tag", "tag": "Prerelease-Alpha"}},
                "variants": [{"name": "Alpha", "tags": [], "artifacts": {"windows-x86_64": template_artifact(&artifact)}}]
            }}
        });

        for (context, fixture) in [("compiled", compiled), ("template", template)] {
            let valid = serde_json::to_string(&fixture).unwrap();
            if context == "compiled" {
                serde_json::from_str::<ResourceManifest>(&valid).unwrap();
            } else {
                serde_json::from_str::<ResourceManifestTemplate>(&valid).unwrap();
            }
            for (kind, cases) in [
                (
                    "latest",
                    vec![
                        (r#"{"type":"text","type":"future-parser"}"#, "type"),
                        (r#"{"type":"text","trim":"invalid","trim":true}"#, "trim"),
                        (r#"{"type":"text","extra":1,"extra":2}"#, "extra"),
                        (r#"{"type":"future-parser","extra":1,"extra":2}"#, "extra"),
                    ],
                ),
                (
                    "checksum",
                    vec![
                        (
                            r#"{"type":"gnu","algorithm":"sha256","type":"future-parser"}"#,
                            "type",
                        ),
                        (
                            r#"{"type":"gnu","algorithm":"sha1","algorithm":"sha256"}"#,
                            "algorithm",
                        ),
                        (
                            r#"{"type":"gnu","algorithm":"sha256","extra":1,"extra":2}"#,
                            "extra",
                        ),
                        (r#"{"type":"future-parser","extra":1,"extra":2}"#, "extra"),
                        (
                            r#"{"type":"header","type":"future-parser","name":"X-Digest","algorithm":"md5","encoding":"hex"}"#,
                            "type",
                        ),
                        (
                            r#"{"type":"header","name":"X-Digest","name":"X-Other","algorithm":"md5","encoding":"hex"}"#,
                            "name",
                        ),
                        (
                            r#"{"type":"header","name":"X-Digest","algorithm":"md5","algorithm":"sha256","encoding":"hex"}"#,
                            "algorithm",
                        ),
                        (
                            r#"{"type":"header","name":"X-Digest","algorithm":"md5","encoding":"hex","encoding":"base64"}"#,
                            "encoding",
                        ),
                        (
                            r#"{"type":"header","name":"X-Digest","algorithm":"md5","encoding":"hex","extra":1,"extra":2}"#,
                            "extra",
                        ),
                    ],
                ),
            ] {
                let mut input = fixture.clone();
                let path = format!(
                    "/resources/mihomo/variants/0/artifacts/windows-x86_64/version/{kind}/parser"
                );
                *input.pointer_mut(&path).unwrap() = json!("parser-placeholder");
                let input = serde_json::to_string(&input).unwrap();
                for (parser, field) in cases {
                    let input = input.replace("\"parser-placeholder\"", parser);
                    let error = if context == "compiled" {
                        serde_json::from_str::<ResourceManifest>(&input).unwrap_err()
                    } else {
                        serde_json::from_str::<ResourceManifestTemplate>(&input).unwrap_err()
                    };
                    assert!(
                        error
                            .to_string()
                            .contains(&format!("duplicate field `{field}`")),
                        "{context} {kind} {parser}: {error}"
                    );
                }
            }
        }
    }

    #[test]
    fn header_parser_names_are_validated_only_in_templates() {
        let compiled = sample_manifest_json();
        let artifact =
            compiled["resources"]["mihomo"]["variants"][0]["artifacts"]["windows-x86_64"].clone();
        let template = json!({
            "manifest_version": "2.0",
            "registries": {},
            "resources": {"mihomo": {
                "name": "Mihomo", "category": "core", "registry": "github-release", "tags": {},
                "releases": {"alpha": {"type": "tag", "tag": "Prerelease-Alpha"}},
                "variants": [{"name": "Alpha", "tags": [], "artifacts": {"windows-x86_64": template_artifact(&artifact)}}]
            }}
        });
        let path = "/resources/mihomo/variants/0/artifacts/windows-x86_64/version/checksum/parser";
        for name in ["X-Checksum-Sha256", "aZ09!#$%&'*+-.^_`|~"] {
            for encoding in ["hex", "base64"] {
                let parser = json!({
                    "type": "header", "name": name, "algorithm": "sha256", "encoding": encoding
                });
                let mut input = compiled.clone();
                *input.pointer_mut(path).unwrap() = parser.clone();
                let manifest: ResourceManifest = serde_json::from_value(input).unwrap();
                assert_eq!(
                    serde_json::to_value(manifest).unwrap().pointer(path),
                    Some(&parser)
                );
                let mut input = template.clone();
                *input.pointer_mut(path).unwrap() = parser.clone();
                let manifest: ResourceManifestTemplate = serde_json::from_value(input).unwrap();
                assert_eq!(
                    serde_json::to_value(manifest).unwrap().pointer(path),
                    Some(&parser)
                );
            }
        }
        for name in [
            "",
            "X Digest",
            "X:Digest",
            "X\tDigest",
            "X\r\nDigest",
            "X/Digest",
            "X(Digest)",
            "X[Digest]",
            "X\"Digest",
            "X\\Digest",
            "摘要",
            "X\0Digest",
            "X\u{7f}Digest",
        ] {
            let parser = json!({
                "type": "header", "name": name, "algorithm": "sha256", "encoding": "hex"
            });
            let mut input = compiled.clone();
            *input.pointer_mut(path).unwrap() = parser.clone();
            serde_json::from_value::<ResourceManifest>(input).unwrap();
            let mut input = template.clone();
            *input.pointer_mut(path).unwrap() = parser;
            let error = serde_json::from_value::<ResourceManifestTemplate>(input).unwrap_err();
            assert!(
                error.to_string().contains("invalid checksum header name"),
                "{name:?}: {error}"
            );
        }
        let parser = json!({
            "type": "header", "name": "X-Digest", "algorithm": "sha256", "encoding": "hex"
        });
        for field in ["name", "algorithm", "encoding"] {
            for invalid in [None, Some(json!(null)), Some(json!(42))] {
                let mut malformed = parser.clone();
                if let Some(value) = invalid {
                    malformed[field] = value;
                } else {
                    malformed.as_object_mut().unwrap().remove(field);
                }
                assert!(
                    serde_json::from_value::<RemoteChecksumParser>(malformed.clone()).is_err(),
                    "{malformed}"
                );
            }
        }
        for field in ["algorithm", "encoding"] {
            let mut malformed = parser.clone();
            malformed[field] = json!("unsupported");
            assert!(
                serde_json::from_value::<RemoteChecksumParser>(malformed.clone()).is_err(),
                "{malformed}"
            );
        }
    }

    #[test]
    fn template_rejects_unknown_platforms_and_parsers() {
        let artifact = sample_manifest_json()["resources"]["mihomo"]["variants"][0]["artifacts"]["windows-x86_64"].clone();
        let template = json!({
            "manifest_version": "2.7",
            "registries": {},
            "resources": {"sample": {
                "name": "Sample", "category": "core", "registry": "example", "tags": {},
                "releases": {"alpha": {"type": "tag", "tag": "Prerelease-Alpha"}},
                "default_variants": {"windows-x86_64": "stable"},
                "variants": [{"name": "Stable", "tags": [], "artifacts": {"windows-x86_64": template_artifact(&artifact)}}]
            }}
        });
        serde_json::from_value::<ResourceManifestTemplate>(template.clone()).unwrap();
        for path in [
            "/resources/sample/variants/0/artifacts/windows-x86_64/version/latest/parser",
            "/resources/sample/variants/0/artifacts/windows-x86_64/version/checksum/parser",
        ] {
            let mut invalid = template.clone();
            *invalid.pointer_mut(path).unwrap() = json!({"type": "future-template-parser"});
            let error = serde_json::from_value::<ResourceManifestTemplate>(invalid).unwrap_err();
            assert!(
                error.to_string().contains("future-template-parser"),
                "{error}"
            );
        }
        for path in [
            "/resources/sample/default_variants",
            "/resources/sample/variants/0/artifacts",
        ] {
            let mut invalid = template.clone();
            invalid
                .pointer_mut(path)
                .unwrap()
                .as_object_mut()
                .unwrap()
                .insert("future-os-cpu".into(), json!(null));
            let error = serde_json::from_value::<ResourceManifestTemplate>(invalid).unwrap_err();
            assert!(error.to_string().contains("future-os-cpu"), "{error}");
        }
    }

    #[test]
    fn parses_the_reference_compiled_manifest() {
        // A snapshot of the compiled v2 manifest produced by the reference
        // generator (see `files/manifest/resources.json`); guards against
        // drift between the meta types and reality.
        let expected: Value =
            serde_json::from_str(include_str!("../tests/fixtures/resources.json"))
                .expect("deserialize reference JSON");
        let manifest: ResourceManifest =
            serde_json::from_value(expected.clone()).expect("deserialize reference manifest");
        assert_eq!(serde_json::to_value(&manifest).unwrap(), expected);
        assert_eq!(manifest.manifest_version, ManifestVersion::current());
        assert!(!manifest.resources.is_empty());
    }
}
