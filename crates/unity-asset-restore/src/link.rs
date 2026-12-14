//! `PPtr` rewriting: `{m_FileID, m_PathID}` of the bundle → the reference Unity's YAML
//! uses for the asset the target ended up in.

use crate::maps::RefMap;
use crate::plan::Plan;
use crate::prefab::target;
use crate::report::{DroppedRef, MissingShader, RefStats, Report, UnresolvedScript};
use std::collections::BTreeMap;
use unity_asset_io::Val;
use unity_asset_model::classes::shader::Shader;
use unity_asset_model::{Object, Resolver};
use unity_asset_yaml::Node;

type ScriptKey = (String, String, String);

/// Rewrites pointers and records what could not be wired.
pub struct Linker<'p, 'a> {
    resolver: &'p Resolver<'a>,
    plan: &'p Plan,
    shaders: &'p RefMap,
    scripts: &'p RefMap,
    stats: RefStats,
    missing: BTreeMap<i64, (String, u64)>,
    unresolved: BTreeMap<ScriptKey, u64>,
    dropped: BTreeMap<(String, String), u64>,
}

impl<'p, 'a> Linker<'p, 'a> {
    /// A linker over `plan`.
    pub fn new(
        resolver: &'p Resolver<'a>,
        plan: &'p Plan,
        shaders: &'p RefMap,
        scripts: &'p RefMap,
    ) -> Self {
        Linker {
            resolver,
            plan,
            shaders,
            scripts,
            stats: RefStats::default(),
            missing: BTreeMap::new(),
            unresolved: BTreeMap::new(),
            dropped: BTreeMap::new(),
        }
    }

    /// Whether asset `item` is a `.prefab`.
    pub fn is_prefab(&self, item: usize) -> bool {
        matches!(self.plan.items[item].kind, crate::plan::Kind::Prefab)
    }

    /// Whether the pointer `v` (seen from `file`) targets an object stored in asset `item`.
    pub fn owned_by(&self, item: usize, file: usize, v: &Val) -> bool {
        target(self.resolver, file, v)
            .and_then(|o| self.plan.owner.get(&(o.file_index, o.path_id())))
            .is_some_and(|ow| ow.item == item)
    }

    /// The node to write for the pointer `(f, p)` found in an object of class `from` that
    /// lives in file `file` and is stored in asset `item`.
    pub fn node(&mut self, item: usize, from: &str, file: usize, f: i64, p: i64) -> Node {
        if f == 0 && p == 0 {
            self.stats.null += 1;
            return Node::file_ref(0);
        }
        let Some(o) = target(self.resolver, file, &ptr_val(f, p)) else {
            return self.drop_ref(from, "unresolvable");
        };
        match o.class_id() {
            115 => self.script(item, &o),
            48 => self.shader(item, &o),
            _ => match self.owned_ref(item, &o) {
                Some(n) => n,
                None => self.drop_ref(from, &o.class_name()),
            },
        }
    }

    fn owned_ref(&mut self, item: usize, o: &Object<'_>) -> Option<Node> {
        let ow = self.plan.owner.get(&(o.file_index, o.path_id()))?;
        if ow.item == item {
            self.stats.local += 1;
            return Some(Node::file_ref(ow.local_id));
        }
        let to = self.plan.items[ow.item].guid;
        self.stats.cross_asset += 1;
        *self
            .stats
            .edges
            .entry((self.plan.items[item].guid, to))
            .or_default() += 1;
        Some(Node::asset_ref(ow.local_id, to.as_str(), ow.kind))
    }

    fn drop_ref(&mut self, from: &str, to: &str) -> Node {
        self.stats.dropped += 1;
        *self
            .dropped
            .entry((from.to_owned(), to.to_owned()))
            .or_default() += 1;
        Node::file_ref(0)
    }

    fn script(&mut self, item: usize, o: &Object<'_>) -> Node {
        let text = |v: &Val, k: &str| v.get(k).and_then(Val::as_str).unwrap_or("").to_owned();
        let v = o.read().unwrap_or(Val::Obj(Vec::new()));
        let (asm, ns, class) = (
            text(&v, "m_AssemblyName"),
            text(&v, "m_Namespace"),
            text(&v, "m_ClassName"),
        );
        let full = if ns.is_empty() {
            class.clone()
        } else {
            format!("{ns}.{class}")
        };
        let bare = asm.strip_suffix(".dll").unwrap_or(&asm);
        let hit = [
            format!("{asm}:{full}"),
            format!("{bare}:{full}"),
            full,
            class.clone(),
        ]
        .iter()
        .find_map(|k| self.scripts.get(k));
        match hit {
            Some(r) => {
                self.stats.script += 1;
                Node::asset_ref(r.file_id, r.guid.as_str(), 3)
            }
            None => {
                if let Some(n) = self.owned_ref(item, o) {
                    return n;
                }
                *self.unresolved.entry((asm, ns, class)).or_default() += 1;
                self.stats.dropped += 1;
                Node::file_ref(0)
            }
        }
    }

    fn shader(&mut self, item: usize, o: &Object<'_>) -> Node {
        // Compiled shaders keep `m_Name` empty; the shader's own name is in `m_ParsedForm`.
        let parsed = o
            .read()
            .ok()
            .and_then(|v| {
                v.dig(&["m_ParsedForm", "m_Name"])
                    .and_then(Val::as_str)
                    .map(str::to_owned)
            })
            .filter(|n| !n.is_empty());
        let name = parsed
            .or_else(|| {
                o.typed::<Shader>()
                    .map(|s| s.name)
                    .ok()
                    .filter(|n| !n.is_empty())
            })
            .or_else(|| o.name())
            .unwrap_or_default();
        match self.shaders.get(&name) {
            Some(r) => {
                self.stats.shader += 1;
                Node::asset_ref(r.file_id, r.guid.as_str(), 3)
            }
            None => {
                if let Some(n) = self.owned_ref(item, o) {
                    return n;
                }
                self.missing.entry(o.path_id()).or_insert((name, 0)).1 += 1;
                self.stats.dropped += 1;
                Node::file_ref(0)
            }
        }
    }

    /// Move the recorded statistics and unresolved lists into `report`.
    pub fn finish(self, report: &mut Report) {
        report.refs = self.stats;
        report.missing_shaders = self
            .missing
            .into_iter()
            .map(|(path_id, (shader, count))| MissingShader {
                shader,
                path_id,
                count,
            })
            .collect();
        report.unresolved_scripts = self
            .unresolved
            .into_iter()
            .map(|((assembly, namespace, class), count)| UnresolvedScript {
                assembly,
                namespace,
                class,
                count,
            })
            .collect();
        report.dropped_refs = self
            .dropped
            .into_iter()
            .map(|((from_class, to_class), count)| DroppedRef {
                from_class,
                to_class,
                count,
            })
            .collect();
    }
}

fn ptr_val(f: i64, p: i64) -> Val {
    Val::Obj(vec![
        ("m_FileID".into(), Val::Int(f)),
        ("m_PathID".into(), Val::Int(p)),
    ])
}
