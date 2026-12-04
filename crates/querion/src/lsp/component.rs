//! Go to definition on a Vue component when the server cannot: Vetur
//! answers a tag with its own virtual file and a name with its import
//! line, and the TypeScript server does the same while its project
//! loads. Querion then reads the document's script itself and follows the
//! import to the component's file.

use std::path::PathBuf;

use querion_core::Rope;
use querion_editor::{Location as NavLocation, ServerFailure};
use querion_syntax::{Grammar, Import, Imported};

use crate::module_path;

/// A definition asked in a Vue document: its path, its text as asked,
/// the cursor in chars and its project root.
#[derive(Debug)]
pub(super) struct VueAsk {
    pub(super) path: PathBuf,
    pub(super) text: Rope,
    pub(super) cursor: usize,
    pub(super) root: PathBuf,
}

/// The component file that replaces `answer`, when `answer` is empty,
/// an error or only places on the document's own import bindings: the
/// file of the import those places, or the cursor's component tag,
/// import binding or import path, name.
pub(super) fn definition(
    ask: &VueAsk,
    answer: &Result<Vec<NavLocation>, ServerFailure>,
) -> Option<NavLocation> {
    let tree = querion_syntax::parse(Grammar::Vue, &ask.text, None)?;
    let script = querion_syntax::script(&tree, &ask.text);
    let (import, imported) = match answer {
        Ok(places) if !places.is_empty() => {
            let mut bound = places.iter().map(|place| on_binding(ask, &script, place));
            let first = bound.next().flatten()?;
            if !bound.all(|import| import.is_some()) {
                return None;
            }
            (first, first.imported.clone())
        }
        _ => {
            let byte = ask.text.char_to_byte(ask.cursor.min(ask.text.len_chars()));
            if let Some(tag) = querion_syntax::component_tag_at(&tree, &ask.text, byte) {
                let import = script.component(&tag)?;
                (import, import.imported.clone())
            } else if let Some(import) = script.binding_at(byte) {
                (import, import.imported.clone())
            } else {
                (script.path_at(byte)?, Imported::Default)
            }
        }
    };
    let file = module_path::resolve(&import.path, &ask.path, &ask.root)?;
    let landing = module_path::follow(&file, &imported, &ask.root)?;
    let at = landing
        .text
        .byte_to_char(landing.byte.min(landing.text.len_bytes()));
    Some(NavLocation::in_text(
        landing.path,
        None,
        landing.text.slice(..),
        at,
        at,
    ))
}

/// The import whose binding `place` starts on, in the asked document.
fn on_binding<'a>(
    ask: &VueAsk,
    script: &'a querion_syntax::Script,
    place: &NavLocation,
) -> Option<&'a Import> {
    if place.path != ask.path {
        return None;
    }
    let (start, _) = place.range?;
    let byte = ask.text.char_to_byte(start.min(ask.text.len_chars()));
    script.binding_at(byte)
}
