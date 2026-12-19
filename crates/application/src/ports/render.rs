use slicecraft_domain::mesh::Mesh;
use slicecraft_domain::resin::Preview;

/// Pictures of a model for file headers and thumbnails.
pub trait PreviewRenderer: Sync {
    /// A shaded view from the front-right, above, fitted to the picture.
    fn render(&self, mesh: &Mesh, width: u32, height: u32) -> Preview;
}
