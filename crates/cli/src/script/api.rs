//! The allowlist: every name a script can use, with its documentation page.
//!
//! Nothing reaches the engine except through [`Registrar`], which accepts only
//! names listed in [`EXPOSED`]. Each entry's page in
//! `docs/user-guide/scripting-api/` is embedded here, so a missing page does
//! not compile, and `script api` serves the same text to agents.

use rhai::packages::{
    BasicArrayPackage, BasicBlobPackage, BasicMapPackage, BasicMathPackage, CorePackage,
    LogicPackage, MoreStringPackage, Package,
};
use rhai::{Engine, FuncRegistration, RhaiNativeFunc};

use crate::commands::output::Outcome;
use crate::commands::{tools, Tool};

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Kind {
    Tools,
    Type,
    Function,
    Constant,
    Builtin,
    MapShape,
    Packages,
}

impl Kind {
    pub fn label(self) -> &'static str {
        match self {
            Self::Tools => "tools",
            Self::Type => "type",
            Self::Function => "function",
            Self::Constant => "constant",
            Self::Builtin => "built-in",
            Self::MapShape => "map shape",
            Self::Packages => "packages",
        }
    }
}

pub enum Members {
    None,
    Listed(&'static [&'static str]),
    Tools,
}

#[cfg_attr(not(test), allow(dead_code))]
pub struct Page {
    pub file: &'static str,
    pub text: &'static str,
}

pub struct Exposed {
    pub name: &'static str,
    pub kind: Kind,
    pub summary: &'static str,
    pub page: Page,
    pub members: Members,
}

impl Exposed {
    pub fn members(&self) -> Vec<&'static str> {
        match self.members {
            Members::None => Vec::new(),
            Members::Listed(names) => names.to_vec(),
            Members::Tools => script_tools().map(|tool| tool.name).collect(),
        }
    }
}

macro_rules! page {
    ($file:literal) => {
        Page {
            file: $file,
            text: include_str!(concat!(
                env!("CARGO_MANIFEST_DIR"),
                "/../../docs/user-guide/scripting-api/",
                $file
            )),
        }
    };
}

pub const INDEX: Page = page!("README.md");

/// A script cannot start a script.
const NOT_IN_SCRIPTS: &[&str] = &["script_run"];

pub fn script_tools() -> impl Iterator<Item = &'static Tool> {
    tools()
        .iter()
        .filter(|tool| !NOT_IN_SCRIPTS.contains(&tool.name))
}

pub const PACKAGES: &[&str] = &[
    "CorePackage",
    "LogicPackage",
    "BasicMathPackage",
    "BasicArrayPackage",
    "BasicBlobPackage",
    "BasicMapPackage",
    "MoreStringPackage",
];

pub static EXPOSED: &[Exposed] = &[
    Exposed {
        name: "tools",
        kind: Kind::Tools,
        summary: "Every MCP tool except script_run, as a function of the same name that takes a map of its arguments.",
        page: page!("tools.md"),
        members: Members::Tools,
    },
    Exposed {
        name: "Artifact",
        kind: Kind::Type,
        summary: "A file a command made, held in memory: a PNG picture, JSON, or text.",
        page: page!("Artifact.md"),
        members: Members::Listed(&["name", "media_type", "size", "text", "bytes", "save", "rename"]),
    },
    Exposed {
        name: "artifact",
        kind: Kind::Function,
        summary: "Make an Artifact from a name and text or a Blob.",
        page: page!("Artifact.md"),
        members: Members::None,
    },
    Exposed {
        name: "ARGS",
        kind: Kind::Constant,
        summary: "The arguments of the run, as a map.",
        page: page!("run.md"),
        members: Members::None,
    },
    Exposed {
        name: "cwd",
        kind: Kind::Function,
        summary: "The directory the script runs in.",
        page: page!("run.md"),
        members: Members::None,
    },
    Exposed {
        name: "emit",
        kind: Kind::Function,
        summary: "Return a value or an Artifact from the run.",
        page: page!("run.md"),
        members: Members::None,
    },
    Exposed {
        name: "print",
        kind: Kind::Builtin,
        summary: "Write a line to the run's output.",
        page: page!("run.md"),
        members: Members::None,
    },
    Exposed {
        name: "debug",
        kind: Kind::Builtin,
        summary: "Write a value and its line to the run's output.",
        page: page!("run.md"),
        members: Members::None,
    },
    Exposed {
        name: "read_text",
        kind: Kind::Function,
        summary: "Read a UTF-8 file inside the directory.",
        page: page!("files.md"),
        members: Members::None,
    },
    Exposed {
        name: "read_blob",
        kind: Kind::Function,
        summary: "Read a file inside the directory as a Blob.",
        page: page!("files.md"),
        members: Members::None,
    },
    Exposed {
        name: "write_text",
        kind: Kind::Function,
        summary: "Write text to a file inside the directory.",
        page: page!("files.md"),
        members: Members::None,
    },
    Exposed {
        name: "file_exists",
        kind: Kind::Function,
        summary: "Whether a path inside the directory exists.",
        page: page!("files.md"),
        members: Members::None,
    },
    Exposed {
        name: "list_files",
        kind: Kind::Function,
        summary: "File names in a directory, filtered by extension.",
        page: page!("files.md"),
        members: Members::None,
    },
    Exposed {
        name: "mem_list",
        kind: Kind::Function,
        summary: "The projects the run holds in memory under mem: names.",
        page: page!("memory.md"),
        members: Members::None,
    },
    Exposed {
        name: "mem_drop",
        kind: Kind::Function,
        summary: "Forget a memory project to free its memory.",
        page: page!("memory.md"),
        members: Members::None,
    },
    Exposed {
        name: "ToolError",
        kind: Kind::MapShape,
        summary: "The map a failed tool throws: tool, code, message, and output.",
        page: page!("ToolError.md"),
        members: Members::Listed(&["tool", "code", "message", "output"]),
    },
    Exposed {
        name: "rhai",
        kind: Kind::Packages,
        summary: "The Rhai language and the library packages that are turned on.",
        page: page!("language.md"),
        members: Members::Listed(PACKAGES),
    },
];

pub fn entry(name: &str) -> Option<&'static Exposed> {
    EXPOSED.iter().find(|entry| entry.name == name)
}

pub fn constant(name: &'static str) -> &'static str {
    require(name, &[Kind::Constant]);
    name
}

fn require(name: &str, kinds: &[Kind]) -> &'static Exposed {
    match entry(name) {
        Some(entry) if kinds.contains(&entry.kind) => entry,
        _ => panic!("'{name}' is not a {kinds:?} on the script allowlist"),
    }
}

/// The only way to put a name on a script engine.
pub struct Registrar<'e> {
    engine: &'e mut Engine,
}

impl<'e> Registrar<'e> {
    pub fn new(engine: &'e mut Engine) -> Self {
        Self { engine }
    }

    pub fn packages(&mut self) {
        for name in require("rhai", &[Kind::Packages]).members() {
            let module = match name {
                "CorePackage" => CorePackage::new().as_shared_module(),
                "LogicPackage" => LogicPackage::new().as_shared_module(),
                "BasicMathPackage" => BasicMathPackage::new().as_shared_module(),
                "BasicArrayPackage" => BasicArrayPackage::new().as_shared_module(),
                "BasicBlobPackage" => BasicBlobPackage::new().as_shared_module(),
                "BasicMapPackage" => BasicMapPackage::new().as_shared_module(),
                "MoreStringPackage" => MoreStringPackage::new().as_shared_module(),
                other => panic!("no Rhai package {other}"),
            };
            self.engine.register_global_module(module);
        }
    }

    /// One registry tool, with its documentation as doc comments and its
    /// parameter and return types. `name` must be a member of `tools`.
    pub fn tool<A: 'static, const N: usize, const X: bool, R: Clone + 'static, const F: bool>(
        &mut self,
        name: &'static str,
        comments: &[String],
        params: &[String],
        func: impl RhaiNativeFunc<A, N, X, R, F> + 'static,
    ) {
        if !require("tools", &[Kind::Tools]).members().contains(&name) {
            panic!("'{name}' is not a script tool");
        }
        FuncRegistration::new(name)
            .with_comments(comments)
            .with_params_info(params)
            .register_into_engine(self.engine, func);
    }

    /// A plugin module. Every function must be a listed function, or a
    /// method or property (`get$name`) of a listed type.
    pub fn module(&mut self, module: rhai::Module) {
        for signature in module.gen_fn_signatures_with_mapper(std::borrow::Cow::Borrowed) {
            let name = signature.split('(').next().unwrap_or_default().trim();
            let name = name.strip_prefix("get$").unwrap_or(name);
            let listed = entry(name).is_some_and(|e| e.kind == Kind::Function)
                || EXPOSED
                    .iter()
                    .any(|e| e.kind == Kind::Type && e.members().contains(&name));
            if !listed {
                panic!("'{name}' ({signature}) is not on the script allowlist");
            }
        }
        self.engine.register_global_module(module.into());
    }
}

/// `script api`: the index, one entry's page, or one tool's arguments.
pub fn describe(object: Option<&str>) -> anyhow::Result<Outcome> {
    let Some(name) = object else {
        let mut text = INDEX.text.to_string();
        text.push_str("\n## Entries\n\n");
        for e in EXPOSED {
            text.push_str(&format!(
                "- `{}` ({}): {}\n",
                e.name,
                e.kind.label(),
                e.summary
            ));
        }
        return Ok(Outcome::text(text));
    };
    if let Some(e) = entry(name) {
        let mut text = e.page.text.to_string();
        let members = e.members();
        if !members.is_empty() {
            text.push_str(&format!("\nMembers: {}\n", members.join(", ")));
        }
        return Ok(Outcome::text(text));
    }
    if let Some(tool) = script_tools().find(|t| t.name == name) {
        let mut text = format!(
            "# {}\n\n{}\n\n`{}(#{{ ... }})` takes:\n\n",
            tool.name, tool.description, tool.name
        );
        let props = tool.input_schema["properties"]
            .as_object()
            .cloned()
            .unwrap_or_default();
        let required: Vec<&str> = tool.input_schema["required"]
            .as_array()
            .map(|r| r.iter().filter_map(|v| v.as_str()).collect())
            .unwrap_or_default();
        for (key, p) in props.iter().filter(|(k, _)| k.as_str() != "cwd") {
            text.push_str(&format!(
                "- `{key}` ({}{}): {}\n",
                p["type"].as_str().unwrap_or("any"),
                if required.contains(&key.as_str()) {
                    ", required"
                } else {
                    ""
                },
                p["description"].as_str().unwrap_or("")
            ));
        }
        return Ok(Outcome::text(text));
    }
    anyhow::bail!(
        "no script object '{name}'. Known: {}, or a tool name",
        EXPOSED
            .iter()
            .map(|e| e.name)
            .collect::<Vec<_>>()
            .join(", ")
    )
}
