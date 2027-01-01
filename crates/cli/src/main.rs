//! slicecraft — 3MF projects and resin slice files for people and AI
//! agents, as a CLI, an MCP server, and Rhai scripts.

use std::io::Write;
use std::path::PathBuf;

use clap::{Parser, Subcommand};

use crate::commands::files::Files;
use crate::commands::output::{Frontend, Outcome};
use crate::commands::{fdm, gcode, library, mesh, printers, resin, script as script_cmd, skills};

mod commands;
mod script;

#[derive(Parser)]
#[command(
    name = "slicecraft",
    version,
    about = "3MF projects and resin slicing for the CLI, MCP, and scripts"
)]
struct Cli {
    /// Working directory. Relative paths and slicecraft.yaml are resolved from it.
    #[arg(long, global = true)]
    cwd: Option<PathBuf>,
    #[command(subcommand)]
    command: Command,
}

#[derive(Subcommand)]
enum Command {
    /// Printers slicecraft knows.
    Printers {
        #[command(subcommand)]
        kind: PrintersKind,
    },
    /// Models from online libraries: Printables, MakerWorld, Thingiverse, Cults3D, Meshy, PrintStash.
    Library {
        #[command(subcommand)]
        kind: LibraryKind,
    },
    /// STL and 3MF models.
    Mesh {
        #[command(subcommand)]
        kind: MeshKind,
    },
    /// Resin printing: slice to .goo, work with slice files, and write CHITUBOX projects.
    Resin {
        #[command(subcommand)]
        kind: ResinKind,
    },
    /// Multi-filament FDM projects for OrcaSlicer and ElegooSlicer.
    Fdm {
        #[command(subcommand)]
        kind: FdmKind,
    },
    /// Rhai scripts over the same commands.
    Script {
        #[command(subcommand)]
        kind: ScriptKind,
    },
    /// Agent skills bundled in this binary.
    Skills {
        #[command(subcommand)]
        kind: SkillsKind,
    },
    /// Serve every command as an MCP tool on standard input and output.
    Mcp,
}

#[derive(Subcommand)]
enum PrintersKind {
    /// List the printers.
    List(printers::ListArgs),
    /// Show one printer.
    Show(printers::ShowArgs),
}

#[derive(Subcommand)]
enum LibraryKind {
    /// The libraries, their addresses, and which credentials are set.
    Providers(library::ProvidersArgs),
    /// Models matching words, across libraries.
    Search(library::SearchArgs),
    /// A model and its files.
    Files(library::FilesArgs),
    /// Download a model's files.
    Fetch(library::FetchArgs),
}

#[derive(Subcommand)]
enum MeshKind {
    /// Size, volume, and whether the mesh is closed.
    Info(mesh::InfoArgs),
    /// Width, depth, and height of a model, its objects, and parts, and how far it fits a printer.
    Size(mesh::SizeArgs),
    /// Scale, rotate, mirror, move, centre, or drop, into a new file.
    Transform(mesh::TransformArgs),
    /// Scale a model, objects, or parts to a factor, a size in mm, or a box, keeping proportions.
    Scale(mesh::ScaleArgs),
    /// STL to 3MF and back.
    Convert(mesh::ConvertArgs),
    /// A shaded PNG of the model.
    Render(mesh::RenderArgs),
}

#[derive(Subcommand)]
enum ResinKind {
    /// Slice a model into a .goo file.
    Slice(resin::SliceArgs),
    /// What a slice file holds.
    Info(resin::InfoArgs),
    /// One layer as a PNG.
    Layer(resin::LayerArgs),
    /// The preview picture of a slice file.
    Preview(resin::PreviewArgs),
    /// Copy a slice file with new settings.
    Edit(resin::EditArgs),
    /// The settings a slice starts from.
    Settings(resin::SettingsArgs),
    /// Regions that start in mid-air, layer by layer.
    Islands(resin::IslandsArgs),
    /// Lift a model above a pad and hold it on a tree of supports.
    Supports(resin::SupportsArgs),
    /// Write a CHITUBOX project with supports, and a profile with the settings.
    Project(resin::ProjectArgs),
}

#[derive(Subcommand)]
enum FdmKind {
    /// Build a project 3MF with objects and parts on filament slots.
    Project(fdm::ProjectArgs),
    /// Give a project other slicer settings, keeping its objects.
    Settings(fdm::SettingsArgs),
    /// Rename, retype, add, remove parts; per-object settings.
    Edit(fdm::EditArgs),
    /// Slice a project headless with ElegooSlicer or OrcaSlicer.
    Slice(fdm::SliceArgs),
    /// A picture and the facts of one layer of sliced G-code.
    Layer(gcode::LayerArgs),
    /// Find what sliced G-code prints in the air, in every layer.
    Islands(gcode::IslandsArgs),
    /// Printer, filaments, objects, and paint of a project.
    Info(fdm::InfoArgs),
    /// Put objects or parts on filament slots.
    Assign(fdm::AssignArgs),
    /// Paint triangles with a filament by height, box, or direction.
    Paint(fdm::PaintArgs),
    /// Add a PNG thumbnail block to G-code.
    Thumbnail(fdm::ThumbnailArgs),
    /// Write a project to a file (in scripts, a memory project).
    Save(fdm::SaveArgs),
}

#[derive(Subcommand)]
enum ScriptKind {
    /// Run a script. Every MCP tool is a function in it.
    Run(script_cmd::RunArgs),
    /// List the scripts named in slicecraft.yaml.
    List(script_cmd::ListArgs),
    /// Document the names a script can use.
    Api(script_cmd::ApiArgs),
    /// The full reference: functions, arguments, types, and doc comments from the code.
    Reference(script_cmd::ReferenceArgs),
}

#[derive(Subcommand)]
enum SkillsKind {
    /// Write the bundled skills into .claude/skills.
    Install(skills::InstallArgs),
}

fn main() {
    let cli = Cli::parse();
    let cwd = match cli
        .cwd
        .clone()
        .map_or_else(std::env::current_dir, std::fs::canonicalize)
    {
        Ok(cwd) => cwd,
        Err(err) => {
            eprintln!("slicecraft: working directory: {err}");
            std::process::exit(2);
        }
    };
    // `inline` outputs on the CLI go to the current directory: make that cwd.
    if cli.cwd.is_some() {
        if let Err(err) = std::env::set_current_dir(&cwd) {
            eprintln!("slicecraft: working directory: {err}");
            std::process::exit(2);
        }
    }
    let files = Files::DISK.for_task(commands::progress::terminal());
    let outcome = match cli.command {
        Command::Mcp => match commands::mcp::serve() {
            Ok(()) => return,
            Err(err) => Outcome::error(1, format!("slicecraft: mcp: {err:#}\n")),
        },
        Command::Printers { kind } => match kind {
            PrintersKind::List(a) => printers::list(&cwd, &files, &a),
            PrintersKind::Show(a) => printers::show(&cwd, &files, &a),
        },
        Command::Library { kind } => match kind {
            LibraryKind::Providers(a) => library::providers(&cwd, &files, &a),
            LibraryKind::Search(a) => library::search(&cwd, &files, &a),
            LibraryKind::Files(a) => library::files(&cwd, &files, &a),
            LibraryKind::Fetch(a) => library::fetch(&cwd, &files, &a),
        },
        Command::Mesh { kind } => match kind {
            MeshKind::Info(a) => mesh::info(&cwd, &files, &a),
            MeshKind::Size(a) => mesh::size(&cwd, &files, &a),
            MeshKind::Scale(a) => mesh::scale(&cwd, &files, &a),
            MeshKind::Transform(a) => mesh::transform(&cwd, &files, &a),
            MeshKind::Convert(a) => mesh::convert(&cwd, &files, &a),
            MeshKind::Render(a) => mesh::render(&cwd, &files, &a),
        },
        Command::Resin { kind } => match kind {
            ResinKind::Slice(a) => resin::slice(&cwd, &files, &a),
            ResinKind::Info(a) => resin::info(&cwd, &files, &a),
            ResinKind::Layer(a) => resin::layer(&cwd, &a),
            ResinKind::Preview(a) => resin::preview(&cwd, &a),
            ResinKind::Edit(a) => resin::edit(&cwd, &files, &a),
            ResinKind::Settings(a) => resin::settings_list(&cwd, &files, &a),
            ResinKind::Islands(a) => resin::islands(&cwd, &files, &a),
            ResinKind::Supports(a) => resin::supports(&cwd, &files, &a),
            ResinKind::Project(a) => resin::project(&cwd, &files, &a),
        },
        Command::Fdm { kind } => match kind {
            FdmKind::Project(a) => fdm::project(&cwd, &files, &a),
            FdmKind::Settings(a) => fdm::settings_cmd(&cwd, &files, &a),
            FdmKind::Edit(a) => fdm::edit(&cwd, &files, &a),
            FdmKind::Slice(a) => fdm::slice(&cwd, &files, &a),
            FdmKind::Layer(a) => gcode::layer(&cwd, &files, &a),
            FdmKind::Islands(a) => gcode::islands(&cwd, &files, &a),
            FdmKind::Info(a) => fdm::info(&cwd, &files, &a),
            FdmKind::Assign(a) => fdm::assign(&cwd, &files, &a),
            FdmKind::Paint(a) => fdm::paint(&cwd, &files, &a),
            FdmKind::Thumbnail(a) => fdm::thumbnail(&cwd, &files, &a),
            FdmKind::Save(a) => fdm::save(&cwd, &files, &a),
        },
        Command::Script { kind } => match kind {
            ScriptKind::Run(a) => script_cmd::run(&cwd, &a, Frontend::Cli, files.task()),
            ScriptKind::List(a) => script_cmd::list(&cwd, &files, &a),
            ScriptKind::Api(a) => script_cmd::api(&cwd, &a),
            ScriptKind::Reference(a) => script_cmd::reference(&cwd, &files, &a),
        },
        Command::Skills { kind } => match kind {
            SkillsKind::Install(a) => skills::install(&cwd, &a),
        },
    };
    let output = outcome.deliver(Frontend::Cli);
    let mut stdout = std::io::stdout().lock();
    let _ = stdout.write_all(output.stdout.as_bytes());
    let _ = stdout.flush();
    eprint!("{}", output.stderr);
    std::process::exit(output.code);
}
