use std::path::PathBuf;

use aqua_core::{Point, Rect};

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Content {
    Files(Vec<PathBuf>),
    Text(String),
    PngImage(Vec<u8>),
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Outcome {
    Copied,
    Cancelled,
}

#[derive(Debug, thiserror::Error)]
pub enum DragError {
    #[error("the drag did not start inside the visible source")]
    Outside,
    #[error("there is nothing to drag")]
    Empty,
    #[error("{0:?} is not a usable absolute file path")]
    InvalidPath(PathBuf),
    #[error("the dragged file {path:?} could not be inspected")]
    File {
        path: PathBuf,
        #[source]
        source: std::io::Error,
    },
    #[error("iOS could not share the dragged file {0:?}")]
    Provider(PathBuf),
    #[error("the image is not a readable PNG")]
    UnreadableImage,
    #[error("iOS returned unexpected operation {0} for a copy-only drag")]
    Operation(usize),
}

pub fn prepare(
    content: &Content,
    at: Point,
    region: Rect,
    viewport: Rect,
) -> Result<Rect, DragError> {
    let preview = region.intersect(viewport);
    if ![region.x, region.y, region.right(), region.bottom()]
        .into_iter()
        .all(f32::is_finite)
        || !preview.contains(at)
    {
        return Err(DragError::Outside);
    }
    match content {
        Content::Files(paths) if paths.is_empty() => Err(DragError::Empty),
        Content::Files(paths) => {
            for path in paths {
                if !path.is_absolute() {
                    return Err(DragError::InvalidPath(path.clone()));
                }
                std::fs::metadata(path).map_err(|source| DragError::File {
                    path: path.clone(),
                    source,
                })?;
            }
            Ok(preview)
        }
        Content::Text(text) if text.is_empty() => Err(DragError::Empty),
        Content::PngImage(bytes) if !bytes.starts_with(b"\x89PNG\r\n\x1a\n") => {
            Err(DragError::UnreadableImage)
        }
        Content::Text(_) | Content::PngImage(_) => Ok(preview),
    }
}
