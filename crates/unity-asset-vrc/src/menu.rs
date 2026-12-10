//! `VRCExpressionsMenu`: how a menu object is laid out, and how one of its controls is cut out.
//!
//! The layout below is the one a `VRCExpressionsMenu` `MonoBehaviour` has in Unity 2022.3 / SDK
//! 3.x. Every string is 4-byte aligned, so a control's byte range is only known after walking it —
//! which is what [`Menu::parse`] records.

use anyhow::{bail, Result};

/// `VRCExpressionsMenu.Control.ControlType.SubMenu`, the control type that links to another menu.
pub const CONTROL_SUBMENU: i32 = 103;

/// One entry of `m_Controls`, with the byte range it occupies inside the menu body.
#[derive(Clone, Debug, PartialEq)]
pub struct Control {
    /// The control's label.
    pub name: String,
    /// The control type (`101` button, `102` toggle, [`CONTROL_SUBMENU`], `201`…`203` puppets).
    pub kind: i32,
    /// The parameter the control drives (`""` for a sub menu).
    pub parameter: String,
    /// The menu a `SubMenu` control links to (its `m_PathID`, `0` for the other types).
    pub sub_menu: i64,
    /// Byte offset of the control's first field, inside the menu body.
    pub start: usize,
    /// Byte offset just past the control's last field.
    pub end: usize,
}

/// A parsed `VRCExpressionsMenu` body.
#[derive(Clone, Debug, PartialEq)]
pub struct Menu {
    /// The path id of the menu object the body came from.
    pub path_id: i64,
    /// The menu's own label.
    pub name: String,
    /// The controls, in the order the menu shows them.
    pub controls: Vec<Control>,
    /// Byte offset of the `i32` control count, inside the body; kept so [`without_control`] can
    /// rewrite it.
    count_at: usize,
}

impl Menu {
    /// Parse a `VRCExpressionsMenu` body (`m_Controls`), keeping the byte range of every control so
    /// [`without_control`] can cut exactly one.
    ///
    /// The body has to be consumed exactly; a mismatch means the layout is not the one this module
    /// knows (another SDK version) and cutting a control would corrupt the object.
    pub fn parse(path_id: i64, body: &[u8]) -> Result<Menu> {
        let mut c = Cur::new(body);
        c.skip(12)?; // m_GameObject
        c.skip(4)?; // m_Enabled and its three bytes of alignment
        c.skip(12)?; // m_Script
        let name = c.astr()?; // m_Name: the menu's own label
        c.skip(12)?; // Parameters: PPtr<$VRCExpressionParameters>
        let count_at = c.pos();
        let count = c.count()?;
        // `count` is only bounded by the body length, so do not trust it for the capacity: the
        // controls push as they parse, and a lying count fails on the first missing field.
        let mut controls = Vec::new();
        for _ in 0..count {
            let start = c.pos();
            let name = c.astr()?;
            c.skip(12)?; // icon: PPtr<$Texture2D>
            let kind = c.i32le()?;
            let parameter = c.astr()?;
            c.f32le()?; // value
            c.i32le()?; // style
            c.i32le()?; // subMenu.m_FileID
            let sub_menu = c.i64le()?;
            for _ in 0..c.count()? {
                c.astr()?; // subParameters: one name each
            }
            for _ in 0..c.count()? {
                c.astr()?; // labels: name
                c.skip(12)?; // labels: icon
            }
            controls.push(Control {
                name,
                kind,
                parameter,
                sub_menu,
                start,
                end: c.pos(),
            });
        }
        if c.pos() != body.len() {
            bail!(
                "menu {path_id}: parsed {} of {} bytes, layout unknown",
                c.pos(),
                body.len()
            );
        }
        Ok(Menu {
            path_id,
            name,
            controls,
            count_at,
        })
    }
}

/// The menu body with control `index` cut out; every other byte is untouched.
///
/// The control count decreases by one and the control's bytes are dropped. Nothing else in the
/// object moves: every field is inline, so no offset needs patching.
pub fn without_control(body: &[u8], menu: &Menu, index: usize) -> Result<Vec<u8>> {
    let control = menu
        .controls
        .get(index)
        .ok_or_else(|| anyhow::anyhow!("menu {} has no control {index}", menu.path_id))?;
    if menu.controls.is_empty() {
        bail!("menu {} would be left with no controls", menu.path_id);
    }
    let count = (menu.controls.len() - 1) as i32;
    let mut out = Vec::with_capacity(body.len() - (control.end - control.start));
    out.extend_from_slice(&body[..menu.count_at]);
    out.extend_from_slice(&count.to_le_bytes());
    out.extend_from_slice(&body[menu.count_at + 4..control.start]);
    out.extend_from_slice(&body[control.end..]);
    Ok(out)
}

/// The little-endian reader the menu and descriptor readers share.
pub(crate) struct Cur<'a> {
    d: &'a [u8],
    p: usize,
}

impl<'a> Cur<'a> {
    pub(crate) fn new(d: &'a [u8]) -> Self {
        Cur { d, p: 0 }
    }

    pub(crate) fn pos(&self) -> usize {
        self.p
    }

    pub(crate) fn take(&mut self, n: usize) -> Result<&'a [u8]> {
        let end = self
            .p
            .checked_add(n)
            .filter(|&e| e <= self.d.len())
            .ok_or_else(|| {
                anyhow::anyhow!(
                    "read {} + {n} past the {} byte object",
                    self.p,
                    self.d.len()
                )
            })?;
        let s = &self.d[self.p..end];
        self.p = end;
        Ok(s)
    }

    pub(crate) fn skip(&mut self, n: usize) -> Result<()> {
        self.take(n).map(|_| ())
    }

    pub(crate) fn i32le(&mut self) -> Result<i32> {
        Ok(i32::from_le_bytes(self.take(4)?.try_into()?))
    }

    pub(crate) fn i64le(&mut self) -> Result<i64> {
        Ok(i64::from_le_bytes(self.take(8)?.try_into()?))
    }

    pub(crate) fn f32le(&mut self) -> Result<f32> {
        Ok(f32::from_le_bytes(self.take(4)?.try_into()?))
    }

    /// An aligned string: `i32` byte length, the bytes, then padding to 4 (Unity's `kAlignBytes`).
    pub(crate) fn astr(&mut self) -> Result<String> {
        let n = self.count()?;
        let s = String::from_utf8_lossy(self.take(n)?).into_owned();
        align_to(&mut self.p, 4);
        Ok(s)
    }

    /// An `i32` element count, checked against what is left.
    pub(crate) fn count(&mut self) -> Result<usize> {
        let n = self.i32le()?;
        if n < 0 || n as usize > self.d.len() {
            bail!("implausible count {n} at {}", self.p);
        }
        Ok(n as usize)
    }
}

fn align_to(pos: &mut usize, a: usize) {
    *pos = pos.div_ceil(a) * a;
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::fixtures::{self, Ctl};

    const MENU: i64 = 6837487186615004235;
    const PAGE: i64 = 5797701091358684470;
    const PASSWORD: i64 = -3758113145395019824;
    const NAME: &str = "duduruwu";

    /// A menu body with the given controls, and that body parsed.
    fn parsed(controls: &[Ctl]) -> (Vec<u8>, Menu) {
        let body = fixtures::menu_body_of(fixtures::MENU_SCRIPT, NAME, controls);
        let menu = Menu::parse(MENU, &body).expect("menu");
        (body, menu)
    }

    /// A menu's controls as (name, type, parameter, sub menu), for order-sensitive comparison.
    fn signature(menu: &Menu) -> Vec<(&str, i32, &str, i64)> {
        menu.controls
            .iter()
            .map(|c| (c.name.as_str(), c.kind, c.parameter.as_str(), c.sub_menu))
            .collect()
    }

    #[test]
    fn a_two_control_menu_parses() {
        let (_, menu) = parsed(&[
            fixtures::toggle("Pose", "Pose/Toggle"),
            fixtures::sub("More", PAGE),
        ]);
        assert_eq!(menu.path_id, MENU);
        assert_eq!(menu.name, NAME);
        assert_eq!(
            signature(&menu),
            vec![("Pose", 102, "Pose/Toggle", 0), ("More", 103, "", PAGE)]
        );
        assert_eq!(
            menu.controls[0].end, menu.controls[1].start,
            "the controls are contiguous, so a range is all a cut needs"
        );
        assert!(menu.controls[0].start < menu.controls[0].end);
    }

    #[test]
    fn cutting_the_first_control_leaves_the_second() {
        let (body, menu) = parsed(&[
            fixtures::toggle("Pose", "Pose/Toggle"),
            fixtures::sub("More", PAGE),
        ]);
        let span = menu.controls[0].end - menu.controls[0].start;
        let out = without_control(&body, &menu, 0).expect("cut");

        assert_eq!(out.len(), body.len() - span, "exactly one control goes");
        assert_eq!(&out[..menu.count_at], &body[..menu.count_at]);
        assert_eq!(
            &out[menu.count_at..menu.count_at + 4],
            1i32.to_le_bytes(),
            "the count decreases by one"
        );
        let rest = [
            &body[menu.count_at + 4..menu.controls[0].start],
            &body[menu.controls[0].end..],
        ]
        .concat();
        assert_eq!(&out[menu.count_at + 4..], rest.as_slice());

        let after = Menu::parse(MENU, &out).expect("the result is a menu");
        assert_eq!(signature(&after), vec![("More", 103, "", PAGE)]);
    }

    #[test]
    fn cutting_the_last_control_leaves_the_first() {
        let (body, menu) = parsed(&[
            fixtures::toggle("Pose", "Pose/Toggle"),
            fixtures::sub("More", PAGE),
        ]);
        let last = &menu.controls[1];
        let span = last.end - last.start;
        let out = without_control(&body, &menu, 1).expect("cut");

        assert_eq!(out.len(), body.len() - span);
        let rest = [&body[menu.count_at + 4..last.start], &body[last.end..]].concat();
        assert_eq!(&out[menu.count_at + 4..], rest.as_slice());
        assert_eq!(
            signature(&Menu::parse(MENU, &out).expect("the result is a menu")),
            vec![("Pose", 102, "Pose/Toggle", 0)]
        );
    }

    #[test]
    fn a_submenu_control_can_be_cut() {
        let (body, menu) = parsed(&[
            fixtures::toggle("Pose", "Pose/Toggle"),
            fixtures::sub("Unlock", PASSWORD),
            fixtures::button("Honk", "Honk"),
        ]);
        let cut = menu.controls[1].clone();
        assert_eq!(cut.kind, CONTROL_SUBMENU, "the link is a sub menu control");
        assert_eq!(cut.sub_menu, PASSWORD, "and it names the menu it links to");
        let out = without_control(&body, &menu, 1).expect("cut");

        assert_eq!(
            signature(&Menu::parse(MENU, &out).expect("the result is a menu")),
            vec![("Pose", 102, "Pose/Toggle", 0), ("Honk", 101, "Honk", 0)]
        );
    }

    #[test]
    fn a_menu_with_all_parameters_keeps_them() {
        let mut controls = vec![
            fixtures::button("Honk", "Honk"),
            fixtures::toggle("Hat", "Hat/On"),
            fixtures::sub("More", PAGE),
        ];
        for (index, kind) in [201, 202, 203].into_iter().enumerate() {
            controls.push(Ctl {
                name: format!("Puppet{index}"),
                kind,
                parameter: format!("Puppet/{index}"),
                sub_menu: 0,
            });
        }
        let (body, menu) = parsed(&controls);
        assert_eq!(menu.controls.len(), 6);
        assert_eq!(
            menu.controls[3].parameter, "Puppet/0",
            "a puppet control's parameter is read like any other"
        );
        let out = without_control(&body, &menu, 1).expect("cut");

        let after = Menu::parse(MENU, &out).expect("the result is a menu");
        assert_eq!(
            signature(&after),
            vec![
                ("Honk", 101, "Honk", 0),
                ("More", 103, "", PAGE),
                ("Puppet0", 201, "Puppet/0", 0),
                ("Puppet1", 202, "Puppet/1", 0),
                ("Puppet2", 203, "Puppet/2", 0),
            ]
        );
    }

    #[test]
    fn an_index_past_the_last_control_is_an_error() {
        let (body, menu) = parsed(&[fixtures::toggle("Pose", "Pose/Toggle")]);
        let error = without_control(&body, &menu, 1).expect_err("there is no control 1");
        assert!(error.to_string().contains("has no control 1"), "{error}");
    }

    #[test]
    fn a_truncated_body_is_an_error() {
        let (body, _) = parsed(&[fixtures::toggle("Pose", "Pose/Toggle")]);
        let error = Menu::parse(MENU, &body[..body.len() - 1]).expect_err("no control fits");
        assert!(
            error.to_string().contains("layout unknown") || error.to_string().contains("past the"),
            "{error}"
        );
    }
}
