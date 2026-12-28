//! What the use cases need from the outside, as traits. Adapters implement
//! them; the composition root passes them in as `&dyn Trait`.

mod library;
mod project;
mod render;
mod resin;
mod slicer;

pub use library::{
    Handle, LibraryInfo, ModelLibrary, PrintDetails, RemoteFile, RemoteModel, RemoteSummary,
};
pub use project::{MadeProfile, ProfileWritten, ResinProfiles, ResinProjects};
pub use render::PreviewRenderer;
pub use resin::{LayerEncoder, LayerRecord, ResinFiles, SliceInfo, SliceReader, SliceWriter};
pub use slicer::{FdmSlicer, PresetKind, SliceRun};
