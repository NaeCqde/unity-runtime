//! Which menu of a bundle is the root of an avatar's menu tree.

use crate::menu::{Cur, Menu};
use anyhow::{anyhow, Context, Result};
use unity_asset_io::{Bundle, ObjectEntry, SerializedFile};

/// Unity class id of a `MonoBehaviour`.
const CLASS_MONO_BEHAVIOUR: i32 = 114;
/// Unity class id of a `MonoScript`.
const CLASS_MONO_SCRIPT: i32 = 115;
/// The `VRCExpressionsMenu` script class.
const VRC_EXPRESSIONS_MENU: &str = "VRCExpressionsMenu";
/// The `VRCAvatarDescriptor` script class.
const VRC_AVATAR_DESCRIPTOR: &str = "VRCAvatarDescriptor";

/// Resolve the root menu of the first file of `bundle` that holds menus, as
/// `(file index, path id)`.
///
/// `file index` is the menu file's position in [`Bundle::files()`] (the order the bundle's
/// directory lists its SerializedFiles), `path id` names the menu object inside that file; a
/// `unity_asset_io::Edit::bytes(file, path_id, body)` takes both.
///
/// The root is the menu `VRCAvatarDescriptor.expressionsMenu` points at, falling back to the only
/// menu no other menu links to (`SubMenu` controls, [`crate::menu::CONTROL_SUBMENU`], carry the
/// links). `None` when the bundle holds no menu at all, and when every menu
/// is linked to another one and no descriptor points at one — there is no root then, which is not
/// an error.
///
/// `VRCAvatarDescriptor` is a long struct whose layout changes between SDK versions, so its
/// `expressionsMenu` is not read field by field: the body is searched for a pointer to one of the
/// menus the file holds, and the scan only counts when exactly one menu is pointed at.
pub fn root_menu(bundle: &Bundle) -> Result<Option<(usize, i64)>> {
    for (index, file) in bundle.files().iter().enumerate() {
        let root = file_root(file)
            .with_context(|| format!("reading the menus of {}", file.node_name()))?;
        if let Some(root) = root {
            return Ok(Some((index, root)));
        }
    }
    Ok(None)
}

/// The root menu `path id` inside one file, or `None` when the file holds no menus or no root.
fn file_root(file: &SerializedFile) -> Result<Option<i64>> {
    // The script classes, by path id: a `MonoBehaviour` names its script, the script names its class.
    let mut scripts: Vec<(i64, String)> = Vec::new();
    for object in file
        .objects()
        .iter()
        .filter(|o| o.class_id == CLASS_MONO_SCRIPT)
    {
        let class = script_class(body_of(file, object)?)
            .with_context(|| format!("script object {}", object.path_id))?;
        scripts.push((object.path_id, class));
    }

    let mut menus: Vec<Menu> = Vec::new();
    let mut descriptors: Vec<&[u8]> = Vec::new();
    for object in file
        .objects()
        .iter()
        .filter(|o| o.class_id == CLASS_MONO_BEHAVIOUR)
    {
        let body = body_of(file, object)?;
        let script = behaviour_script(body)
            .with_context(|| format!("behaviour object {}", object.path_id))?;
        let Some((_, class)) = scripts.iter().find(|(id, _)| *id == script) else {
            continue;
        };
        match class.as_str() {
            VRC_EXPRESSIONS_MENU => menus.push(
                Menu::parse(object.path_id, body)
                    .with_context(|| format!("menu object {}", object.path_id))?,
            ),
            VRC_AVATAR_DESCRIPTOR => descriptors.push(body),
            _ => {}
        }
    }
    if menus.is_empty() {
        return Ok(None);
    }

    // 1. What the avatar's descriptor points at.
    if let Some(root) = descriptors
        .iter()
        .find_map(|body| pointed_menu(body, &menus))
    {
        return Ok(Some(root));
    }

    // 2. Otherwise the only menu no other menu links to.
    let referenced: Vec<i64> = menus
        .iter()
        .flat_map(|menu| menu.controls.iter().map(|control| control.sub_menu))
        .filter(|id| *id != 0)
        .collect();
    Ok(menus
        .iter()
        .map(|menu| menu.path_id)
        .find(|id| !referenced.contains(id)))
}

/// The raw body of an object, and an error when the object lies outside its file's data.
fn body_of<'a>(file: &'a SerializedFile, object: &ObjectEntry) -> Result<&'a [u8]> {
    file.object_bytes(object)
        .ok_or_else(|| anyhow!("object {} lies outside the file's data", object.path_id))
}

/// The class name of a `MonoScript`: `m_ClassName`, after `m_Name`, `m_ExecutionOrder` and
/// `m_PropertiesHash`.
fn script_class(body: &[u8]) -> Result<String> {
    let mut c = Cur::new(body);
    c.astr()?; // m_Name
    c.skip(4)?; // m_ExecutionOrder
    c.skip(16)?; // m_PropertiesHash
    c.astr()
}

/// The `m_Script` pointer of a `MonoBehaviour`.
///
/// `m_Enabled` (one byte, flag `0x4101`) is followed by three bytes of alignment before the
/// pointer, so `m_Script` sits at 16, not 13.
fn behaviour_script(body: &[u8]) -> Result<i64> {
    let mut c = Cur::new(body);
    c.skip(12)?; // m_GameObject
    c.skip(4)?; // m_Enabled and its three bytes of alignment
    c.i32le()?; // m_Script.m_FileID
    c.i64le() // m_Script.m_PathID
}

/// The first menu a `MonoBehaviour` body points at, by scanning for `PPtr` windows.
///
/// The scan only counts when exactly one menu is pointed at; otherwise it is not conclusive and
/// the caller falls back to the unlinked menu.
fn pointed_menu(body: &[u8], menus: &[Menu]) -> Option<i64> {
    let linked = |path_id: i64| menus.iter().any(|menu| menu.path_id == path_id);
    let mut found: Vec<i64> = Vec::new();
    let mut at = 0usize;
    while at + 12 <= body.len() {
        if body[at..at + 4] == [0, 0, 0, 0] {
            let path_id = i64::from_le_bytes(body[at + 4..at + 12].try_into().ok()?);
            if linked(path_id) && !found.contains(&path_id) {
                found.push(path_id);
            }
        }
        at += 1;
    }
    if found.len() == 1 {
        found.first().copied()
    } else {
        None
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::fixtures;

    const ROOT: i64 = 1299027263753460394;
    const ROOT_NAME: &str = "duduruwu";
    const PAGE: i64 = 6837487186615004235;
    const PAGE_NAME: &str = "nufocili";
    const NEXT: i64 = 5797701091358684470;
    const DESCRIPTOR: i64 = 1001;

    /// The script objects, the descriptor pointing at `root` and the given menu bodies.
    fn scene(root: i64, menus: &[(i64, &str, Vec<u8>)]) -> Vec<(i64, i32, Vec<u8>)> {
        let mut objects = vec![
            (
                fixtures::MENU_SCRIPT,
                115,
                fixtures::mono_script("VRCExpressionsMenu", "VRCExpressionsMenu"),
            ),
            (
                fixtures::AVATAR_SCRIPT,
                115,
                fixtures::mono_script("VRCAvatarDescriptor", "VRCAvatarDescriptor"),
            ),
            (
                DESCRIPTOR,
                114,
                fixtures::descriptor_body(fixtures::AVATAR_SCRIPT, root),
            ),
        ];
        for (path_id, _, body) in menus {
            objects.push((*path_id, 114, body.clone()));
        }
        objects
    }

    /// The two menus of the standard scene: the root, and the page it links to.
    fn two_menus() -> Vec<(i64, &'static str, Vec<u8>)> {
        vec![
            (
                ROOT,
                ROOT_NAME,
                fixtures::menu_body(
                    fixtures::MENU_SCRIPT,
                    ROOT_NAME,
                    &[("Pose", 102, "Pose/Toggle", 0), ("More", 103, "", PAGE)],
                ),
            ),
            (
                PAGE,
                PAGE_NAME,
                fixtures::menu_body(
                    fixtures::MENU_SCRIPT,
                    PAGE_NAME,
                    &[("Next", 103, "", NEXT), ("Back", 102, "Back", 0)],
                ),
            ),
        ]
    }

    #[test]
    fn the_root_is_what_the_descriptor_points_at() {
        let bundle = fixtures::bundle(&scene(PAGE, &two_menus()));
        assert_eq!(root_menu(&bundle).expect("root"), Some((0, PAGE)));
    }

    #[test]
    fn the_unlinked_menu_is_the_root_when_no_descriptor_points_at_one() {
        let bundle = fixtures::bundle(&scene(0, &two_menus()));
        assert_eq!(
            root_menu(&bundle).expect("root"),
            Some((0, ROOT)),
            "the page is linked from the root, so the root is the one left over"
        );
    }

    #[test]
    fn a_bundle_without_menus_has_no_root() {
        let object = vec![(
            DESCRIPTOR,
            114,
            fixtures::descriptor_body(fixtures::AVATAR_SCRIPT, 0),
        )];
        let mut objects = vec![(
            fixtures::AVATAR_SCRIPT,
            115,
            fixtures::mono_script("VRCAvatarDescriptor", "VRCAvatarDescriptor"),
        )];
        objects.extend(object);
        let bundle = fixtures::bundle(&objects);
        assert_eq!(root_menu(&bundle).expect("no root is not an error"), None);
    }

    #[test]
    fn every_menu_linked_and_no_descriptor_gives_no_root() {
        // Two menus that link to each other: neither is unlinked, and the descriptor points at
        // nothing.
        let bundle = fixtures::bundle(&scene(
            0,
            &[
                (
                    ROOT,
                    ROOT_NAME,
                    fixtures::menu_body(
                        fixtures::MENU_SCRIPT,
                        ROOT_NAME,
                        &[("More", 103, "", PAGE)],
                    ),
                ),
                (
                    PAGE,
                    PAGE_NAME,
                    fixtures::menu_body(
                        fixtures::MENU_SCRIPT,
                        PAGE_NAME,
                        &[("Back", 103, "", ROOT)],
                    ),
                ),
            ],
        ));
        assert_eq!(root_menu(&bundle).expect("no root is not an error"), None);
    }

    #[test]
    fn a_written_bundle_has_the_same_root() {
        let bundle = fixtures::bundle(&scene(PAGE, &two_menus()));
        let bytes = bundle
            .to_bytes(&unity_asset_io::WriteOptions::like(&bundle))
            .expect("write");
        let again = Bundle::from_bytes(&bytes).expect("re-read");
        assert_eq!(root_menu(&again).expect("root"), Some((0, PAGE)));
    }
}
