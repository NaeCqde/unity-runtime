//! `unity-toolkit asset objects`: one `objects.json` per class.

use super::all_objects;
use crate::asset::classes;
use crate::asset::input::Input;
use crate::asset::output::print_json;
use crate::asset::write::write_regular;
use anyhow::{bail, Context, Result};
use serde_json::{json, Map, Value};
use std::collections::BTreeMap;
use std::path::{Path, PathBuf};
use std::sync::Mutex;
use unity_asset::TextDocument;
use unity_asset_io::json::{to_json, JsonOpts};
use unity_asset_io::{ObjectEntry, SerializedFile};

/// Fields an analyst always needs in full: names, hierarchy and reference lists.
const KEEP_FIELDS: &[&str] = &[
    "m_Name",
    "m_Component",
    "m_Children",
    "m_Materials",
    "m_Bones",
    "m_SubMeshes",
    "m_BoneNameHashes",
    "m_Father",
    "m_GameObject",
    "m_Script",
    "m_Shader",
];

/// Arguments of `unity-toolkit asset objects`.
pub struct Args {
    /// The bundle or text asset.
    pub bundle: PathBuf,
    /// Output directory.
    pub out: PathBuf,
    /// Optional class filter.
    pub class: Option<String>,
    /// Byte-blob elision threshold.
    pub max_bytes: usize,
    /// Array elision threshold.
    pub max_array: usize,
    /// JSON summary instead of text.
    pub json: bool,
    /// Treat trailing bytes as failures too.
    pub strict: bool,
}

type Group<'a> = (i32, Vec<(&'a SerializedFile, &'a ObjectEntry)>);

struct ClassResult {
    summary: Value,
    problems: Vec<String>,
    failures: usize,
}

/// Run `unity-toolkit asset objects`.
pub async fn run(args: &Args) -> Result<()> {
    crate::asset::output::directory_out(&args.out)?;
    let input = Input::open_async(&args.bundle).await?;
    let wanted = args
        .class
        .as_deref()
        .map(|c| classes::resolve(&input, c))
        .transpose()?;
    std::fs::create_dir_all(&args.out)
        .with_context(|| format!("creating {}", args.out.display()))?;
    let opts = JsonOpts {
        max_array: args.max_array,
        max_bytes: args.max_bytes,
        keep_fields: KEEP_FIELDS.iter().map(|s| (*s).to_owned()).collect(),
        head: 0,
    };
    let results = match &input {
        Input::Bundle { bundle, .. } => {
            let mut by_class: BTreeMap<i32, Vec<_>> = BTreeMap::new();
            for (f, o) in all_objects(bundle) {
                if wanted.is_none_or(|w| w == o.class_id) {
                    by_class.entry(o.class_id).or_default().push((f, o));
                }
            }
            let groups: Vec<Group<'_>> = by_class.into_iter().rev().collect();
            process_all(groups, &args.out, &opts).await?
        }
        Input::Text { asset, .. } => {
            let file = input.file_name();
            let mut by_class: BTreeMap<i32, Vec<&TextDocument>> = BTreeMap::new();
            for d in asset.documents() {
                if wanted.is_none_or(|w| w == d.class_id()) {
                    by_class.entry(d.class_id()).or_default().push(d);
                }
            }
            by_class
                .into_iter()
                .rev()
                .map(|(id, docs)| write_text_class(id, &docs, &file, &args.out, &opts))
                .collect::<Result<Vec<_>>>()?
        }
    };

    let failures: usize = results.iter().map(|r| r.failures).sum();
    let problems: Vec<&String> = results.iter().flat_map(|r| &r.problems).collect();
    let classes: Vec<&Value> = results.iter().map(|r| &r.summary).collect();
    if args.json {
        print_json(&json!({
            "out": args.out.display().to_string(),
            "classes": classes,
            "failures": failures,
            "problems": problems,
        }))?;
    } else {
        for c in &classes {
            eprintln!(
                "{:>5} {:<26} {:>6} objects  {}",
                c["classId"],
                c["class"].as_str().unwrap_or(""),
                c["count"],
                c["path"].as_str().unwrap_or("")
            );
        }
        for p in &problems {
            eprintln!("problem: {p}");
        }
    }
    if failures > 0 {
        bail!("{failures} object(s) failed to parse");
    }
    if args.strict && !problems.is_empty() {
        bail!("--strict: {} problem(s)", problems.len());
    }
    Ok(())
}

/// Write each class directory, `f` letters apart, and return the results in class order.
///
/// The workers borrow `groups` and `opts`, so the scope stays on this thread and
/// [`tokio::task::block_in_place`] marks the thread busy for the runtime.
async fn process_all(
    groups: Vec<Group<'_>>,
    out: &Path,
    opts: &JsonOpts,
) -> Result<Vec<ClassResult>> {
    tokio::task::block_in_place(|| {
        let threads = std::thread::available_parallelism()
            .map_or(1, |n| n.get())
            .min(groups.len().max(1));
        let queue = Mutex::new(groups);
        let done: Mutex<Vec<(i32, Result<ClassResult>)>> = Mutex::new(Vec::new());
        let worker = || loop {
            let next = queue.lock().unwrap_or_else(|e| e.into_inner()).pop();
            let Some((id, objs)) = next else { break };
            let r = write_class(id, &objs, out, opts);
            done.lock().unwrap_or_else(|e| e.into_inner()).push((id, r));
        };
        std::thread::scope(|s| {
            for _ in 0..threads {
                s.spawn(worker);
            }
        });
        let mut all = done.into_inner().unwrap_or_else(|e| e.into_inner());
        all.sort_by_key(|(id, _)| *id);
        all.into_iter().map(|(_, r)| r).collect()
    })
}

fn dir_name(id: i32, class: &str) -> String {
    let clean: String = class
        .chars()
        .map(|c| if c.is_ascii_alphanumeric() { c } else { '_' })
        .collect();
    format!("{id}_{clean}")
}

/// Write one class directory; `docs` is the class's objects, each already a field map.
fn write_class_dir(
    id: i32,
    class: &str,
    docs: Vec<Value>,
    errors: Vec<Value>,
    problems: Vec<String>,
    count: usize,
    out: &Path,
) -> Result<ClassResult> {
    let mut doc = Map::new();
    doc.insert("class".into(), json!(class));
    doc.insert("classId".into(), json!(id));
    doc.insert("count".into(), json!(count));
    let error_count = errors.len();
    doc.insert("objects".into(), Value::Array(docs));
    if error_count > 0 {
        doc.insert("errors".into(), Value::Array(errors));
    }
    let rel = format!("{}/objects.json", dir_name(id, class));
    let dest = out.join(&rel);
    if let Some(parent) = dest.parent() {
        std::fs::create_dir_all(parent)?;
    }
    write_regular(&dest, &serde_json::to_vec_pretty(&Value::Object(doc))?)?;
    Ok(ClassResult {
        summary: json!({
            "class": class,
            "classId": id,
            "count": count,
            "errors": error_count,
            "path": rel,
        }),
        problems,
        failures: 0,
    })
}

fn write_class(
    id: i32,
    objs: &[(&SerializedFile, &ObjectEntry)],
    out: &Path,
    opts: &JsonOpts,
) -> Result<ClassResult> {
    let class = objs
        .first()
        .map_or_else(|| format!("Class{id}"), |(f, _)| f.class_name(id));
    let mut docs = Vec::with_capacity(objs.len());
    let mut errors = Vec::new();
    let mut problems = Vec::new();
    for (f, o) in objs {
        match f.read_object_checked(o) {
            Ok(r) => {
                if r.trailing() > 0 {
                    problems.push(format!(
                        "{class} {}: {} trailing bytes",
                        o.path_id,
                        r.trailing()
                    ));
                }
                let mut m = Map::new();
                m.insert("pathId".into(), json!(o.path_id));
                m.insert("file".into(), json!(f.node_name()));
                match to_json(&r.value, opts) {
                    Value::Object(fields) => m.extend(fields),
                    other => {
                        m.insert("value".into(), other);
                    }
                }
                docs.push(Value::Object(m));
            }
            Err(e) => {
                let msg = format!("{e:#}");
                problems.push(format!("{class} {}: {msg}", o.path_id));
                errors.push(json!({"pathId": o.path_id, "file": f.node_name(), "error": msg}));
            }
        }
    }
    let count = docs.len() + errors.len();
    let mut result = write_class_dir(id, &class, docs, errors.clone(), problems, count, out)?;
    result.failures = errors.len();
    Ok(result)
}

/// One class of a text asset: the documents are already field trees, so nothing can fail.
fn write_text_class(
    id: i32,
    documents: &[&TextDocument],
    file: &str,
    out: &Path,
    opts: &JsonOpts,
) -> Result<ClassResult> {
    let class = documents
        .first()
        .map_or_else(|| format!("Class{id}"), |d| d.type_name().to_owned());
    let mut docs = Vec::with_capacity(documents.len());
    for d in documents {
        let mut m = Map::new();
        m.insert("pathId".into(), json!(d.file_id()));
        m.insert("file".into(), json!(file));
        match to_json(d.val(), opts) {
            Value::Object(fields) => m.extend(fields),
            other => {
                m.insert("value".into(), other);
            }
        }
        docs.push(Value::Object(m));
    }
    let count = docs.len();
    write_class_dir(id, &class, docs, Vec::new(), Vec::new(), count, out)
}
