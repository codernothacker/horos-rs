/// Why there is no document. The texts quote nothing from the document.
#[derive(Debug, thiserror::Error)]
#[non_exhaustive]
pub enum Error {
    #[error("this is not an OpenDocument text (.odt)")]
    NotOdt,
    #[error("the document is protected with a password")]
    Encrypted,
    #[error("the document is damaged: {0}")]
    Damaged(&'static str),
    #[error("the document is too large: {0}")]
    TooLarge(&'static str),
    #[error("the document has a document type definition, which a text does not need")]
    DocumentType,
    #[error("key image {0} is not a PNG file")]
    NotPng(usize),
    #[error("the document could not be written")]
    Write(#[from] zip::result::ZipError),
}

pub type Result<T, E = Error> = std::result::Result<T, E>;
