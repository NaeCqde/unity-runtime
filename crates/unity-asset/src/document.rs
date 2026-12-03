//! One Unity object of a text asset: its framing, its original text and its field tree.

use unity_asset_io::Val;
use unity_asset_yaml::{Node, Span, UnityDocument};
use unity_asset_yaml_bridge::node_to_val;

use crate::{spelling, splice};

/// One `--- !u!<class> &<file id>` document of a text asset.
///
/// Three things are kept, because the text form loses type information the field tree needs
/// (bool vs int, `f32` vs `f64`, byte blobs, `PPtr` structs):
///
/// * the original chunk, written back verbatim while the document is untouched;
/// * the parsed nodes, which back the field tree and the Unity-style spelling, and are what
///   an edited document is written from (see [`crate::spelling`]);
/// * the field tree itself, inferred once by [`node_to_val`].
///
/// Editing the field tree switches the document to writing that tree
/// ([`crate::TextDocument::from_val`]).
#[derive(Clone, Debug)]
pub struct TextDocument {
    doc: UnityDocument,
    source: String,
    val: Val,
    pristine: bool,
    /// The node tree of an edit that kept the spelling (see [`TextDocument::set_document`]).
    edited: Option<UnityDocument>,
    /// The nodes as parsed, and where each of them sits in `source`: an edit is spliced into
    /// that text, so every byte outside the edited value stays as Unity wrote it.
    base: Node,
    spans: Span,
}

impl TextDocument {
    /// Wrap a parsed document together with the chunk of text it came from.
    pub fn new(doc: UnityDocument, source: impl Into<String>) -> TextDocument {
        let val = node_to_val(&doc.body);
        TextDocument {
            base: doc.body.clone(),
            spans: doc.spans().clone(),
            doc,
            source: source.into(),
            val,
            pristine: true,
            edited: None,
        }
    }

    /// The Unity class id (`!u!<id>`).
    pub fn class_id(&self) -> i32 {
        self.doc.class_id
    }

    /// The file id (`&<id>`, may be negative).
    pub fn file_id(&self) -> i64 {
        self.doc.file_id
    }

    /// The class name (`GameObject`, `Transform`, ...), Unity's `Type:` key.
    pub fn type_name(&self) -> &str {
        &self.doc.r#type
    }

    /// True for a `stripped` prefab-instance placeholder.
    pub fn stripped(&self) -> bool {
        self.doc.stripped
    }

    /// The original text of this document (what Unity wrote, minus the following blank line).
    pub fn source(&self) -> &str {
        &self.source
    }

    /// The inferred field tree.
    pub fn val(&self) -> &Val {
        &self.val
    }

    /// Mutable access to the field tree; the document is then written from it.
    pub fn val_mut(&mut self) -> &mut Val {
        self.pristine = false;
        self.edited = None;
        &mut self.val
    }

    /// Replace the field tree (the document is written from it from now on).
    pub fn set_val(&mut self, val: Val) {
        self.val = val;
        self.pristine = false;
        self.edited = None;
    }

    /// Replace the parsed nodes, which the document is written from from now on.
    ///
    /// The field tree is re-inferred from `doc`, so [`TextDocument::val`] sees the edit, and
    /// the rest of the document keeps the spelling the nodes carry (a flow `{fileID: 0}`
    /// stays on one line).
    pub fn set_document(&mut self, doc: UnityDocument) {
        self.val = node_to_val(&doc.body);
        self.doc = doc;
        self.pristine = false;
        self.edited = Some(self.doc.clone());
    }

    /// True while the document still writes the text Unity wrote.
    pub fn is_pristine(&self) -> bool {
        self.pristine
    }

    /// The text this document writes.
    ///
    /// An untouched document echoes its original chunk, so a file read and written back is
    /// byte-identical even where the emitter would spell a flow collection differently; an
    /// edited one is written from its field tree.
    pub fn to_text(&self) -> String {
        if self.pristine {
            return self.source.clone();
        }
        match self.spliced() {
            Some(spliced) => spliced.text,
            None => write_document(&self.to_document()),
        }
    }

    /// The text of an edited document, with what writing it took (see [`crate::splice`]).
    ///
    /// `None` when no span of the document could be spliced: it is re-emitted whole, and only
    /// its own `--- !u!` marker and fields can change.
    pub fn spliced(&self) -> Option<splice::Spliced> {
        let edited = self.edited.as_ref()?;
        splice::write(&self.source, &self.base, &self.spans, &edited.body)
    }

    /// The document as a parsed node tree: Unity's spelling while untouched, the edited nodes
    /// after a node edit, the field tree after a field-tree edit.
    pub fn to_document(&self) -> UnityDocument {
        if self.pristine {
            return self.doc.clone();
        }
        match &self.edited {
            Some(doc) => doc.clone(),
            None => self.from_val(),
        }
    }

    /// The document as the field tree spells it: every field the value still agrees with is
    /// kept exactly as the parsed nodes spell it (a flow collection stays on one line, a
    /// zero-padded id stays zero-padded), the rest is written from the value.
    pub fn from_val(&self) -> UnityDocument {
        let mut doc = UnityDocument::new(
            self.doc.class_id,
            self.doc.file_id,
            self.doc.r#type.clone(),
            spelling::spell(&self.doc.body, &self.val),
        );
        doc.stripped = self.doc.stripped;
        doc
    }

    /// True when writing the field tree would reproduce the text Unity wrote.
    ///
    /// `false` is the text form losing type information *for a changed value* (see
    /// [`crate::Loss`]); the file still round-trips, because an untouched document echoes its
    /// original text.
    pub fn is_lossless(&self) -> bool {
        self.source.trim_end_matches('\n') == self.from_val_text().trim_end_matches('\n')
    }

    /// The text the field tree would write for this document.
    pub fn from_val_text(&self) -> String {
        write_document(&self.from_val())
    }
}

/// Write one document: its `--- !u!` marker and its fields, without the file header and
/// ending with exactly one `\n` (the asset joins documents with the blank line Unity writes).
pub fn write_document(doc: &UnityDocument) -> String {
    let text = unity_asset_yaml_bridge::write_asset(doc);
    let text = match text.find("--- ") {
        Some(start) => &text[start..],
        None => text.as_str(),
    };
    let mut out = text.trim_end_matches('\n').to_owned();
    out.push('\n');
    out
}
