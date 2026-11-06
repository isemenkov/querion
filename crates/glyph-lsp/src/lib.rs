mod client;
mod framer;
pub mod protocol;
mod uri;

pub use client::{
    Client, CompletionFeature, CompletionTrigger, Event, Features, Init, Level, Markup,
    PositionEncoding, RequestId, SignatureFeature, SignatureTrigger, Sync, TextChange,
    text_document_capabilities,
};
pub use framer::{FrameError, Framer, MAX_BODY, frame};
pub use protocol::{Code, Diagnostic, Position, Range, Severity};
pub use uri::{path_from_uri, uri_from_path};
