//! Differences measured only in the editors' YAML. They are not in bundle type trees, so no
//! conversion applies; they matter if `.asset`/`.prefab`/`.meta` files are ever written.

use crate::rule::YamlOnly;

/// YAML-only differences (2019 → 2022).
pub const YAML_ONLY: &[YamlOnly] = &[
    YamlOnly {
        class: "Transform",
        field: "m_RootOrder (removed), m_ConstrainProportionsScale (added), serializedVersion 2",
        note: "the binary type tree is identical except for the node version",
    },
    YamlOnly {
        class: "Material",
        field: "m_Parent, m_LockedProperties, m_ModifiedSerializedProperties (added)",
        note: "not in the binary type tree",
    },
    YamlOnly {
        class: "AnimationClip",
        field: "m_EditorCurves[].flags / .serializedVersion",
        note: "editor-only curves are not stored in bundles",
    },
    YamlOnly {
        class: "MeshRenderer",
        field: "m_AdditionalVertexStreams (YAML) vs m_EnlightenVertexStream (binary)",
        note: "the bundle type tree carries the Enlighten field",
    },
    YamlOnly {
        class: "TextureImporter (.meta)",
        field: "serializedVersion 11 -> 12 and 11 added fields (swizzle, flipGreenChannel, flipbook*, ...)",
        note: "no .meta files are written by this crate",
    },
];
