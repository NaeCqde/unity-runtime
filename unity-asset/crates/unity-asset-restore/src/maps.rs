//! Optional lookup tables given on the command line: which GUID a compiled shader or a
//! script should be wired to.

use anyhow::{anyhow, bail, Context, Result};
use serde_json::Value;
use std::collections::BTreeMap;
use unity_asset_package::Guid;

/// Fixed file id of a `.shader` main object.
pub const SHADER_FILE_ID: i64 = 4_800_000;

/// Fixed file id of a `.cs` (MonoScript) main object.
pub const SCRIPT_FILE_ID: i64 = 11_500_000;

/// A reference target in another asset of the Unity project.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct AssetRef {
    /// The asset's GUID.
    pub guid: Guid,
    /// The local file id inside that asset (`4800000` for a `.shader`, `11500000` for a script).
    pub file_id: i64,
}

/// Name → reference table. JSON form: `{"Name": "<guid>"}` or
/// `{"Name": {"guid": "<guid>", "fileID": 4800000}}`.
#[derive(Clone, Debug, Default)]
pub struct RefMap {
    entries: BTreeMap<String, AssetRef>,
}

impl RefMap {
    /// Parse the JSON text; `default_file_id` is used for plain-string entries.
    pub fn from_json(text: &str, default_file_id: i64) -> Result<RefMap> {
        let doc: Value = serde_json::from_str(text).context("the map is not valid JSON")?;
        let Value::Object(obj) = doc else {
            bail!("the map must be a JSON object");
        };
        let mut entries = BTreeMap::new();
        for (name, v) in obj {
            let (guid, file_id) = match &v {
                Value::String(g) => (g.as_str(), default_file_id),
                Value::Object(o) => (
                    o.get("guid")
                        .and_then(Value::as_str)
                        .ok_or_else(|| anyhow!("`{name}`: missing \"guid\""))?,
                    o.get("fileID")
                        .and_then(Value::as_i64)
                        .unwrap_or(default_file_id),
                ),
                _ => bail!("`{name}`: expected a guid string or an object"),
            };
            let guid = Guid::parse(guid).with_context(|| format!("`{name}`"))?;
            entries.insert(name, AssetRef { guid, file_id });
        }
        Ok(RefMap { entries })
    }

    /// The entry for `name`.
    pub fn get(&self, name: &str) -> Option<&AssetRef> {
        self.entries.get(name)
    }

    /// Number of entries.
    pub fn len(&self) -> usize {
        self.entries.len()
    }

    /// Whether the map has no entries.
    pub fn is_empty(&self) -> bool {
        self.entries.is_empty()
    }

    /// Add every entry of `other`, replacing entries of the same name.
    pub fn extend(&mut self, other: RefMap) {
        self.entries.extend(other.entries);
    }

    /// Every entry, ordered by name.
    pub fn iter(&self) -> impl Iterator<Item = (&String, &AssetRef)> {
        self.entries.iter()
    }

    /// Add an entry unless the name is taken; returns the entry it did not replace.
    pub fn insert_if_absent(&mut self, name: &str, value: AssetRef) -> Option<AssetRef> {
        if let Some(existing) = self.entries.get(name) {
            return Some(existing.clone());
        }
        self.entries.insert(name.to_owned(), value);
        None
    }

    /// The shader table of this repository (`data/shader-map.json`): names measured from
    /// Unity and from the shader packages the bundles use.
    pub fn bundled_shaders() -> Result<RefMap> {
        RefMap::from_json(
            include_str!(concat!(
                env!("CARGO_MANIFEST_DIR"),
                "/../../data/shader-map.json"
            )),
            SHADER_FILE_ID,
        )
    }

    /// The script table of this repository (`data/script-map.json`): script types measured in
    /// Unity. VRChat's own types are not here; `vrchat-restore` layers them on top.
    pub fn bundled_scripts() -> Result<RefMap> {
        RefMap::from_json(
            include_str!(concat!(
                env!("CARGO_MANIFEST_DIR"),
                "/../../data/script-map.json"
            )),
            SCRIPT_FILE_ID,
        )
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    const G: &str = "0123456789abcdef0123456789abcdef";

    #[test]
    fn parses_both_spellings() {
        let m = RefMap::from_json(
            &format!(r#"{{"A": "{G}", "B": {{"guid": "{G}", "fileID": 5}}}}"#),
            4_800_000,
        )
        .unwrap();
        assert_eq!(m.get("A").unwrap().file_id, 4_800_000);
        assert_eq!(m.get("B").unwrap().file_id, 5);
        assert!(m.get("C").is_none());
    }

    /// A map given on the command line is layered over the shipped one: a name it spells
    /// wins, and the names it does not mention keep the shipped GUID.
    #[test]
    fn extends_over_the_shipped_table() {
        let mut table = RefMap::bundled_shaders().unwrap();
        let name = ".poiyomi/Old Versions/9.3/Poiyomi Toon";
        let shipped = table
            .get(name)
            .expect("the shipped table names a Poiyomi Toon shader")
            .guid
            .as_str()
            .to_owned();
        let guid = "ffffffffffffffffffffffffffffffff";
        table.extend(
            RefMap::from_json(
                &format!(
                    r#"{{".poiyomi/Old Versions/9.3/Poiyomi Toon": "{guid}", "Mine": "{G}"}}"#
                ),
                4_800_000,
            )
            .unwrap(),
        );
        let mine = table.get(name).unwrap();
        assert_eq!(mine.guid.as_str(), guid);
        assert_ne!(mine.guid.as_str(), shipped);
        assert_eq!(table.get("Mine").unwrap().guid.as_str(), G);
        // Everything else the crate ships is still there.
        assert!(table.len() > 200);
    }

    #[test]
    fn rejects_bad_input() {
        assert!(RefMap::from_json("[]", 1).is_err());
        assert!(RefMap::from_json(r#"{"A": "nope"}"#, 1).is_err());
        assert!(RefMap::from_json(r#"{"A": 3}"#, 1).is_err());
    }
}
