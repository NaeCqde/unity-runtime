//! VRChat expressions menus (`VRCExpressionsMenu`): the controls an avatar's menu holds, read out
//! of a bundle's object bodies and edited by cutting one control out.
//!
//! [`Menu::parse`] walks a menu object's body and records the byte range of every control, so
//! [`without_control`] can drop exactly one of them and leave every other byte alone.
//! [`root_menu`] says which menu of a bundle is the root: the one a `VRCAvatarDescriptor`'s
//! `expressionsMenu` points at, else the only menu nothing links to.
//!
//! What this crate does not do: it does not decide *which* control an avatar should lose (that is
//! the caller's policy, not a property of the format), it reads menus from the raw object bodies
//! rather than through the type tree, and it does not write a bundle — a caller applies a new body
//! with `unity_asset_io::Edit::bytes(file, path_id, body)` and writes the bundle itself.

pub mod descriptor;
pub mod menu;

#[cfg(test)]
mod fixtures;

pub use descriptor::root_menu;
pub use menu::{without_control, Control, Menu, CONTROL_SUBMENU};
