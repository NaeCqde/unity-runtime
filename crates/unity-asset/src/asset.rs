//! A whole text asset: the ordered documents of one file.

use crate::document::TextDocument;
use crate::fidelity::{Fidelity, Loss};
use crate::split::{self, Split};
use anyhow::{Context, Result};
use std::path::Path;
use unity_asset_yaml::UnityDocument;

/// One Unity project text asset, in document order.
///
/// Reading keeps each document's original text next to its field tree, so writing an
/// untouched asset reproduces the file byte for byte ([`TextAsset::fidelity`] is that check,
/// run once at read time). [`TextAsset::emitter_fidelity`] additionally reports where the
/// emitter would spell the same documents differently.
#[derive(Clone, Debug)]
pub struct TextAsset {
    header: String,
    documents: Vec<TextDocument>,
    /// Newlines before each document, as Unity wrote them (one empty line in a prefab, none
    /// in a scene).
    separators: Vec<String>,
    /// Newlines after the last document.
    tail: String,
    plain: Option<String>,
    fidelity: Fidelity,
    emitter: Fidelity,
}

impl Default for TextAsset {
    fn default() -> TextAsset {
        TextAsset {
            header: String::new(),
            documents: Vec::new(),
            separators: Vec::new(),
            tail: String::new(),
            plain: Some(String::new()),
            fidelity: Fidelity::exact(),
            emitter: Fidelity::exact(),
        }
    }
}

impl TextAsset {
    /// Read and parse a text asset.
    pub fn read(path: &Path) -> Result<TextAsset> {
        let text =
            std::fs::read_to_string(path).with_context(|| format!("reading {}", path.display()))?;
        TextAsset::from_text(&text).with_context(|| format!("parsing {}", path.display()))
    }

    /// Parse the text of a Unity text asset.
    ///
    /// Text without a `---` document marker is importer metadata (`.meta`) or an empty file:
    /// it is kept verbatim as [`TextAsset::plain_text`] and contributes no documents.
    pub fn from_text(text: &str) -> Result<TextAsset> {
        let parts = split::split(text);
        if parts.documents.is_empty() {
            return Ok(TextAsset {
                plain: Some(text.to_owned()),
                ..TextAsset::default()
            });
        }
        let mut asset = TextAsset {
            header: parts.header.clone(),
            separators: parts.separators.clone(),
            tail: parts.tail.clone(),
            documents: TextDocument::order(text, &parts)?,
            plain: None,
            fidelity: Fidelity::exact(),
            emitter: Fidelity::exact(),
        };
        asset.fidelity = Fidelity::compare(text, &asset.to_text());
        asset.emitter = Fidelity::compare(text, &asset.to_emitter_text());
        Ok(asset)
    }

    /// Write the asset (the text of [`TextAsset::to_text`]).
    pub fn write(&self, path: &Path) -> Result<()> {
        let text = self.to_text();
        std::fs::write(path, text).with_context(|| format!("writing {}", path.display()))
    }

    /// The text this asset writes: the header, then every document (untouched ones verbatim),
    /// with the newlines Unity wrote between them.
    pub fn to_text(&self) -> String {
        match &self.plain {
            Some(text) => text.clone(),
            None => self.join(|doc| doc.to_text()),
        }
    }

    /// The text the emitter would produce for these documents, ignoring the original chunks.
    pub fn to_emitter_text(&self) -> String {
        match &self.plain {
            Some(text) => text.clone(),
            None => self.join(|doc| crate::write_document(&doc.to_document())),
        }
    }

    /// Header, separators, one rendering per document, tail.
    fn join(&self, render: impl Fn(&TextDocument) -> String) -> String {
        let mut out = self.header.clone();
        for (i, doc) in self.documents.iter().enumerate() {
            if let Some(sep) = self.separators.get(i) {
                out.push_str(sep);
            }
            out.push_str(&render(doc));
        }
        out.push_str(&self.tail);
        out
    }

    /// True when the asset is importer metadata (`.meta`) kept verbatim, not objects.
    pub fn is_plain(&self) -> bool {
        self.plain.is_some()
    }

    /// The verbatim text of a plain (`.meta`) asset.
    pub fn plain_text(&self) -> Option<&str> {
        self.plain.as_deref()
    }

    /// The text Unity wrote, via [`TextAsset::to_text`]: the round-trip gate.
    pub fn fidelity(&self) -> &Fidelity {
        &self.fidelity
    }

    /// The same comparison against the emitter's own spelling of the documents.
    pub fn emitter_fidelity(&self) -> &Fidelity {
        &self.emitter
    }

    /// The directive lines before the first document.
    pub fn header(&self) -> &str {
        &self.header
    }

    /// The documents in file order.
    pub fn documents(&self) -> &[TextDocument] {
        &self.documents
    }

    /// Mutable documents (edits go through [`TextDocument::val_mut`] / [`TextDocument::set_val`]).
    pub fn documents_mut(&mut self) -> &mut [TextDocument] {
        &mut self.documents
    }

    /// The documents as parsed node trees (an edited document shows its field tree).
    pub fn to_documents(&self) -> Vec<UnityDocument> {
        self.documents
            .iter()
            .map(TextDocument::to_document)
            .collect()
    }

    /// The document with this class id and file id.
    pub fn find(&self, class_id: i32, file_id: i64) -> Option<&TextDocument> {
        self.documents
            .iter()
            .find(|d| d.class_id() == class_id && d.file_id() == file_id)
    }

    /// Every document of one class, in file order.
    pub fn of_class(&self, class_id: i32) -> impl Iterator<Item = &TextDocument> {
        self.documents
            .iter()
            .filter(move |d| d.class_id() == class_id)
    }

    /// Every document whose field tree does not spell the text Unity wrote (see
    /// [`crate::Loss`]); empty for a file the field tree reproduces exactly.
    pub fn losses(&self) -> Vec<Loss> {
        self.documents.iter().filter_map(Loss::of).collect()
    }
}

impl TextDocument {
    /// Parse `text` and pair every document with the chunk it came from.
    fn order(text: &str, parts: &Split) -> Result<Vec<TextDocument>> {
        let parsed = unity_asset_yaml::parse(text)?;
        if parsed.len() != parts.documents.len() {
            anyhow::bail!(
                "{} document marker(s) but {} parsed document(s)",
                parts.documents.len(),
                parsed.len()
            );
        }
        Ok(parsed
            .into_iter()
            .zip(parts.documents.iter())
            .map(|(doc, chunk)| TextDocument::new(doc, chunk.clone()))
            .collect())
    }
}
