//! The full scripting reference, generated from the code.
//!
//! - Functions, their parameter names and types, return types, and doc
//!   comments come from Rhai's metadata of a real run's engine. Helpers and
//!   the `Artifact` type are plugin modules, so their `///` comments are that
//!   documentation.
//! - Tool functions are documented from the registry: description, argument
//!   schema, and the JSON schema of the data they return.
//! - Data structures come from `schemars`: the Rust types tools serialise,
//!   with their `///` field comments as descriptions.

use std::collections::BTreeMap;
use std::path::Path;
use std::rc::Rc;

use anyhow::{bail, Context, Result};
use schemars::{JsonSchema, SchemaGenerator};
use serde::Serialize;
use serde_json::Value;

use slicecraft_application::task::Task;

use crate::commands::output::Frontend;
use crate::commands::{results_schema, Returns, Tool};

use super::api::{script_tools, Kind, EXPOSED, PACKAGES};
use super::{engine, Limits, Session};

/// Everything a script can use, or the index of it.
#[derive(Debug, Clone, Default, Serialize, JsonSchema)]
pub struct Reference {
    /// In the index, whose entries are cut to a line: how to read one in full.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub index: Option<String>,
    /// One function per MCP tool: `name(#{ ... })` or `name()`.
    pub tools: Vec<ToolDoc>,
    /// Helper functions.
    pub functions: Vec<FunctionDoc>,
    /// Types scripts hold, with their methods and properties.
    pub types: Vec<TypeDoc>,
    /// Structures tool results are made of: maps with these fields.
    pub data_types: Vec<DataTypeDoc>,
    /// Values in every script's scope.
    pub constants: Vec<EntryDoc>,
    /// Maps with a fixed set of keys that scripts read, such as `ToolError`.
    pub map_shapes: Vec<EntryDoc>,
    /// Rhai library packages turned on.
    pub packages: Vec<String>,
    /// Rhai's own library functions, when `builtins` was asked for.
    #[serde(skip_serializing_if = "Vec::is_empty")]
    pub builtins: Vec<FunctionDoc>,
}

/// One tool function.
#[derive(Debug, Clone, Serialize, JsonSchema)]
pub struct ToolDoc {
    /// The function name, the same as the MCP tool.
    pub name: String,
    /// How to call it, for example `resin_slice(args: Map) -> Map`.
    pub signature: String,
    /// What the tool does.
    pub description: String,
    /// Keys of the argument map.
    #[serde(skip_serializing_if = "Vec::is_empty")]
    pub arguments: Vec<ArgumentDoc>,
    /// What the call returns: a data type name, `String`, or `Artifact`.
    pub returns: String,
    /// Whether the tool only reads.
    pub read_only: bool,
}

/// One key of a tool's argument map.
#[derive(Debug, Clone, Serialize, JsonSchema)]
pub struct ArgumentDoc {
    /// The key.
    pub name: String,
    /// `string`, `int`, `float`, `bool`, `string[]`, a list of values, ...
    #[serde(rename = "type")]
    pub kind: String,
    /// Whether the call fails without it.
    pub required: bool,
    /// What it means and its default.
    pub description: String,
}

/// One function, from Rhai's metadata.
#[derive(Debug, Clone, Serialize, JsonSchema)]
pub struct FunctionDoc {
    /// The function name; properties are `get$name`.
    pub name: String,
    /// Name, parameters with types, and the return type.
    pub signature: String,
    /// Parameters in order.
    #[serde(skip_serializing_if = "Vec::is_empty")]
    pub params: Vec<ParamDoc>,
    /// Rhai type of the result; `()` for none.
    pub returns: String,
    /// The function's doc comment.
    pub doc: String,
}

/// One parameter.
#[derive(Debug, Clone, Serialize, JsonSchema)]
pub struct ParamDoc {
    /// The parameter name.
    pub name: String,
    /// The Rhai type: String, int, float, bool, Array, Map, Blob, Artifact, Dynamic.
    #[serde(rename = "type")]
    pub kind: String,
}

/// A type scripts hold.
#[derive(Debug, Clone, Serialize, JsonSchema)]
pub struct TypeDoc {
    /// The type name.
    pub name: String,
    /// The type's doc comment.
    pub doc: String,
    /// Methods and properties.
    pub members: Vec<MemberDoc>,
}

/// A method or property of a type.
#[derive(Debug, Clone, Serialize, JsonSchema)]
pub struct MemberDoc {
    /// The member name.
    pub name: String,
    /// `property` (read as `value.name`) or `method` (called as `value.name(...)`).
    pub kind: String,
    /// How to use it.
    pub signature: String,
    /// The Rhai type it gives.
    pub returns: String,
    /// The member's doc comment.
    pub doc: String,
}

/// A structure results are made of.
#[derive(Debug, Clone, Serialize, JsonSchema)]
pub struct DataTypeDoc {
    /// The type name results and other types refer to.
    pub name: String,
    /// The type's doc comment.
    pub doc: String,
    /// Map keys, for structures.
    #[serde(skip_serializing_if = "Vec::is_empty")]
    pub fields: Vec<FieldDoc>,
    /// The forms it takes, for enums: values or variant shapes.
    #[serde(skip_serializing_if = "Vec::is_empty")]
    pub variants: Vec<FieldDoc>,
}

/// A field of a structure, or a form of an enum.
#[derive(Debug, Clone, Serialize, JsonSchema)]
pub struct FieldDoc {
    /// The map key, or the enum value.
    pub name: String,
    /// Its type.
    #[serde(rename = "type")]
    pub kind: String,
    /// False when the key may be missing or null.
    pub required: bool,
    /// The field's doc comment.
    pub doc: String,
}

/// An allowlist entry that is not a function.
#[derive(Debug, Clone, Serialize, JsonSchema)]
pub struct EntryDoc {
    /// The name.
    pub name: String,
    /// What it is.
    pub summary: String,
    /// Its keys or members.
    pub members: Vec<String>,
}

/// Build the reference. `object` keeps one entry; `builtins` adds Rhai's library.
pub fn build(cwd: &Path, object: Option<&str>, builtins: bool) -> Result<Reference> {
    let session = Rc::new(Session::new(cwd, Frontend::Mcp, None, Task::FREE));
    let engine = engine::build(&session, &Limits::default(), cwd);
    let metadata: Value = serde_json::from_str(&engine.gen_fn_metadata_to_json(builtins)?)
        .context("Rhai metadata is not JSON")?;
    let mut generator = results_schema();
    let mut reference = Reference {
        tools: script_tools()
            .map(|t| tool_doc(t, &mut generator))
            .collect(),
        packages: PACKAGES.iter().map(|p| p.to_string()).collect(),
        ..Reference::default()
    };
    let custom: BTreeMap<String, String> = metadata["customTypes"]
        .as_array()
        .into_iter()
        .flatten()
        .map(|t| {
            (
                t["displayName"].as_str().unwrap_or_default().to_string(),
                doc_text(&t["docComments"]),
            )
        })
        .collect();
    let mut types: BTreeMap<String, TypeDoc> = EXPOSED
        .iter()
        .filter(|e| e.kind == Kind::Type)
        .map(|e| {
            let doc = custom
                .get(e.name)
                .cloned()
                .unwrap_or_else(|| e.summary.to_string());
            (
                e.name.to_string(),
                TypeDoc {
                    name: e.name.into(),
                    doc,
                    members: Vec::new(),
                },
            )
        })
        .collect();
    let tool_names: Vec<&str> = script_tools().map(|t| t.name).collect();
    for f in metadata["functions"].as_array().into_iter().flatten() {
        let name = f["name"].as_str().unwrap_or_default();
        if tool_names.contains(&name) {
            continue;
        }
        let doc = function_doc(f);
        let owner = doc
            .params
            .first()
            .map(|p| p.kind.clone())
            .filter(|k| types.contains_key(k));
        let listed = EXPOSED
            .iter()
            .any(|e| e.kind == Kind::Function && e.name == name);
        if let (Some(owner), false) = (owner, listed) {
            let property = name.starts_with("get$");
            let member = name.trim_start_matches("get$").to_string();
            let args: Vec<String> = doc.params[1..]
                .iter()
                .map(|p| format!("{}: {}", p.name, p.kind))
                .collect();
            types
                .get_mut(&owner)
                .expect("owner")
                .members
                .push(MemberDoc {
                    signature: if property {
                        format!("{owner}.{member} -> {}", doc.returns)
                    } else {
                        format!("{owner}.{member}({}) -> {}", args.join(", "), doc.returns)
                    },
                    name: member,
                    kind: if property { "property" } else { "method" }.into(),
                    returns: doc.returns,
                    doc: doc.doc,
                });
        } else if listed {
            reference.functions.push(doc);
        } else {
            reference.builtins.push(doc);
        }
    }
    reference.types = types.into_values().collect();
    reference.data_types = data_types(&mut generator);
    for e in EXPOSED {
        let entry = EntryDoc {
            name: e.name.into(),
            summary: e.summary.into(),
            members: e.members().iter().map(|m| m.to_string()).collect(),
        };
        match e.kind {
            Kind::Constant | Kind::Builtin => reference.constants.push(entry),
            Kind::MapShape => reference.map_shapes.push(entry),
            _ => {}
        }
    }
    if let Some(name) = object {
        reference = only(reference, name)?;
    }
    Ok(reference)
}

/// The first sentence of a description, whose lines are wrapped comments.
fn first_sentence(text: &str) -> String {
    let paragraph: Vec<&str> = text
        .lines()
        .map(str::trim)
        .take_while(|l| !l.is_empty() && !l.starts_with(['#', '`', '-']))
        .collect();
    let line = paragraph.join(" ");
    match line.find(". ") {
        Some(end) => line[..=end].to_string(),
        None => line.to_string(),
    }
}

/// The reference cut to a line per entry: names, signatures, and what each
/// is for, without arguments, members, and fields.
pub fn index(mut r: Reference) -> Reference {
    r.index = Some(
        "Each entry is cut to a line. script_reference with object NAME (a tool, function, type, or data type) gives it in full, with a tool's arguments and the fields of what it returns; all gives every entry in full.".into(),
    );
    for t in &mut r.tools {
        t.description = first_sentence(&t.description);
        t.arguments.clear();
    }
    for f in r.functions.iter_mut().chain(&mut r.builtins) {
        f.doc = first_sentence(&f.doc);
        f.params.clear();
    }
    for t in &mut r.types {
        t.doc = first_sentence(&t.doc);
        for m in &mut t.members {
            m.doc = first_sentence(&m.doc);
        }
    }
    for d in &mut r.data_types {
        d.doc = first_sentence(&d.doc);
        d.fields.clear();
        d.variants.clear();
    }
    r
}

/// Keep the one entry called `name`, and the data types it refers to.
fn only(r: Reference, name: &str) -> Result<Reference> {
    let mut out = Reference {
        index: None,
        tools: r.tools.iter().filter(|t| t.name == name).cloned().collect(),
        functions: r
            .functions
            .iter()
            .filter(|f| f.name == name)
            .cloned()
            .collect(),
        types: r
            .types
            .iter()
            .filter_map(|t| {
                // `Artifact`, `Artifact.save`, or just `save`.
                let member = name.strip_prefix(&format!("{}.", t.name)).unwrap_or(name);
                if t.name == name {
                    Some(t.clone())
                } else if t.members.iter().any(|m| m.name == member) {
                    let members = t
                        .members
                        .iter()
                        .filter(|m| m.name == member)
                        .cloned()
                        .collect();
                    Some(TypeDoc {
                        members,
                        ..t.clone()
                    })
                } else {
                    None
                }
            })
            .collect(),
        data_types: r
            .data_types
            .iter()
            .filter(|t| t.name == name)
            .cloned()
            .collect(),
        constants: r
            .constants
            .iter()
            .filter(|c| c.name == name)
            .cloned()
            .collect(),
        map_shapes: r
            .map_shapes
            .iter()
            .filter(|c| c.name == name)
            .cloned()
            .collect(),
        builtins: r
            .builtins
            .iter()
            .filter(|f| f.name == name)
            .cloned()
            .collect(),
        packages: if name == "rhai" {
            r.packages.clone()
        } else {
            Vec::new()
        },
    };
    // A tool's result type, and the types inside it, come along.
    let mut wanted: Vec<String> = out.tools.iter().map(|t| t.returns.clone()).collect();
    wanted.extend(
        out.data_types
            .iter()
            .flat_map(|d| d.fields.iter().chain(&d.variants).map(|f| f.kind.clone())),
    );
    let mut seen: Vec<String> = out.data_types.iter().map(|d| d.name.clone()).collect();
    while let Some(text) = wanted.pop() {
        for d in &r.data_types {
            if !seen.contains(&d.name) && mentions(&text, &d.name) {
                seen.push(d.name.clone());
                wanted.extend(d.fields.iter().chain(&d.variants).map(|f| f.kind.clone()));
                out.data_types.push(d.clone());
            }
        }
    }
    let empty = out.tools.is_empty()
        && out.functions.is_empty()
        && out.types.is_empty()
        && out.data_types.is_empty()
        && out.constants.is_empty()
        && out.map_shapes.is_empty()
        && out.builtins.is_empty()
        && out.packages.is_empty();
    if empty {
        let names = |it: &mut dyn Iterator<Item = &str>| {
            let mut v: Vec<&str> = it.collect();
            v.sort_unstable();
            v.dedup();
            v.join(", ")
        };
        bail!(
            "nothing called '{name}'. Tools: {}; functions: {}; types: {} (and their members); data types: {}",
            names(&mut r.tools.iter().map(|t| t.name.as_str())),
            names(&mut r.functions.iter().map(|t| t.name.as_str())),
            names(&mut r.types.iter().map(|t| t.name.as_str())),
            names(&mut r.data_types.iter().map(|t| t.name.as_str()))
        );
    }
    Ok(out)
}

/// Whether the type text `text` names `name` as a whole word.
fn mentions(text: &str, name: &str) -> bool {
    text.split(|c: char| !c.is_alphanumeric() && c != '_')
        .any(|w| w == name)
}

fn doc_text(comments: &Value) -> String {
    comments
        .as_array()
        .into_iter()
        .flatten()
        .filter_map(Value::as_str)
        .flat_map(str::lines)
        .map(|l| {
            let l = l.trim_start();
            let l = l
                .strip_prefix("///")
                .or_else(|| l.strip_prefix("//!"))
                .unwrap_or(l);
            l.strip_prefix(' ').unwrap_or(l)
        })
        .collect::<Vec<_>>()
        .join("\n")
        .trim()
        .to_string()
}

/// A Rust or Rhai type name as scripts see it.
fn rhai_type(t: &str) -> String {
    let t = t
        .trim()
        .trim_start_matches("&mut ")
        .trim_start_matches('&')
        .trim();
    match t {
        "" => "?".into(),
        "str" | "String" | "ImmutableString" => "String".into(),
        "i64" | "INT" => "int".into(),
        "f64" | "FLOAT" => "float".into(),
        "()" => "()".into(),
        other => other.rsplit("::").next().unwrap_or(other).to_string(),
    }
}

fn function_doc(f: &Value) -> FunctionDoc {
    let name = f["name"].as_str().unwrap_or_default().to_string();
    let params: Vec<ParamDoc> = f["params"]
        .as_array()
        .into_iter()
        .flatten()
        .map(|p| ParamDoc {
            name: p["name"].as_str().unwrap_or("_").to_string(),
            kind: rhai_type(p["type"].as_str().unwrap_or("")),
        })
        .collect();
    let returns = match f["returnType"].as_str() {
        None | Some("") => "()".to_string(),
        Some(t) => rhai_type(
            t.trim_start_matches("Result<")
                .split(',')
                .next()
                .unwrap_or(t),
        ),
    };
    let shown = params
        .iter()
        .map(|p| format!("{}: {}", p.name, p.kind))
        .collect::<Vec<_>>()
        .join(", ");
    FunctionDoc {
        signature: format!("{}({shown}) -> {returns}", name.trim_start_matches("get$")),
        name,
        params,
        returns,
        doc: doc_text(&f["docComments"]),
    }
}

fn tool_doc(tool: &Tool, generator: &mut SchemaGenerator) -> ToolDoc {
    let required: Vec<&str> = tool.input_schema["required"]
        .as_array()
        .map(|r| r.iter().filter_map(Value::as_str).collect())
        .unwrap_or_default();
    let arguments = tool.input_schema["properties"]
        .as_object()
        .into_iter()
        .flatten()
        .filter(|(k, _)| k.as_str() != "cwd")
        .map(|(k, p)| ArgumentDoc {
            name: k.clone(),
            kind: type_text(p),
            required: required.contains(&k.as_str()),
            description: p["description"].as_str().unwrap_or("").to_string(),
        })
        .collect();
    let returns = returns_text(tool.returns, generator);
    let rhai = tool.returns.rhai_type(generator);
    ToolDoc {
        name: tool.name.into(),
        signature: format!("{}(args: Map) -> {rhai}", tool.name),
        description: tool.description.into(),
        arguments,
        returns,
        read_only: tool.read_only,
    }
}

fn returns_text(returns: Returns, generator: &mut SchemaGenerator) -> String {
    match returns {
        Returns::Data(schema) => type_text(schema(generator).as_value()),
        Returns::Pictured(schema) => format!(
            "{} with picture: Artifact (PNG)",
            type_text(schema(generator).as_value())
        ),
        Returns::Text => "String".into(),
        Returns::Picture => "Artifact".into(),
        Returns::Run => "what the script emits".into(),
    }
}

/// A tool's doc comment for the Rhai metadata.
pub fn tool_comments(tool: &Tool, generator: &mut SchemaGenerator) -> String {
    let doc = tool_doc(tool, generator);
    let mut lines = vec![
        doc.description.clone(),
        String::new(),
        "Arguments, as a map; cwd is set by the run:".into(),
    ];
    for a in &doc.arguments {
        lines.push(format!(
            "- `{}` ({}{}): {}",
            a.name,
            a.kind,
            if a.required { ", required" } else { "" },
            a.description
        ));
    }
    lines.push(String::new());
    lines.push(format!(
        "Returns: {}. A failed call throws a ToolError map.",
        doc.returns
    ));
    lines
        .iter()
        .map(|l| format!("/// {l}").trim_end().to_string())
        .collect::<Vec<_>>()
        .join("\n")
}

/// A JSON schema as a short type: `int`, `string[]`, `SliceSummary`,
/// `"goo"`, `map<string, int>`.
pub fn type_text(schema: &Value) -> String {
    if schema == &Value::Bool(true) {
        return "any".into();
    }
    let mut parts: Vec<String> = Vec::new();
    if let Some(r) = schema["$ref"].as_str() {
        parts.push(r.rsplit('/').next().unwrap_or(r).to_string());
    }
    if let Some(values) = schema["enum"].as_array() {
        return values
            .iter()
            .map(|v| v.to_string())
            .collect::<Vec<_>>()
            .join(" | ");
    }
    if let Some(c) = schema.get("const") {
        return c.to_string();
    }
    for key in ["oneOf", "anyOf"] {
        if let Some(options) = schema[key].as_array() {
            let mut texts: Vec<String> = options.iter().map(type_text).collect();
            texts.dedup();
            parts.push(texts.join(" | "));
        }
    }
    if let Some(all) = schema["allOf"].as_array() {
        parts.extend(all.iter().map(type_text));
    }
    let kinds: Vec<&str> = match &schema["type"] {
        Value::String(s) => vec![s.as_str()],
        Value::Array(a) => a.iter().filter_map(Value::as_str).collect(),
        _ => Vec::new(),
    };
    let mut alternatives = Vec::new();
    for kind in kinds {
        alternatives.push(match kind {
            "integer" => "int".to_string(),
            "number" => "float".to_string(),
            "boolean" => "bool".to_string(),
            "string" => "string".to_string(),
            "null" => "null".to_string(),
            "array" => {
                if let Some(items) = schema["prefixItems"].as_array() {
                    format!(
                        "[{}]",
                        items.iter().map(type_text).collect::<Vec<_>>().join(", ")
                    )
                } else if schema["items"].is_null() {
                    "array".into()
                } else {
                    let inner = type_text(&schema["items"]);
                    if inner.contains(' ') {
                        format!("({inner})[]")
                    } else {
                        format!("{inner}[]")
                    }
                }
            }
            "object" => match schema["properties"].as_object() {
                Some(props) if !props.is_empty() => {
                    let fields: Vec<String> = props
                        .iter()
                        .map(|(k, v)| format!("{k}: {}", type_text(v)))
                        .collect();
                    format!("{{ {} }}", fields.join(", "))
                }
                _ => match schema.get("additionalProperties") {
                    Some(v) if v.is_object() => format!("map<string, {}>", type_text(v)),
                    _ => "map".into(),
                },
            },
            other => other.to_string(),
        });
    }
    if !alternatives.is_empty() {
        parts.push(alternatives.join(" | "));
    }
    if parts.is_empty() {
        "any".into()
    } else {
        parts.join(" & ")
    }
}

/// Every structure the tools' results refer to.
fn data_types(generator: &mut SchemaGenerator) -> Vec<DataTypeDoc> {
    let mut out: Vec<DataTypeDoc> = generator
        .definitions()
        .iter()
        .map(|(name, schema)| {
            let required: Vec<&str> = schema["required"]
                .as_array()
                .map(|r| r.iter().filter_map(Value::as_str).collect())
                .unwrap_or_default();
            let fields = schema["properties"]
                .as_object()
                .into_iter()
                .flatten()
                .map(|(k, v)| FieldDoc {
                    name: k.clone(),
                    kind: type_text(v),
                    required: required.contains(&k.as_str()) && !type_text(v).ends_with("| null"),
                    doc: v["description"].as_str().unwrap_or("").to_string(),
                })
                .collect();
            let variants = ["oneOf", "anyOf"]
                .iter()
                .flat_map(|k| schema[*k].as_array().into_iter().flatten())
                .chain(schema["enum"].as_array().into_iter().flatten())
                .map(|v| FieldDoc {
                    name: v["const"].as_str().or(v.as_str()).unwrap_or("").to_string(),
                    kind: type_text(v),
                    required: true,
                    doc: v["description"].as_str().unwrap_or("").to_string(),
                })
                .collect();
            DataTypeDoc {
                name: name.clone(),
                doc: schema["description"].as_str().unwrap_or("").to_string(),
                fields,
                variants,
            }
        })
        .collect();
    out.sort_by(|a, b| a.name.cmp(&b.name));
    out
}

/// The index as Markdown: a bullet per entry.
fn index_markdown(r: &Reference, how: &str) -> String {
    let mut o = format!("{how}\n");
    let mut section = |title: &str, lines: Vec<String>| {
        if !lines.is_empty() {
            o.push_str(&format!("\n# {title}\n\n{}\n", lines.join("\n")));
        }
    };
    let line = |code: &str, doc: &str| {
        if doc.is_empty() {
            format!("- `{code}`")
        } else {
            format!("- `{code}`: {}", doc.replace('\n', " "))
        }
    };
    section(
        "Tools: name(#{ key: value, ... })",
        r.tools
            .iter()
            .map(|t| line(&format!("{} -> {}", t.name, t.returns), &t.description))
            .collect(),
    );
    section(
        "Functions",
        r.functions
            .iter()
            .map(|f| line(&f.signature, &f.doc))
            .collect(),
    );
    section(
        "Types",
        r.types
            .iter()
            .flat_map(|t| {
                std::iter::once(line(&t.name, &t.doc)).chain(
                    t.members
                        .iter()
                        .map(|m| format!("  {}", line(&m.signature, &m.doc))),
                )
            })
            .collect(),
    );
    let names = |it: Vec<&str>| {
        if it.is_empty() {
            Vec::new()
        } else {
            vec![it.join(", ")]
        }
    };
    section(
        "Data types",
        names(r.data_types.iter().map(|d| d.name.as_str()).collect()),
    );
    let entries = |list: &[EntryDoc]| {
        list.iter()
            .map(|e| line(&e.name, &e.summary))
            .collect::<Vec<_>>()
    };
    section("Constants and built-ins", entries(&r.constants));
    section("Map shapes", entries(&r.map_shapes));
    section(
        "Rhai built-in functions",
        r.builtins
            .iter()
            .map(|f| line(&f.signature, &f.doc))
            .collect(),
    );
    o
}

/// The reference as Markdown, for people and for agents reading text.
pub fn markdown(r: &Reference) -> String {
    if let Some(how) = &r.index {
        return index_markdown(r, how);
    }
    let mut o = String::new();
    let cell = |s: &str| s.replace('|', "\\|").replace('\n', " ");
    if !r.tools.is_empty() {
        o.push_str("# Tools\n\nCall a tool as `name(#{ key: value, ... })`, or `name()` without arguments. `cwd` is set by the run. Tools with a `format` return data to scripts. A failed call throws a `ToolError` map.\n\n");
        for t in &r.tools {
            o.push_str(&format!(
                "## {}\n\n`{}`{}\n\n{}\n\n",
                t.name,
                t.signature,
                if t.read_only { " — reads only" } else { "" },
                t.description
            ));
            if !t.arguments.is_empty() {
                o.push_str("| argument | type | required | description |\n|---|---|---|---|\n");
                for a in &t.arguments {
                    o.push_str(&format!(
                        "| `{}` | `{}` | {} | {} |\n",
                        a.name,
                        cell(&a.kind),
                        if a.required { "yes" } else { "" },
                        cell(&a.description)
                    ));
                }
                o.push('\n');
            }
            o.push_str(&format!("Returns `{}`.\n\n", t.returns));
        }
    }
    if !r.functions.is_empty() {
        o.push_str("# Functions\n\n");
        for f in &r.functions {
            o.push_str(&format!(
                "## {}\n\n`{}`\n\n{}\n\n",
                f.name, f.signature, f.doc
            ));
        }
    }
    if !r.types.is_empty() {
        o.push_str("# Types\n\n");
        for t in &r.types {
            o.push_str(&format!(
                "## {}\n\n{}\n\n| member | kind | signature | description |\n|---|---|---|---|\n",
                t.name, t.doc
            ));
            for m in &t.members {
                o.push_str(&format!(
                    "| `{}` | {} | `{}` | {} |\n",
                    m.name,
                    m.kind,
                    cell(&m.signature),
                    cell(&m.doc)
                ));
            }
            o.push('\n');
        }
    }
    if !r.data_types.is_empty() {
        o.push_str("# Data types\n\nThe maps and values tool results are made of. A field that is not required may be missing or `()`.\n\n");
        for d in &r.data_types {
            o.push_str(&format!("## {}\n\n", d.name));
            if !d.doc.is_empty() {
                o.push_str(&format!("{}\n\n", d.doc));
            }
            if !d.fields.is_empty() {
                o.push_str("| field | type | required | description |\n|---|---|---|---|\n");
                for f in &d.fields {
                    o.push_str(&format!(
                        "| `{}` | `{}` | {} | {} |\n",
                        f.name,
                        cell(&f.kind),
                        if f.required { "yes" } else { "" },
                        cell(&f.doc)
                    ));
                }
                o.push('\n');
            }
            if !d.variants.is_empty() {
                o.push_str("One of:\n\n");
                for v in &d.variants {
                    o.push_str(&format!(
                        "- `{}`{}\n",
                        v.kind,
                        if v.doc.is_empty() {
                            String::new()
                        } else {
                            format!(": {}", v.doc.replace('\n', " "))
                        }
                    ));
                }
                o.push('\n');
            }
        }
    }
    for (title, entries) in [
        ("Constants and built-ins", &r.constants),
        ("Map shapes", &r.map_shapes),
    ] {
        if !entries.is_empty() {
            o.push_str(&format!("# {title}\n\n"));
            for e in entries {
                o.push_str(&format!(
                    "- `{}`: {}{}\n",
                    e.name,
                    e.summary,
                    if e.members.is_empty() {
                        String::new()
                    } else {
                        format!(" Keys: {}.", e.members.join(", "))
                    }
                ));
            }
            o.push('\n');
        }
    }
    if !r.packages.is_empty() {
        o.push_str(&format!(
            "# Rhai packages\n\n{}. `script_reference` with `builtins` lists their functions.\n\n",
            r.packages.join(", ")
        ));
    }
    if !r.builtins.is_empty() {
        o.push_str("# Rhai built-in functions\n\n");
        for f in &r.builtins {
            let doc = f.doc.lines().next().unwrap_or("");
            o.push_str(&format!(
                "- `{}`{}\n",
                f.signature,
                if doc.is_empty() {
                    String::new()
                } else {
                    format!(": {doc}")
                }
            ));
        }
    }
    o
}
