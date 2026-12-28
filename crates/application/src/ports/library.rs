use std::collections::BTreeMap;
use std::io::Write;

use anyhow::Result;
use serde::Serialize;

/// What a library is and what it needs, for listings and messages.
#[derive(Debug, Clone)]
pub struct LibraryInfo {
    /// The provider's name, as `provider:id` references use it.
    pub name: &'static str,
    /// The API base the provider is reached at.
    pub site: String,
    /// Which credentials it takes and what they open.
    pub about: &'static str,
    /// Credential fields it reads, as in `secrets.json`.
    pub credentials: &'static [&'static str],
    /// The credential fields its search needs; none when it searches
    /// without.
    pub search_needs: &'static [&'static str],
}

/// What a search hit and a model share. Fields a provider does not give
/// are left out.
#[derive(Debug, Clone, Default, Serialize, schemars::JsonSchema)]
pub struct RemoteSummary {
    /// The provider, for example printables.
    pub provider: String,
    /// The model's id at the provider; `PROVIDER:ID` names the model.
    pub id: String,
    /// The model's title.
    pub title: String,
    /// Who published it.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub author: Option<String>,
    /// Its licence.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub license: Option<String>,
    /// The model's page.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub url: Option<String>,
    /// A picture of it.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub thumbnail: Option<String>,
    /// Width, depth, and height in mm, when the provider measures them.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub size_mm: Option<[f64; 3]>,
    /// Likes.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub likes: Option<u64>,
    /// Downloads.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub downloads: Option<u64>,
    /// `free`, a price such as `4.99 EUR`, or where the provider gives no
    /// currency `12.00 (paid)` or `paid`.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub price: Option<String>,
}

/// How a model or a print profile is meant to print, as its author or the
/// provider says. Fields not given are left out.
#[derive(Debug, Clone, Default, PartialEq, Serialize, schemars::JsonSchema)]
pub struct PrintDetails {
    /// Layer height, mm.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub layer_height_mm: Option<f64>,
    /// Nozzle diameter, mm.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub nozzle_mm: Option<f64>,
    /// Infill, percent.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub infill_percent: Option<f64>,
    /// Whether it needs supports.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub supports: Option<bool>,
    /// Whether it needs a raft.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub rafts: Option<bool>,
    /// Parts, or plates of a print profile.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub parts: Option<u64>,
    /// Print time, seconds.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub print_time_s: Option<u64>,
    /// Filament, grams.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub filament_g: Option<f64>,
    /// Materials or filaments, as named.
    #[serde(skip_serializing_if = "Vec::is_empty")]
    pub materials: Vec<String>,
    /// The printer it was made for.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub printer: Option<String>,
    /// Other settings by name, as the provider words them.
    #[serde(skip_serializing_if = "BTreeMap::is_empty")]
    pub other: BTreeMap<String, String>,
}

impl PrintDetails {
    pub fn is_empty(&self) -> bool {
        *self == Self::default()
    }
}

/// A model as its library lists it.
#[derive(Debug, Clone, Default, Serialize, schemars::JsonSchema)]
pub struct RemoteModel {
    #[serde(flatten)]
    pub summary: RemoteSummary,
    /// Whether its license allows publishing changed versions of it; left out
    /// when the provider does not say.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub remixes: Option<bool>,
    /// What its author says about it, shortened.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub description: Option<String>,
    /// Tags and categories.
    #[serde(skip_serializing_if = "Vec::is_empty")]
    pub tags: Vec<String>,
    /// How it is meant to print.
    #[serde(skip_serializing_if = "PrintDetails::is_empty")]
    pub print: PrintDetails,
    /// Its files.
    pub files: Vec<RemoteFile>,
    /// Why files may be missing or need a credential, when the provider
    /// limits them.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub note: Option<String>,
}

/// One file of a remote model.
#[derive(Debug, Clone, Default, Serialize, schemars::JsonSchema)]
pub struct RemoteFile {
    /// The file name as the provider gives it.
    pub name: String,
    /// Size in bytes, when the provider says.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub size: Option<u64>,
    /// Width, depth, and height in mm, when the provider measures them.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub size_mm: Option<[f64; 3]>,
    /// How this file prints (a MakerWorld print profile), when it says.
    #[serde(skip_serializing_if = "PrintDetails::is_empty")]
    pub print: PrintDetails,
    /// What the provider needs to download it.
    #[serde(skip)]
    pub handle: Handle,
}

/// What a provider needs to download a file: a file id, a signed link. Only
/// its provider reads it; `Debug` hides it and it has no `Display`.
#[derive(Clone, Default, PartialEq, Eq)]
pub struct Handle(String);

impl Handle {
    pub fn new(value: impl Into<String>) -> Self {
        Self(value.into())
    }

    pub fn as_str(&self) -> &str {
        &self.0
    }
}

impl std::fmt::Debug for Handle {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str("Handle(..)")
    }
}

/// An online model library: printables.com, a PrintStash server, Meshy.
pub trait ModelLibrary: Sync {
    fn info(&self) -> &LibraryInfo;
    /// The model id a page URL of this provider names; `None` for another
    /// provider's URL.
    fn model_id(&self, url: &str) -> Option<String>;
    /// Models matching `query`, at most `limit`, best first.
    fn search(&self, query: &str, limit: usize) -> Result<Vec<RemoteSummary>>;
    /// The model with its attributes and files.
    fn model(&self, id: &str) -> Result<RemoteModel>;
    /// Stream one of the model's files into `to`; returns the bytes written.
    fn download(&self, file: &RemoteFile, to: &mut dyn Write) -> Result<u64>;
}
