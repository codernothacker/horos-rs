#[derive(Debug, Clone, PartialEq, thiserror::Error)]
pub enum RenderError {
    #[error("empty image or volume ({0:?})")]
    Empty([u32; 3]),
    #[error("pixel buffer has {actual} elements, expected {expected}")]
    BufferSize { expected: u64, actual: u64 },
    #[error("{what} {dims:?} exceeds this adapter's limit ({limit})")]
    TooLarge {
        what: &'static str,
        dims: [u32; 3],
        limit: String,
    },
    #[error("element {index} is not finite; the caller must decide how to display it")]
    NonFinite { index: usize },
    #[error("value {value} at element {index} does not fit R16Float")]
    OutOfHalfRange { index: usize, value: f32 },
    #[error("volume axes are degenerate, so patient space cannot be mapped to voxels")]
    DegenerateGeometry,
    #[error("invalid slab: {0}")]
    InvalidSlab(&'static str),
    #[error("cannot cast rays: {0}")]
    InvalidRaycast(&'static str),
    #[error("view transform is not usable (zoom, aspect and centre must be finite, scale > 0)")]
    InvalidView,
    #[error("window centre and width must be finite")]
    InvalidWindow,
    #[error("the image has no VOI LUT to show it with")]
    MissingVoiLut,
    #[error("this graphics adapter does not support {what}")]
    Unsupported { what: &'static str },
    #[error("the GPU ran out of memory allocating {0}")]
    OutOfMemory(&'static str),
    #[error(
        "{what} needs {needed} bytes of graphics memory; {used} of the budget of {budget} are in use"
    )]
    OverBudget {
        what: &'static str,
        needed: u64,
        used: u64,
        budget: u64,
    },
    #[error("the upload was cancelled")]
    Cancelled,
    /// Everything made with the device has to be made again with a new one.
    #[error("the graphics device was lost")]
    DeviceLost,
    #[error("GPU error: {0}")]
    Gpu(String),
}
