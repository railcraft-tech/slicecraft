//! Models from online libraries: which library a reference names, which of
//! a model's files to take and under which names, credentials, and reports.

use std::collections::{BTreeMap, HashSet};

use anyhow::{anyhow, bail, Result};
use serde::Serialize;

use crate::ports::{ModelLibrary, RemoteFile, RemoteModel, RemoteSummary};

/// The environment variable naming the secrets file.
pub const SECRETS_ENV: &str = "SLICECRAFT_SECRETS";
/// The secrets file when [`SECRETS_ENV`] names none, under the home
/// directory.
pub const DEFAULT_SECRETS: &str = ".slicecraft/secrets.json";
/// Where downloads go when `slicecraft.yaml` names no directory.
pub const DEFAULT_OUTPUT: &str = "models";
/// How long cached provider replies serve `library_files`, hours.
pub const DEFAULT_CACHE_HOURS: f64 = 24.0;

type Env = dyn Fn(&str) -> Option<String> + Send + Sync;

/// Credentials by provider and field: the environment variable
/// `SLICECRAFT_<PROVIDER>_<FIELD>` first, then the secrets file. A
/// provider's `url` field moves its API, so tokens go only where the user
/// says. Values are never printed, so there is no `Debug`.
pub struct Credentials {
    file: String,
    values: BTreeMap<String, BTreeMap<String, String>>,
    env: Box<Env>,
}

impl Credentials {
    /// `text` is the secrets file `file` (`None` when there is none);
    /// `env` reads an environment variable.
    pub fn new(
        file: &str,
        text: Option<&str>,
        env: impl Fn(&str) -> Option<String> + Send + Sync + 'static,
    ) -> Result<Self> {
        let values = match text {
            Some(text) if !text.trim().is_empty() => serde_json::from_str(text).map_err(|e| {
                anyhow!(
                    "{file}: expected {{\"<provider>\": {{\"<field>\": \"<value>\"}}}} (line {}, column {})",
                    e.line(),
                    e.column()
                )
            })?,
            _ => BTreeMap::new(),
        };
        Ok(Self {
            file: file.to_string(),
            values,
            env: Box::new(env),
        })
    }

    /// The environment variable of a provider's field:
    /// `SLICECRAFT_CULTS3D_API_KEY`.
    pub fn env_name(provider: &str, field: &str) -> String {
        format!("SLICECRAFT_{provider}_{field}").to_ascii_uppercase()
    }

    /// The value, trimmed; an empty value counts as unset.
    pub fn get(&self, provider: &str, field: &str) -> Option<String> {
        let given = |v: Option<String>| v.map(|v| v.trim().to_string()).filter(|v| !v.is_empty());
        given((self.env)(&Self::env_name(provider, field)))
            .or_else(|| given(self.values.get(provider)?.get(field).cloned()))
    }

    pub fn require(&self, provider: &str, field: &str) -> Result<String> {
        self.get(provider, field)
            .ok_or_else(|| anyhow!("{provider} needs {}", self.where_to_set(provider, field)))
    }

    /// Where a credential is set, for messages: `token (set
    /// SLICECRAFT_THINGIVERSE_TOKEN or thingiverse.token in <file>)`.
    pub fn where_to_set(&self, provider: &str, field: &str) -> String {
        format!(
            "{field} (set {} or {provider}.{field} in {})",
            Self::env_name(provider, field),
            self.file
        )
    }
}

/// The library and model id a reference names: `PROVIDER:ID` or a model
/// page URL.
pub fn resolve<'a>(
    libraries: &'a [Box<dyn ModelLibrary>],
    reference: &str,
) -> Result<(&'a dyn ModelLibrary, String)> {
    let reference = reference.trim();
    // `printables.com/model/1`, as people write a page.
    let page = if reference.contains("://") {
        reference.to_string()
    } else {
        format!("https://{reference}")
    };
    if let Some((name, id)) = reference.split_once(':') {
        let found = libraries
            .iter()
            .find(|l| l.info().name.eq_ignore_ascii_case(name));
        if let (Some(library), false) = (found, id.trim().is_empty()) {
            return Ok((library.as_ref(), id.trim().to_string()));
        }
    }
    libraries
        .iter()
        .find_map(|l| Some((l.as_ref(), l.model_id(&page)?)))
        .ok_or_else(|| {
            anyhow!(
                "'{reference}' is not a model page of a known library nor PROVIDER:ID. Providers: {}",
                names(libraries)
            )
        })
}

fn names(libraries: &[Box<dyn ModelLibrary>]) -> String {
    libraries
        .iter()
        .map(|l| l.info().name)
        .collect::<Vec<_>>()
        .join(", ")
}

/// Extensions of model files, mesh and CAD, taken when no pattern is
/// given. `.mtl` goes with `.obj`.
pub const MODEL_EXTENSIONS: [&str; 20] = [
    "stl", "3mf", "obj", "mtl", "amf", "ply", "off", "glb", "gltf", "fbx", "usdz", "dae", "blend",
    "step", "stp", "iges", "igs", "3dm", "f3d", "scad",
];

/// Extensions slicecraft's mesh tools read.
const READABLE: [&str; 2] = ["stl", "3mf"];

fn extension(name: &str) -> Option<String> {
    let (_, ext) = name.rsplit_once('.')?;
    Some(ext.to_ascii_lowercase())
}

/// Whether slicecraft's mesh tools read a file of this name.
pub fn readable(name: &str) -> bool {
    extension(name).is_some_and(|e| READABLE.contains(&e.as_str()))
}

/// The files whose names match any of `patterns` (`*` and `?`, any case);
/// without patterns, the model files.
pub fn select<'a>(model: &'a RemoteModel, patterns: &[String]) -> Result<Vec<&'a RemoteFile>> {
    let chosen: Vec<_> = model
        .files
        .iter()
        .filter(|f| {
            let name = f.name.to_ascii_lowercase();
            if patterns.is_empty() {
                extension(&name).is_some_and(|e| MODEL_EXTENSIONS.contains(&e.as_str()))
            } else {
                patterns
                    .iter()
                    .any(|p| glob(&p.to_ascii_lowercase(), &name))
            }
        })
        .collect();
    if !chosen.is_empty() {
        return Ok(chosen);
    }
    if model.files.is_empty() {
        bail!(
            "{}:{} lists no files{}",
            model.summary.provider,
            model.summary.id,
            model
                .note
                .as_deref()
                .map(|n| format!(": {n}"))
                .unwrap_or_default()
        );
    }
    let listed = model
        .files
        .iter()
        .map(|f| f.name.as_str())
        .collect::<Vec<_>>()
        .join(", ");
    if patterns.is_empty() {
        bail!(
            "{}:{} has no model file; pass file patterns (\"*\" for every file). Files: {listed}",
            model.summary.provider,
            model.summary.id
        )
    }
    bail!(
        "no file of {}:{} matches {}. Files: {listed}",
        model.summary.provider,
        model.summary.id,
        patterns.join(", ")
    )
}

/// `*` any run of characters, `?` one character.
fn glob(pattern: &str, name: &str) -> bool {
    let (p, n): (Vec<char>, Vec<char>) = (pattern.chars().collect(), name.chars().collect());
    let (mut pi, mut ni, mut star, mut mark) = (0, 0, None, 0);
    while ni < n.len() {
        if pi < p.len() && (p[pi] == '?' || p[pi] == n[ni]) {
            pi += 1;
            ni += 1;
        } else if pi < p.len() && p[pi] == '*' {
            star = Some(pi);
            mark = ni;
            pi += 1;
        } else if let Some(s) = star {
            pi = s + 1;
            mark += 1;
            ni = mark;
        } else {
            return false;
        }
    }
    p[pi..].iter().all(|&c| c == '*')
}

/// A remote name as a file name in one directory: its last path
/// component, without separators or control characters.
pub fn safe_name(name: &str) -> String {
    let last = name.rsplit(['/', '\\']).next().unwrap_or_default();
    let clean: String = last
        .chars()
        .map(|c| if c == ':' || c.is_control() { '_' } else { c })
        .collect();
    let clean = clean.trim();
    match clean {
        "" | "." | ".." => "file".into(),
        _ => clean.into(),
    }
}

/// Safe names for `files`, made unique in any case: `a.stl`, `a (2).stl`.
pub fn file_names(files: &[&RemoteFile]) -> Vec<String> {
    let mut taken = HashSet::new();
    files
        .iter()
        .map(|f| {
            let name = safe_name(&f.name);
            let (stem, ext) = match name.rfind('.') {
                Some(dot) if dot > 0 => name.split_at(dot),
                _ => (name.as_str(), ""),
            };
            let mut candidate = name.clone();
            let mut n = 1;
            while !taken.insert(candidate.to_lowercase()) {
                n += 1;
                candidate = format!("{stem} ({n}){ext}");
            }
            candidate
        })
        .collect()
}

/// The directory a model goes to under the downloads directory.
pub fn model_directory(model: &RemoteModel) -> String {
    safe_name(&format!("{}-{}", model.summary.provider, model.summary.id))
}

/// Hits per provider when the caller names no limit, and the most it may.
pub const SEARCH_LIMIT: (usize, usize) = (10, 50);

/// Search `providers` (every one when empty) for `query`, all at once. A
/// provider that fails is an entry in `errors`; without named providers,
/// those whose search lacks a credential are `skipped`.
pub fn search(
    libraries: &[Box<dyn ModelLibrary>],
    credentials: &Credentials,
    query: &str,
    providers: &[String],
    limit: Option<usize>,
) -> Result<SearchReport> {
    let query = query.trim();
    if query.is_empty() {
        bail!("search for what? query is empty");
    }
    let limit = limit.unwrap_or(SEARCH_LIMIT.0).clamp(1, SEARCH_LIMIT.1);
    if let Some(unknown) = providers.iter().find(|p| {
        !libraries
            .iter()
            .any(|l| l.info().name.eq_ignore_ascii_case(p))
    }) {
        bail!("no provider '{unknown}'. Providers: {}", names(libraries));
    }
    let mut report = SearchReport {
        query: query.into(),
        ..Default::default()
    };
    let mut asked = Vec::new();
    for library in libraries {
        let info = library.info();
        if !providers.is_empty() {
            if providers.iter().any(|p| p.eq_ignore_ascii_case(info.name)) {
                asked.push(library.as_ref());
            }
            continue;
        }
        let missing: Vec<_> = info
            .search_needs
            .iter()
            .filter(|f| credentials.get(info.name, f).is_none())
            .map(|f| credentials.where_to_set(info.name, f))
            .collect();
        if missing.is_empty() {
            asked.push(library.as_ref());
        } else {
            report.skipped.push(ProviderNote {
                provider: info.name.into(),
                message: format!("needs {}", missing.join(" and ")),
            });
        }
    }
    let answers: Vec<_> = std::thread::scope(|scope| {
        let running: Vec<_> = asked
            .iter()
            .map(|l| scope.spawn(move || l.search(query, limit)))
            .collect();
        running
            .into_iter()
            .map(|r| {
                r.join()
                    .unwrap_or_else(|_| Err(anyhow!("its search failed")))
            })
            .collect()
    });
    for (library, answer) in asked.iter().zip(answers) {
        report.asked.push(library.info().name.into());
        match answer {
            Ok(hits) => report.hits.extend(hits),
            Err(e) => report.errors.push(ProviderNote {
                provider: library.info().name.into(),
                message: format!("{e:#}"),
            }),
        }
    }
    Ok(report)
}

/// What `library_search` found.
#[derive(Debug, Clone, Default, Serialize, schemars::JsonSchema)]
pub struct SearchReport {
    /// The text searched for.
    pub query: String,
    /// Models found, provider by provider, each provider's best first.
    pub hits: Vec<RemoteSummary>,
    /// Providers asked.
    pub asked: Vec<String>,
    /// Providers not asked, and the credential each needs.
    pub skipped: Vec<ProviderNote>,
    /// Providers whose search failed, and why.
    pub errors: Vec<ProviderNote>,
}

impl SearchReport {
    /// Whether providers were asked and none answered.
    pub fn none_answered(&self) -> bool {
        !self.asked.is_empty() && self.errors.len() == self.asked.len()
    }
}

/// A message about one provider.
#[derive(Debug, Clone, Serialize, schemars::JsonSchema)]
pub struct ProviderNote {
    /// The provider.
    pub provider: String,
    /// What happened.
    pub message: String,
}

/// A library and the credentials it has.
#[derive(Debug, Clone, Serialize, schemars::JsonSchema)]
pub struct ProviderReport {
    /// The provider's name, as `PROVIDER:ID` references use it.
    pub name: String,
    /// The API base it is reached at.
    pub site: String,
    /// Which credentials it takes and what they open.
    pub about: String,
    /// Its credentials and whether each is set.
    pub credentials: Vec<CredentialReport>,
}

/// One credential of a provider. Its value is never reported.
#[derive(Debug, Clone, Serialize, schemars::JsonSchema)]
pub struct CredentialReport {
    /// The field in the secrets file.
    pub field: String,
    /// The environment variable that sets it.
    pub env: String,
    /// Whether it is set, in the environment or the secrets file.
    pub set: bool,
}

pub fn providers(
    libraries: &[Box<dyn ModelLibrary>],
    credentials: &Credentials,
) -> Vec<ProviderReport> {
    libraries
        .iter()
        .map(|l| {
            let info = l.info();
            ProviderReport {
                name: info.name.into(),
                site: info.site.clone(),
                about: info.about.into(),
                credentials: info
                    .credentials
                    .iter()
                    .map(|field| CredentialReport {
                        field: (*field).into(),
                        env: Credentials::env_name(info.name, field),
                        set: credentials.get(info.name, field).is_some(),
                    })
                    .collect(),
            }
        })
        .collect()
}

/// What `library_fetch` downloaded.
#[derive(Debug, Clone, Serialize, schemars::JsonSchema)]
pub struct FetchReport {
    /// The model, with every file it lists.
    pub model: RemoteModel,
    /// The directory the files went to.
    pub directory: String,
    /// The files written.
    pub files: Vec<FetchedFile>,
}

/// One downloaded file.
#[derive(Debug, Clone, Serialize, schemars::JsonSchema)]
pub struct FetchedFile {
    /// The name the provider lists.
    pub name: String,
    /// Where it was written.
    pub path: String,
    /// Bytes written.
    pub bytes: u64,
    /// Whether a file was there before and is now replaced.
    pub replaced: bool,
    /// Whether slicecraft's mesh tools read it (STL, 3MF); other model
    /// files are for other programs or a converter.
    pub readable: bool,
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::ports::LibraryInfo;

    struct Fake(LibraryInfo);

    impl ModelLibrary for Fake {
        fn info(&self) -> &LibraryInfo {
            &self.0
        }
        fn model_id(&self, url: &str) -> Option<String> {
            url.strip_prefix("https://fake.test/model/")
                .map(str::to_string)
        }
        fn search(&self, query: &str, limit: usize) -> Result<Vec<RemoteSummary>> {
            match query {
                "boom" => bail!("down"),
                "panic" => panic!("a provider bug"),
                _ => {}
            }
            Ok((0..limit)
                .map(|i| RemoteSummary {
                    provider: self.0.name.into(),
                    id: i.to_string(),
                    title: query.into(),
                    ..Default::default()
                })
                .collect())
        }
        fn model(&self, _: &str) -> Result<RemoteModel> {
            unreachable!()
        }
        fn download(&self, _: &RemoteFile, _: &mut dyn std::io::Write) -> Result<u64> {
            unreachable!()
        }
    }

    fn libraries() -> Vec<Box<dyn ModelLibrary>> {
        let fake = |name, search_needs| -> Box<dyn ModelLibrary> {
            Box::new(Fake(LibraryInfo {
                name,
                site: "https://api.fake.test".into(),
                about: "",
                credentials: &["token", "api_key"],
                search_needs,
            }))
        };
        vec![fake("fake", &[]), fake("locked", &["token"])]
    }

    fn model(names: &[&str]) -> RemoteModel {
        RemoteModel {
            summary: RemoteSummary {
                provider: "fake".into(),
                id: "7".into(),
                title: "T".into(),
                ..Default::default()
            },
            files: names
                .iter()
                .map(|n| RemoteFile {
                    name: (*n).into(),
                    ..Default::default()
                })
                .collect(),
            ..Default::default()
        }
    }

    #[test]
    fn references_are_provider_ids_or_page_urls() {
        let libs = libraries();
        let (l, id) = resolve(&libs, " FAKE:abc ").unwrap();
        assert_eq!((l.info().name, id.as_str()), ("fake", "abc"));
        let (_, id) = resolve(&libs, "https://fake.test/model/42").unwrap();
        assert_eq!(id, "42");
        let (_, id) = resolve(&libs, "fake.test/model/43").unwrap();
        assert_eq!(id, "43");
        let e = resolve(&libs, "https://other.test/x")
            .err()
            .unwrap()
            .to_string();
        assert!(e.contains("Providers: fake, locked"), "{e}");
        assert!(resolve(&libs, "fake:").is_err());
    }

    #[test]
    fn files_are_chosen_by_pattern_or_as_printable() {
        let m = model(&[
            "Body.STL",
            "plate.3mf",
            "readme.pdf",
            "parts.zip",
            "a.obj",
            "a.mtl",
            "cad.STEP",
            "print.gcode",
            "noext",
        ]);
        let names = |p: &[&str]| {
            let p: Vec<String> = p.iter().map(|s| s.to_string()).collect();
            select(&m, &p)
                .unwrap()
                .iter()
                .map(|f| f.name.clone())
                .collect::<Vec<_>>()
        };
        assert_eq!(
            names(&[]),
            ["Body.STL", "plate.3mf", "a.obj", "a.mtl", "cad.STEP"]
        );
        assert_eq!(names(&["*.zip", "read?e.*"]), ["readme.pdf", "parts.zip"]);
        assert_eq!(names(&["*"]).len(), 9);
        assert!(readable("x.STL") && readable("p.3mf") && !readable("a.obj") && !readable("stl"));
        let e = select(&m, &["*.glb".into()]).unwrap_err().to_string();
        assert!(e.contains("readme.pdf"), "{e}");
        let e = select(&model(&["a.pdf"]), &[]).unwrap_err().to_string();
        assert!(e.contains("\"*\""), "{e}");
    }

    #[test]
    fn globs_match_whole_names() {
        assert!(glob("*", ""));
        assert!(glob("a*b*c", "aXbYc"));
        assert!(!glob("a*b", "aXbY"));
        assert!(glob("*.stl", "x.y.stl"));
        assert!(!glob("?", ""));
    }

    #[test]
    fn remote_names_stay_in_their_directory_and_unique() {
        assert_eq!(safe_name("../../etc/passwd"), "passwd");
        assert_eq!(safe_name("a\\b\\c:d.stl"), "c_d.stl");
        assert_eq!(safe_name(".."), "file");
        assert_eq!(safe_name("dir/"), "file");
        let m = model(&["x/a.stl", "y/A.stl", "a.stl", "noext", "noext"]);
        let files: Vec<_> = m.files.iter().collect();
        assert_eq!(
            file_names(&files),
            ["a.stl", "A (2).stl", "a (3).stl", "noext", "noext (2)"]
        );
        assert_eq!(model_directory(&m), "fake-7");
    }

    #[test]
    fn credentials_come_from_the_environment_then_the_file() {
        let c = Credentials::new(
            "secrets.json",
            Some(r#"{"fake": {"token": " from-file\n", "api_key": "file-key"}}"#),
            |name| match name {
                "SLICECRAFT_FAKE_API_KEY" => Some("env-key".to_string()),
                "SLICECRAFT_FAKE_TOKEN" => Some(" ".to_string()),
                _ => None,
            },
        )
        .unwrap();
        // An empty variable falls back to the file; values are trimmed.
        assert_eq!(c.get("fake", "token").as_deref(), Some("from-file"));
        assert_eq!(c.get("fake", "api_key").as_deref(), Some("env-key"));
        let e = c.require("other", "token").unwrap_err().to_string();
        assert_eq!(
            e,
            "other needs token (set SLICECRAFT_OTHER_TOKEN or other.token in secrets.json)"
        );
        let report = providers(&libraries(), &c);
        assert!(report[0].credentials.iter().all(|c| c.set));
        let e = Credentials::new("s.json", Some(r#"{"fake": {"token": 5}}"#), |_| None)
            .err()
            .unwrap()
            .to_string();
        assert!(e.starts_with("s.json: expected"), "{e}");
        assert!(Credentials::new("s.json", None, |_| None).is_ok());
    }

    #[test]
    fn search_asks_every_ready_provider_and_keeps_failures_apart() {
        let none = Credentials::new("s.json", None, |_| None).unwrap();
        let r = search(&libraries(), &none, " gear ", &[], Some(2)).unwrap();
        assert_eq!(r.query, "gear");
        assert_eq!(r.hits.len(), 2);
        assert_eq!(r.skipped[0].provider, "locked");
        assert!(
            r.skipped[0].message.contains("SLICECRAFT_LOCKED_TOKEN"),
            "{:?}",
            r.skipped
        );
        // A named provider is asked whatever it lacks.
        let r = search(&libraries(), &none, "gear", &["LOCKED".into()], None).unwrap();
        assert_eq!((r.hits.len(), r.skipped.len()), (SEARCH_LIMIT.0, 0));
        assert_eq!(r.hits[0].provider, "locked");
        let r = search(&libraries(), &none, "boom", &[], None).unwrap();
        assert_eq!((r.hits.len(), r.errors[0].message.as_str()), (0, "down"));
        assert!(r.none_answered());
        // A provider that panics is an error of its own, not a crash.
        let r = search(&libraries(), &none, "panic", &[], None).unwrap();
        assert_eq!(r.errors[0].message, "its search failed");
        assert!(search(&libraries(), &none, " ", &[], None).is_err());
        let e = search(&libraries(), &none, "x", &["nope".into()], None).unwrap_err();
        assert!(e.to_string().contains("Providers: fake, locked"), "{e}");
    }
}
