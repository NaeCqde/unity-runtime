//! `Terrain` (class 218), `TerrainData` (class 156) and `TerrainLayer`
//! (class 1953259897): the heightmap terrain component and everything it
//! references — the height samples, the splat (alpha) maps and their layers,
//! the tree instances and prototypes, and the detail (grass) prototypes.
//!
//! The parser is deliberately tolerant, like the rest of the model layer:
//! fields that only some Unity versions serialize are `Option`s with the
//! engine default when absent, the pre-2018.3 splat prototypes and the
//! current terrain layers are both read, and anything not modelled stays in
//! [`Residual`] so `to_val` round-trips the original field tree. The detail
//! patches are kept wholly in the residual — their layout has changed
//! across versions — and interpreted tolerantly on read
//! ([`DetailPatch::data`]): the painted density grids and the explicit
//! instance lists different Unity versions serialize both come out, while
//! anything unrecognised round-trips untouched.

use super::ids;
use crate::fields::{
    get_models, i, models_val, obj, opt_bool, opt_f32, opt_i32, opt_model, opt_string, u, Model,
    Residual,
};
use crate::math::{Vec2, Vec3, Vec4};
use crate::object::Class;
use crate::types::{opt_pptr, Color, PPtr};
use anyhow::{anyhow, Result};
use unity_asset_io::Val;

/// The `ShadowCastingMode` values serialized into `m_ShadowCastingMode`.
pub mod shadow_casting_mode {
    /// The terrain casts no shadow.
    pub const OFF: i32 = 0;
    /// The terrain casts a shadow.
    pub const ON: i32 = 1;
    /// Two-sided shadow casting.
    pub const TWO_SIDED: i32 = 2;
    /// Only the shadow is drawn.
    pub const SHADOWS_ONLY: i32 = 3;
}

/// The `DetailRenderMode` values serialized into a detail prototype's
/// `m_RenderMode`.
pub mod detail_render_mode {
    /// Camera-facing grass billboards.
    pub const GRASS_BILLBOARD: i32 = 0;
    /// Crossed quads with the detail texture.
    pub const GRASS: i32 = 1;
    /// The prototype mesh.
    pub const VERTEX_LIT: i32 = 2;
}

/// A `Color32`: four 8-bit channels packed into one `rgba` word
/// (`r` in the low byte, as Unity serializes it).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Color32 {
    /// The packed `rgba` word.
    pub rgba: u32,
}

impl Color32 {
    /// White.
    pub const WHITE: Color32 = Color32 { rgba: 0xffff_ffff };

    /// The channels as floats in `0..=1`, `r, g, b, a`.
    pub fn to_rgba_f32(self) -> [f32; 4] {
        [
            (self.rgba & 0xff) as f32 / 255.0,
            ((self.rgba >> 8) & 0xff) as f32 / 255.0,
            ((self.rgba >> 16) & 0xff) as f32 / 255.0,
            ((self.rgba >> 24) & 0xff) as f32 / 255.0,
        ]
    }
}

impl Default for Color32 {
    fn default() -> Color32 {
        Color32::WHITE
    }
}

impl Model for Color32 {
    fn from_val(v: &Val) -> Result<Color32> {
        // The serialized form is `{ rgba: UInt32 }`; a `{ r, g, b, a }` struct
        // of bytes (or floats) is accepted too, as some exporters write that.
        if let Some(rgba) = v.get("rgba") {
            let rgba = rgba
                .as_u32()
                .ok_or_else(|| anyhow!("Color32 `rgba` is not an integer"))?;
            return Ok(Color32 { rgba });
        }
        let channel = |name: &str| -> Result<u32> {
            let value = v
                .get(name)
                .and_then(Val::as_f32)
                .ok_or_else(|| anyhow!("Color32 is missing channel `{name}`"))?;
            // Float channels are already normalised; byte channels are not.
            let scaled = if value <= 1.0 { value * 255.0 } else { value };
            Ok(scaled.round().clamp(0.0, 255.0) as u32)
        };
        Ok(Color32 {
            rgba: channel("r")?
                | (channel("g")? << 8)
                | (channel("b")? << 16)
                | (channel("a")? << 24),
        })
    }

    fn to_val(&self) -> Val {
        obj(vec![("rgba", u(self.rgba))])
    }
}

/// The height samples of a [`Heightmap`], as serialized.
///
/// Unity stores heights as 16-bit samples normalised over the terrain's
/// height range; some exporters (and the YAML form) write floats instead.
/// Both are kept in their own form so the round trip is faithful; use
/// [`Heightmap::normalized`] for the `0..=1` value either way.
#[derive(Clone, Debug, PartialEq)]
pub enum Heights {
    /// 16-bit samples, `65535` = the top of the height range.
    U16(Vec<u16>),
    /// Float samples, already normalised to `0..=1`.
    F32(Vec<f32>),
}

impl Heights {
    /// How many samples there are.
    pub fn len(&self) -> usize {
        match self {
            Heights::U16(v) => v.len(),
            Heights::F32(v) => v.len(),
        }
    }

    /// Whether there are no samples.
    pub fn is_empty(&self) -> bool {
        self.len() == 0
    }

    /// Sample `index` normalised to `0..=1` (0 when out of range).
    pub fn normalized(&self, index: usize) -> f32 {
        match self {
            Heights::U16(v) => v.get(index).map(|&h| h as f32 / 65535.0).unwrap_or(0.0),
            Heights::F32(v) => v.get(index).copied().unwrap_or(0.0),
        }
    }

    /// Every sample normalised to `0..=1`, row-major.
    pub fn to_normalized(&self) -> Vec<f32> {
        (0..self.len()).map(|i| self.normalized(i)).collect()
    }
}

impl Default for Heights {
    fn default() -> Heights {
        Heights::U16(Vec::new())
    }
}

impl Model for Heights {
    fn from_val(v: &Val) -> Result<Heights> {
        match v {
            Val::Arr(items) => {
                // An integer array is the 16-bit form; a float array the
                // normalised form. The first element decides (an empty array
                // is the 16-bit form, Unity's own).
                let floats = matches!(items.first(), Some(Val::F32(_)) | Some(Val::F64(_)));
                if floats {
                    let mut out = Vec::with_capacity(items.len());
                    for item in items {
                        out.push(
                            item.as_f32()
                                .ok_or_else(|| anyhow!("height sample is not a number"))?,
                        );
                    }
                    Ok(Heights::F32(out))
                } else {
                    let mut out = Vec::with_capacity(items.len());
                    for item in items {
                        let n = item
                            .as_u32()
                            .ok_or_else(|| anyhow!("height sample is not an integer"))?;
                        out.push(n.min(65535) as u16);
                    }
                    Ok(Heights::U16(out))
                }
            }
            // A typeless byte blob: little-endian 16-bit samples (the form a
            // binary serialized file can carry for a `vector<UInt16>`).
            Val::Bytes(bytes) | Val::Typeless(bytes) => Ok(Heights::U16(
                bytes
                    .as_chunks::<2>()
                    .0
                    .iter()
                    .map(|c| u16::from_le_bytes(*c))
                    .collect(),
            )),
            _ => Err(anyhow!("`m_Heights` is not an array")),
        }
    }

    fn to_val(&self) -> Val {
        match self {
            Heights::U16(v) => Val::Arr(v.iter().map(|&h| u(h)).collect()),
            Heights::F32(v) => Val::Arr(v.iter().map(|&h| Val::F32(h)).collect()),
        }
    }
}

/// The `Heightmap` struct inside [`TerrainData`]: a square grid of height
/// samples plus the scale that turns samples into world units.
#[derive(Clone, Debug, PartialEq)]
pub struct Heightmap {
    /// `m_Resolution`: samples per side (33, 65, ..., 4097 in Unity).
    pub resolution: i32,
    /// `m_Scale`: `x`/`z` are the world size of one sample step, `y` is the
    /// whole height range. The terrain's world size is therefore
    /// `(scale.x * (resolution - 1), scale.y, scale.z * (resolution - 1))`.
    pub scale: Vec3,
    /// `m_Heights`: `resolution * resolution` samples, row-major with `x`
    /// varying fastest (row 0 is the `z = 0` edge).
    pub heights: Heights,
    /// Fields not modelled above (e.g. the holes data of newer versions).
    pub rest: Residual,
}

impl Default for Heightmap {
    fn default() -> Heightmap {
        Heightmap {
            resolution: 0,
            scale: Vec3::new(1.0, 1.0, 1.0),
            heights: Heights::default(),
            rest: Residual::default(),
        }
    }
}

impl Heightmap {
    /// The effective resolution: `m_Resolution` when it agrees with the
    /// sample count, else the square root of the sample count (a heightmap
    /// whose resolution field an exporter dropped still reads).
    pub fn effective_resolution(&self) -> u32 {
        let count = self.heights.len();
        if self.resolution > 0 && (self.resolution as usize).pow(2) == count {
            return self.resolution as u32;
        }
        let root = (count as f64).sqrt() as usize;
        if root * root == count {
            root as u32
        } else {
            0
        }
    }

    /// The terrain's world size `(width, height range, length)`.
    pub fn size(&self) -> Vec3 {
        let steps = (self.effective_resolution().saturating_sub(1)) as f32;
        Vec3::new(self.scale.x * steps, self.scale.y, self.scale.z * steps)
    }

    /// The normalised height at grid sample `(x, z)`, clamped to the grid.
    pub fn normalized_at(&self, x: i32, z: i32) -> f32 {
        let res = self.effective_resolution() as i32;
        if res <= 0 {
            return 0.0;
        }
        let x = x.clamp(0, res - 1) as usize;
        let z = z.clamp(0, res - 1) as usize;
        self.heights.normalized(z * res as usize + x)
    }
}

const HEIGHTMAP_MODELLED: &[&str] = &["m_Resolution", "m_Scale", "m_Heights"];

impl Model for Heightmap {
    fn from_val(v: &Val) -> Result<Heightmap> {
        Ok(Heightmap {
            resolution: opt_i32(v, "m_Resolution")?.unwrap_or(0),
            scale: opt_model(v, "m_Scale")?.unwrap_or(Vec3::new(1.0, 1.0, 1.0)),
            heights: opt_model(v, "m_Heights")?.unwrap_or_default(),
            rest: Residual::split(v, HEIGHTMAP_MODELLED)?,
        })
    }

    fn to_val(&self) -> Val {
        let mut modelled = Vec::new();
        if self.rest.should_emit("m_Resolution") || self.resolution != 0 {
            modelled.push(("m_Resolution", i(self.resolution)));
        }
        if self.rest.should_emit("m_Scale") {
            modelled.push(("m_Scale", self.scale.to_val()));
        }
        if self.rest.should_emit("m_Heights") || !self.heights.is_empty() {
            modelled.push(("m_Heights", self.heights.to_val()));
        }
        self.rest.assemble(modelled)
    }
}

/// One pre-2018.3 splat prototype (an element of `m_Splats`): the layer
/// definition [`TerrainLayer`] replaced.
#[derive(Clone, Debug, PartialEq)]
pub struct SplatPrototype {
    /// `m_Texture`: the diffuse texture.
    pub texture: Option<PPtr>,
    /// `m_NormalMap`.
    pub normal_map: Option<PPtr>,
    /// `m_TileSize`: world units one texture repeat covers.
    pub tile_size: Vec2,
    /// `m_TileOffset`.
    pub tile_offset: Vec2,
    /// `m_Specular`.
    pub specular: Option<Color>,
    /// `m_Smoothness`.
    pub smoothness: f32,
    /// `m_Metallic`.
    pub metallic: f32,
    /// Fields not modelled above.
    pub rest: Residual,
}

const SPLAT_MODELLED: &[&str] = &[
    "m_Texture",
    "m_NormalMap",
    "m_TileSize",
    "m_TileOffset",
    "m_Specular",
    "m_Smoothness",
    "m_Metallic",
];

impl Model for SplatPrototype {
    fn from_val(v: &Val) -> Result<SplatPrototype> {
        Ok(SplatPrototype {
            texture: opt_pptr(v, "m_Texture")?,
            normal_map: opt_pptr(v, "m_NormalMap")?,
            tile_size: opt_model(v, "m_TileSize")?.unwrap_or(Vec2::new(15.0, 15.0)),
            tile_offset: opt_model(v, "m_TileOffset")?.unwrap_or(Vec2::new(0.0, 0.0)),
            specular: opt_model(v, "m_Specular")?,
            smoothness: opt_f32(v, "m_Smoothness")?.unwrap_or(0.0),
            metallic: opt_f32(v, "m_Metallic")?.unwrap_or(0.0),
            rest: Residual::split(v, SPLAT_MODELLED)?,
        })
    }

    fn to_val(&self) -> Val {
        let mut modelled = Vec::new();
        if let Some(texture) = self.texture {
            modelled.push(("m_Texture", texture.to_val()));
        }
        if let Some(normal) = self.normal_map {
            modelled.push(("m_NormalMap", normal.to_val()));
        }
        if self.rest.should_emit("m_TileSize") {
            modelled.push(("m_TileSize", self.tile_size.to_val()));
        }
        if self.rest.should_emit("m_TileOffset") {
            modelled.push(("m_TileOffset", self.tile_offset.to_val()));
        }
        if let Some(specular) = self.specular {
            modelled.push(("m_Specular", specular.to_val()));
        }
        if self.rest.should_emit("m_Smoothness") {
            modelled.push(("m_Smoothness", Val::F32(self.smoothness)));
        }
        if self.rest.should_emit("m_Metallic") {
            modelled.push(("m_Metallic", Val::F32(self.metallic)));
        }
        self.rest.assemble(modelled)
    }
}

/// The `SplatDatabase` struct inside [`TerrainData`]: the alpha (splat) maps
/// and the layers they blend.
#[derive(Clone, Debug, PartialEq, Default)]
pub struct SplatDatabase {
    /// `m_AlphaTextures`: one RGBA texture per four layers; channel `c` of
    /// texture `t` is the blend weight of layer `t * 4 + c`.
    pub alpha_textures: Vec<PPtr>,
    /// `m_TerrainLayers` (2018.3+): one [`TerrainLayer`] per layer.
    pub terrain_layers: Vec<PPtr>,
    /// `m_Splats` (pre-2018.3): the inline layer definitions.
    pub splats: Vec<SplatPrototype>,
    /// `m_AlphamapResolution`.
    pub alphamap_resolution: i32,
    /// `m_BaseMapResolution`.
    pub base_map_resolution: i32,
    /// Fields not modelled above.
    pub rest: Residual,
}

const SPLAT_DB_MODELLED: &[&str] = &[
    "m_AlphaTextures",
    "m_TerrainLayers",
    "m_Splats",
    "m_AlphamapResolution",
    "m_BaseMapResolution",
];

fn opt_models<T: Model>(v: &Val, name: &str) -> Result<Vec<T>> {
    if v.get(name).is_some() {
        get_models(v, name)
    } else {
        Ok(Vec::new())
    }
}

impl Model for SplatDatabase {
    fn from_val(v: &Val) -> Result<SplatDatabase> {
        Ok(SplatDatabase {
            alpha_textures: opt_models(v, "m_AlphaTextures")?,
            terrain_layers: opt_models(v, "m_TerrainLayers")?,
            splats: opt_models(v, "m_Splats")?,
            alphamap_resolution: opt_i32(v, "m_AlphamapResolution")?.unwrap_or(0),
            base_map_resolution: opt_i32(v, "m_BaseMapResolution")?.unwrap_or(0),
            rest: Residual::split(v, SPLAT_DB_MODELLED)?,
        })
    }

    fn to_val(&self) -> Val {
        let mut modelled = Vec::new();
        if self.rest.should_emit("m_AlphaTextures") || !self.alpha_textures.is_empty() {
            modelled.push(("m_AlphaTextures", models_val(&self.alpha_textures)));
        }
        if self.rest.should_emit("m_TerrainLayers") || !self.terrain_layers.is_empty() {
            modelled.push(("m_TerrainLayers", models_val(&self.terrain_layers)));
        }
        if self.rest.should_emit("m_Splats") || !self.splats.is_empty() {
            modelled.push(("m_Splats", models_val(&self.splats)));
        }
        if self.rest.should_emit("m_AlphamapResolution") {
            modelled.push(("m_AlphamapResolution", i(self.alphamap_resolution)));
        }
        if self.rest.should_emit("m_BaseMapResolution") {
            modelled.push(("m_BaseMapResolution", i(self.base_map_resolution)));
        }
        self.rest.assemble(modelled)
    }
}

/// One detail (grass) prototype: what one painted detail layer draws.
#[derive(Clone, Debug, PartialEq)]
pub struct DetailPrototype {
    /// `m_Prototype`: the prefab, for mesh details.
    pub prototype: Option<PPtr>,
    /// `m_PrototypeTexture`: the grass texture, for billboard details.
    pub prototype_texture: Option<PPtr>,
    /// `m_MinWidth` / `m_MaxWidth` / `m_MinHeight` / `m_MaxHeight`.
    pub min_width: f32,
    /// See `min_width`.
    pub max_width: f32,
    /// See `min_width`.
    pub min_height: f32,
    /// See `min_width`.
    pub max_height: f32,
    /// `m_NoiseSpread`.
    pub noise_spread: f32,
    /// `m_Density` (newer versions).
    pub density: Option<f32>,
    /// `m_HealthyColor`.
    pub healthy_color: Option<Color>,
    /// `m_DryColor`.
    pub dry_color: Option<Color>,
    /// `m_RenderMode`: one of [`detail_render_mode`].
    pub render_mode: i32,
    /// `m_UsePrototypeMesh`.
    pub use_prototype_mesh: bool,
    /// `m_UseInstancing` (newer versions).
    pub use_instancing: Option<bool>,
    /// Fields not modelled above.
    pub rest: Residual,
}

const DETAIL_PROTO_MODELLED: &[&str] = &[
    "m_Prototype",
    "m_PrototypeTexture",
    "m_MinWidth",
    "m_MaxWidth",
    "m_MinHeight",
    "m_MaxHeight",
    "m_NoiseSpread",
    "m_Density",
    "m_HealthyColor",
    "m_DryColor",
    "m_RenderMode",
    "m_UsePrototypeMesh",
    "m_UseInstancing",
];

impl Model for DetailPrototype {
    fn from_val(v: &Val) -> Result<DetailPrototype> {
        Ok(DetailPrototype {
            prototype: opt_pptr(v, "m_Prototype")?,
            prototype_texture: opt_pptr(v, "m_PrototypeTexture")?,
            min_width: opt_f32(v, "m_MinWidth")?.unwrap_or(1.0),
            max_width: opt_f32(v, "m_MaxWidth")?.unwrap_or(2.0),
            min_height: opt_f32(v, "m_MinHeight")?.unwrap_or(1.0),
            max_height: opt_f32(v, "m_MaxHeight")?.unwrap_or(2.0),
            noise_spread: opt_f32(v, "m_NoiseSpread")?.unwrap_or(0.1),
            density: opt_f32(v, "m_Density")?,
            healthy_color: opt_model(v, "m_HealthyColor")?,
            dry_color: opt_model(v, "m_DryColor")?,
            render_mode: opt_i32(v, "m_RenderMode")?.unwrap_or(detail_render_mode::GRASS_BILLBOARD),
            use_prototype_mesh: opt_bool(v, "m_UsePrototypeMesh")?.unwrap_or(false),
            use_instancing: opt_bool(v, "m_UseInstancing")?,
            rest: Residual::split(v, DETAIL_PROTO_MODELLED)?,
        })
    }

    fn to_val(&self) -> Val {
        let mut modelled = Vec::new();
        if let Some(p) = self.prototype {
            modelled.push(("m_Prototype", p.to_val()));
        }
        if let Some(p) = self.prototype_texture {
            modelled.push(("m_PrototypeTexture", p.to_val()));
        }
        for (name, value) in [
            ("m_MinWidth", self.min_width),
            ("m_MaxWidth", self.max_width),
            ("m_MinHeight", self.min_height),
            ("m_MaxHeight", self.max_height),
            ("m_NoiseSpread", self.noise_spread),
        ] {
            if self.rest.should_emit(name) {
                modelled.push((name, Val::F32(value)));
            }
        }
        if let Some(density) = self.density {
            modelled.push(("m_Density", Val::F32(density)));
        }
        if let Some(color) = self.healthy_color {
            modelled.push(("m_HealthyColor", color.to_val()));
        }
        if let Some(color) = self.dry_color {
            modelled.push(("m_DryColor", color.to_val()));
        }
        if self.rest.should_emit("m_RenderMode") {
            modelled.push(("m_RenderMode", i(self.render_mode)));
        }
        if self.rest.should_emit("m_UsePrototypeMesh") {
            modelled.push(("m_UsePrototypeMesh", Val::Bool(self.use_prototype_mesh)));
        }
        if let Some(instancing) = self.use_instancing {
            modelled.push(("m_UseInstancing", Val::Bool(instancing)));
        }
        self.rest.assemble(modelled)
    }
}

/// One explicitly placed detail instance, as some Unity versions
/// serialize them inside a patch instead of (or beside) a density grid.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct DetailPatchInstance {
    /// The instance position as serialized: patch-normalised `0..=1`
    /// coordinates in the form this reader recognises (a consumer treats
    /// values outside that range as terrain-normalised instead).
    pub position: Vec3,
    /// The instance scale (`m_Scale`, default 1).
    pub scale: f32,
    /// The instance colour (`m_Color`, default white).
    pub color: Color32,
    /// The detail prototype (layer) index, from the instance's own field
    /// or from the patch's per-layer counts.
    pub layer: usize,
}

/// What one [`DetailPatch`] painted, interpreted tolerantly from whichever
/// layout the writing Unity version used.
#[derive(Clone, Debug, PartialEq)]
pub enum DetailPatchData {
    /// Per-layer density grids: one `patch_resolution²` byte grid per
    /// detail prototype, row-major with `x` varying fastest, each byte
    /// the number of instances painted in that cell.
    Density(Vec<Vec<u8>>),
    /// Explicitly placed instances.
    Instances(Vec<DetailPatchInstance>),
    /// Nothing recognisable (or an empty patch): the residual still
    /// round-trips, there is just no grass to draw from it.
    Empty,
}

/// One detail patch: the painted density data of one terrain tile.
///
/// The patch layout has changed across Unity versions, so a patch is kept
/// wholly in its residual — it round-trips untouched — and interpreted on
/// read by [`DetailPatch::data`], which recognises the density-grid and
/// explicit-instance forms under the field names the versions that write
/// them use. Anything else stays in the residual for a future reader.
#[derive(Clone, Debug, PartialEq, Default)]
pub struct DetailPatch {
    /// Every field of the patch, unmodelled.
    pub rest: Residual,
}

impl DetailPatch {
    /// `m_NumberOfObjects`, when the patch carries it.
    pub fn number_of_objects(&self) -> Option<i32> {
        self.rest
            .get("m_NumberOfObjects")
            .and_then(Val::as_i64)
            .map(|n| n as i32)
    }

    /// The per-layer instance counts (`m_LayerCounts` and its spellings),
    /// when the patch carries them: how many of the patch's instances
    /// belong to each detail prototype, in order.
    pub fn layer_counts(&self) -> Vec<i32> {
        for name in ["m_LayerCounts", "m_LayerCount", "m_CountsPerLayer"] {
            if let Some(Val::Arr(items)) = self.rest.get(name) {
                let counts: Vec<i32> = items
                    .iter()
                    .filter_map(|v| v.as_i64().map(|n| n as i32))
                    .collect();
                if counts.len() == items.len() && !counts.is_empty() {
                    return counts;
                }
            }
        }
        Vec::new()
    }

    /// The painted density bytes, when the patch carries a density grid
    /// under one of its known field names, as a byte blob or an integer
    /// array.
    fn density_bytes(&self) -> Option<Vec<u8>> {
        for name in [
            "m_LayerData",
            "m_Density",
            "m_DetailData",
            "m_Data",
            "m_Values",
            "m_Densities",
        ] {
            match self.rest.get(name) {
                Some(Val::Bytes(bytes) | Val::Typeless(bytes)) if !bytes.is_empty() => {
                    return Some(bytes.clone());
                }
                Some(Val::Arr(items)) if !items.is_empty() => {
                    let bytes: Vec<u8> = items
                        .iter()
                        .filter_map(|v| v.as_i64().map(|n| n.clamp(0, 255) as u8))
                        .collect();
                    if bytes.len() == items.len() {
                        return Some(bytes);
                    }
                }
                _ => {}
            }
        }
        None
    }

    /// The explicit instances, when the patch carries an instance list
    /// under one of its known field names. Each entry is a struct with a
    /// position (`m_Position`), optional scale/colour, and an optional
    /// layer index; entries without their own layer take theirs from
    /// [`DetailPatch::layer_counts`] ranges.
    fn instances(&self) -> Vec<DetailPatchInstance> {
        let counts = self.layer_counts();
        let layer_of = |index: usize| -> usize {
            let mut seen = 0i64;
            for (layer, count) in counts.iter().enumerate() {
                seen += i64::from(*count).max(0);
                if (index as i64) < seen {
                    return layer;
                }
            }
            counts.len().saturating_sub(1)
        };
        for name in [
            "m_Instances",
            "m_DetailInstances",
            "m_InstanceData",
            "m_Objects",
        ] {
            let Some(Val::Arr(items)) = self.rest.get(name) else {
                continue;
            };
            let mut out = Vec::with_capacity(items.len());
            for (index, item) in items.iter().enumerate() {
                let Some(position) = item
                    .get("m_Position")
                    .or_else(|| item.get("position"))
                    .and_then(|v| Vec3::from_val(v).ok())
                else {
                    continue;
                };
                let scale = item.get("m_Scale").and_then(Val::as_f32).unwrap_or(1.0);
                let color = item
                    .get("m_Color")
                    .and_then(|v| Color32::from_val(v).ok())
                    .unwrap_or_default();
                let layer = ["m_PrototypeIndex", "m_LayerIndex", "m_Layer"]
                    .iter()
                    .find_map(|key| item.get(key).and_then(Val::as_i64))
                    .map(|n| n.max(0) as usize)
                    .unwrap_or_else(|| layer_of(index));
                out.push(DetailPatchInstance {
                    position,
                    scale,
                    color,
                    layer,
                });
            }
            if !out.is_empty() {
                return out;
            }
        }
        Vec::new()
    }

    /// Interpret the patch: explicit instances when it carries them, else
    /// the density grids, else [`DetailPatchData::Empty`].
    ///
    /// `patch_resolution` is the database's samples per patch side and
    /// `layer_count` its prototype count; both only size the density
    /// interpretation. The density bytes are read layer-major (one whole
    /// grid per prototype, the order `GetDetailLayer` exposes); when the
    /// byte count does not divide by the grid, the largest whole number
    /// of grids that fits is taken, and a grid count above `layer_count`
    /// is truncated to it. A patch whose density is all zero still
    /// reports its grids (the caller may skip them cheaply).
    pub fn data(&self, patch_resolution: usize, layer_count: usize) -> DetailPatchData {
        let instances = self.instances();
        if !instances.is_empty() {
            return DetailPatchData::Instances(instances);
        }
        let Some(bytes) = self.density_bytes() else {
            return DetailPatchData::Empty;
        };
        let grid = patch_resolution.saturating_mul(patch_resolution);
        if grid == 0 {
            return DetailPatchData::Empty;
        }
        let mut layers = bytes.len() / grid;
        if layer_count > 0 {
            layers = layers.min(layer_count);
        }
        if layers == 0 {
            return DetailPatchData::Empty;
        }
        DetailPatchData::Density(
            (0..layers)
                .map(|layer| bytes[layer * grid..(layer + 1) * grid].to_vec())
                .collect(),
        )
    }
}

impl Model for DetailPatch {
    fn from_val(v: &Val) -> Result<DetailPatch> {
        Ok(DetailPatch {
            rest: Residual::split(v, &[])?,
        })
    }

    fn to_val(&self) -> Val {
        self.rest.assemble(Vec::new())
    }
}

/// The `DetailDatabase` struct inside [`TerrainData`]: the grass prototypes
/// and their painted patches.
#[derive(Clone, Debug, PartialEq, Default)]
pub struct DetailDatabase {
    /// `m_DetailPrototypes`.
    pub detail_prototypes: Vec<DetailPrototype>,
    /// `m_Patches`.
    pub patches: Vec<DetailPatch>,
    /// `m_PatchResolution`: detail samples per patch side.
    pub patch_resolution: Option<i32>,
    /// `m_PatchCount`: patches per side.
    pub patch_count: Option<i32>,
    /// Fields not modelled above.
    pub rest: Residual,
}

const DETAIL_DB_MODELLED: &[&str] = &[
    "m_DetailPrototypes",
    "m_Patches",
    "m_PatchResolution",
    "m_PatchCount",
];

impl Model for DetailDatabase {
    fn from_val(v: &Val) -> Result<DetailDatabase> {
        Ok(DetailDatabase {
            detail_prototypes: opt_models(v, "m_DetailPrototypes")?,
            patches: opt_models(v, "m_Patches")?,
            patch_resolution: opt_i32(v, "m_PatchResolution")?,
            patch_count: opt_i32(v, "m_PatchCount")?,
            rest: Residual::split(v, DETAIL_DB_MODELLED)?,
        })
    }

    fn to_val(&self) -> Val {
        let mut modelled = Vec::new();
        if self.rest.should_emit("m_DetailPrototypes") || !self.detail_prototypes.is_empty() {
            modelled.push(("m_DetailPrototypes", models_val(&self.detail_prototypes)));
        }
        if self.rest.should_emit("m_Patches") || !self.patches.is_empty() {
            modelled.push(("m_Patches", models_val(&self.patches)));
        }
        if let Some(resolution) = self.patch_resolution {
            modelled.push(("m_PatchResolution", i(resolution)));
        }
        if let Some(count) = self.patch_count {
            modelled.push(("m_PatchCount", i(count)));
        }
        self.rest.assemble(modelled)
    }
}

/// One placed tree (an element of `m_TreeInstances`).
#[derive(Clone, Debug, PartialEq)]
pub struct TreeInstance {
    /// `m_Position`: normalised terrain coordinates (`x`/`z` in `0..=1`
    /// across the terrain, `y` the normalised height at that point).
    pub position: Vec3,
    /// `m_WidthScale`.
    pub width_scale: f32,
    /// `m_HeightScale`.
    pub height_scale: f32,
    /// `m_Color`.
    pub color: Color32,
    /// `m_LightmapColor`.
    pub lightmap_color: Color32,
    /// `m_PrototypeIndex`: index into [`TerrainData::tree_prototypes`].
    pub prototype_index: i32,
    /// `m_Rotation`: yaw in radians.
    pub rotation: f32,
    /// Fields not modelled above.
    pub rest: Residual,
}

const TREE_INSTANCE_MODELLED: &[&str] = &[
    "m_Position",
    "m_WidthScale",
    "m_HeightScale",
    "m_Color",
    "m_LightmapColor",
    "m_PrototypeIndex",
    "m_Rotation",
];

impl Model for TreeInstance {
    fn from_val(v: &Val) -> Result<TreeInstance> {
        Ok(TreeInstance {
            position: opt_model(v, "m_Position")?.unwrap_or(Vec3::new(0.0, 0.0, 0.0)),
            width_scale: opt_f32(v, "m_WidthScale")?.unwrap_or(1.0),
            height_scale: opt_f32(v, "m_HeightScale")?.unwrap_or(1.0),
            color: opt_model(v, "m_Color")?.unwrap_or_default(),
            lightmap_color: opt_model(v, "m_LightmapColor")?.unwrap_or_default(),
            prototype_index: opt_i32(v, "m_PrototypeIndex")?.unwrap_or(0),
            rotation: opt_f32(v, "m_Rotation")?.unwrap_or(0.0),
            rest: Residual::split(v, TREE_INSTANCE_MODELLED)?,
        })
    }

    fn to_val(&self) -> Val {
        let mut modelled = Vec::new();
        if self.rest.should_emit("m_Position") {
            modelled.push(("m_Position", self.position.to_val()));
        }
        if self.rest.should_emit("m_WidthScale") {
            modelled.push(("m_WidthScale", Val::F32(self.width_scale)));
        }
        if self.rest.should_emit("m_HeightScale") {
            modelled.push(("m_HeightScale", Val::F32(self.height_scale)));
        }
        if self.rest.should_emit("m_Color") {
            modelled.push(("m_Color", self.color.to_val()));
        }
        if self.rest.should_emit("m_LightmapColor") {
            modelled.push(("m_LightmapColor", self.lightmap_color.to_val()));
        }
        if self.rest.should_emit("m_PrototypeIndex") {
            modelled.push(("m_PrototypeIndex", i(self.prototype_index)));
        }
        if self.rest.should_emit("m_Rotation") {
            modelled.push(("m_Rotation", Val::F32(self.rotation)));
        }
        self.rest.assemble(modelled)
    }
}

/// One tree prototype (an element of `m_TreePrototypes`): the prefab every
/// instance of this kind draws.
#[derive(Clone, Debug, PartialEq)]
pub struct TreePrototype {
    /// `m_Prefab`: the prototype's root `GameObject`.
    pub prefab: Option<PPtr>,
    /// `m_BendFactor`: wind bend amount.
    pub bend_factor: f32,
    /// Fields not modelled above.
    pub rest: Residual,
}

const TREE_PROTO_MODELLED: &[&str] = &["m_Prefab", "m_BendFactor"];

impl Model for TreePrototype {
    fn from_val(v: &Val) -> Result<TreePrototype> {
        Ok(TreePrototype {
            prefab: opt_pptr(v, "m_Prefab")?,
            bend_factor: opt_f32(v, "m_BendFactor")?.unwrap_or(0.0),
            rest: Residual::split(v, TREE_PROTO_MODELLED)?,
        })
    }

    fn to_val(&self) -> Val {
        let mut modelled = Vec::new();
        if let Some(prefab) = self.prefab {
            modelled.push(("m_Prefab", prefab.to_val()));
        }
        if self.rest.should_emit("m_BendFactor") {
            modelled.push(("m_BendFactor", Val::F32(self.bend_factor)));
        }
        self.rest.assemble(modelled)
    }
}

/// A typed `TerrainData` (class 156): the asset a [`Terrain`] draws.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct TerrainData {
    /// `m_Name`.
    pub name: String,
    /// `m_Heightmap`.
    pub heightmap: Heightmap,
    /// `m_SplatDatabase`.
    pub splat_database: SplatDatabase,
    /// `m_DetailDatabase`.
    pub detail_database: DetailDatabase,
    /// `m_TreeInstances`.
    pub tree_instances: Vec<TreeInstance>,
    /// `m_TreePrototypes`.
    pub tree_prototypes: Vec<TreePrototype>,
    /// `m_WavingGrassStrength` / `m_WavingGrassAmount` / `m_WavingGrassSpeed`.
    pub waving_grass_strength: Option<f32>,
    /// See `waving_grass_strength`.
    pub waving_grass_amount: Option<f32>,
    /// See `waving_grass_strength`.
    pub waving_grass_speed: Option<f32>,
    /// `m_WavingGrassTint`.
    pub waving_grass_tint: Option<Color>,
    /// `m_Thickness` (collision thickness, newer versions).
    pub thickness: Option<f32>,
    /// Fields not modelled above.
    pub rest: Residual,
}

const TERRAIN_DATA_MODELLED: &[&str] = &[
    "m_Name",
    "m_Heightmap",
    "m_SplatDatabase",
    "m_DetailDatabase",
    "m_TreeInstances",
    "m_TreePrototypes",
    "m_WavingGrassStrength",
    "m_WavingGrassAmount",
    "m_WavingGrassSpeed",
    "m_WavingGrassTint",
    "m_Thickness",
];

impl Model for TerrainData {
    fn from_val(v: &Val) -> Result<TerrainData> {
        Ok(TerrainData {
            name: opt_string(v, "m_Name")?.unwrap_or_default(),
            heightmap: opt_model(v, "m_Heightmap")?.unwrap_or_default(),
            splat_database: opt_model(v, "m_SplatDatabase")?.unwrap_or_default(),
            detail_database: opt_model(v, "m_DetailDatabase")?.unwrap_or_default(),
            tree_instances: opt_models(v, "m_TreeInstances")?,
            tree_prototypes: opt_models(v, "m_TreePrototypes")?,
            waving_grass_strength: opt_f32(v, "m_WavingGrassStrength")?,
            waving_grass_amount: opt_f32(v, "m_WavingGrassAmount")?,
            waving_grass_speed: opt_f32(v, "m_WavingGrassSpeed")?,
            waving_grass_tint: opt_model(v, "m_WavingGrassTint")?,
            thickness: opt_f32(v, "m_Thickness")?,
            rest: Residual::split(v, TERRAIN_DATA_MODELLED)?,
        })
    }

    fn to_val(&self) -> Val {
        let mut modelled = Vec::new();
        if self.rest.should_emit("m_Name") || !self.name.is_empty() {
            modelled.push(("m_Name", Val::Str(self.name.clone())));
        }
        if self.rest.should_emit("m_Heightmap") || !self.heightmap.heights.is_empty() {
            modelled.push(("m_Heightmap", self.heightmap.to_val()));
        }
        if self.rest.should_emit("m_SplatDatabase")
            || !self.splat_database.alpha_textures.is_empty()
            || !self.splat_database.terrain_layers.is_empty()
            || !self.splat_database.splats.is_empty()
        {
            modelled.push(("m_SplatDatabase", self.splat_database.to_val()));
        }
        if self.rest.should_emit("m_DetailDatabase")
            || !self.detail_database.detail_prototypes.is_empty()
            || !self.detail_database.patches.is_empty()
        {
            modelled.push(("m_DetailDatabase", self.detail_database.to_val()));
        }
        if self.rest.should_emit("m_TreeInstances") || !self.tree_instances.is_empty() {
            modelled.push(("m_TreeInstances", models_val(&self.tree_instances)));
        }
        if self.rest.should_emit("m_TreePrototypes") || !self.tree_prototypes.is_empty() {
            modelled.push(("m_TreePrototypes", models_val(&self.tree_prototypes)));
        }
        if let Some(value) = self.waving_grass_strength {
            modelled.push(("m_WavingGrassStrength", Val::F32(value)));
        }
        if let Some(value) = self.waving_grass_amount {
            modelled.push(("m_WavingGrassAmount", Val::F32(value)));
        }
        if let Some(value) = self.waving_grass_speed {
            modelled.push(("m_WavingGrassSpeed", Val::F32(value)));
        }
        if let Some(tint) = self.waving_grass_tint {
            modelled.push(("m_WavingGrassTint", tint.to_val()));
        }
        if let Some(thickness) = self.thickness {
            modelled.push(("m_Thickness", Val::F32(thickness)));
        }
        self.rest.assemble(modelled)
    }
}

impl Class for TerrainData {
    const CLASS_ID: i32 = ids::TERRAIN_DATA;
}

/// A typed `TerrainLayer` (class 1953259897): one splat layer's textures and
/// surface parameters. (Class 195 is `NavMeshAgent`; terrain layers live in
/// the hashed-id range Unity uses for newer classes.)
#[derive(Clone, Debug, PartialEq)]
pub struct TerrainLayer {
    /// `m_Name`.
    pub name: String,
    /// `m_DiffuseTexture`.
    pub diffuse_texture: Option<PPtr>,
    /// `m_NormalMapTexture`.
    pub normal_map_texture: Option<PPtr>,
    /// `m_MaskMapTexture` (R metallic, G occlusion, B height, A smoothness
    /// in the URP/HDRP terrain shader).
    pub mask_map_texture: Option<PPtr>,
    /// `m_TileSize`: world units one texture repeat covers.
    pub tile_size: Vec2,
    /// `m_TileOffset`.
    pub tile_offset: Vec2,
    /// `m_Specular`.
    pub specular: Option<Color>,
    /// `m_Smoothness`.
    pub smoothness: f32,
    /// `m_Metallic`.
    pub metallic: f32,
    /// `m_NormalScale`.
    pub normal_scale: Option<f32>,
    /// `m_SmoothnessSource`.
    pub smoothness_source: Option<i32>,
    /// `m_DiffuseRemapMin` / `m_DiffuseRemapMax` (HDRP channel remapping).
    pub diffuse_remap_min: Option<Vec4>,
    /// See `diffuse_remap_min`.
    pub diffuse_remap_max: Option<Vec4>,
    /// `m_MaskMapRemapMin` / `m_MaskMapRemapMax`.
    pub mask_map_remap_min: Option<Vec4>,
    /// See `mask_map_remap_min`.
    pub mask_map_remap_max: Option<Vec4>,
    /// Fields not modelled above.
    pub rest: Residual,
}

const TERRAIN_LAYER_MODELLED: &[&str] = &[
    "m_Name",
    "m_DiffuseTexture",
    "m_NormalMapTexture",
    "m_MaskMapTexture",
    "m_TileSize",
    "m_TileOffset",
    "m_Specular",
    "m_Smoothness",
    "m_Metallic",
    "m_NormalScale",
    "m_SmoothnessSource",
    "m_DiffuseRemapMin",
    "m_DiffuseRemapMax",
    "m_MaskMapRemapMin",
    "m_MaskMapRemapMax",
];

impl Model for TerrainLayer {
    fn from_val(v: &Val) -> Result<TerrainLayer> {
        Ok(TerrainLayer {
            name: opt_string(v, "m_Name")?.unwrap_or_default(),
            diffuse_texture: opt_pptr(v, "m_DiffuseTexture")?,
            normal_map_texture: opt_pptr(v, "m_NormalMapTexture")?,
            mask_map_texture: opt_pptr(v, "m_MaskMapTexture")?,
            tile_size: opt_model(v, "m_TileSize")?.unwrap_or(Vec2::new(15.0, 15.0)),
            tile_offset: opt_model(v, "m_TileOffset")?.unwrap_or(Vec2::new(0.0, 0.0)),
            specular: opt_model(v, "m_Specular")?,
            smoothness: opt_f32(v, "m_Smoothness")?.unwrap_or(0.0),
            metallic: opt_f32(v, "m_Metallic")?.unwrap_or(0.0),
            normal_scale: opt_f32(v, "m_NormalScale")?,
            smoothness_source: opt_i32(v, "m_SmoothnessSource")?,
            diffuse_remap_min: opt_model(v, "m_DiffuseRemapMin")?,
            diffuse_remap_max: opt_model(v, "m_DiffuseRemapMax")?,
            mask_map_remap_min: opt_model(v, "m_MaskMapRemapMin")?,
            mask_map_remap_max: opt_model(v, "m_MaskMapRemapMax")?,
            rest: Residual::split(v, TERRAIN_LAYER_MODELLED)?,
        })
    }

    fn to_val(&self) -> Val {
        let mut modelled = vec![("m_Name", Val::Str(self.name.clone()))];
        if let Some(p) = self.diffuse_texture {
            modelled.push(("m_DiffuseTexture", p.to_val()));
        }
        if let Some(p) = self.normal_map_texture {
            modelled.push(("m_NormalMapTexture", p.to_val()));
        }
        if let Some(p) = self.mask_map_texture {
            modelled.push(("m_MaskMapTexture", p.to_val()));
        }
        if self.rest.should_emit("m_TileSize") {
            modelled.push(("m_TileSize", self.tile_size.to_val()));
        }
        if self.rest.should_emit("m_TileOffset") {
            modelled.push(("m_TileOffset", self.tile_offset.to_val()));
        }
        if let Some(specular) = self.specular {
            modelled.push(("m_Specular", specular.to_val()));
        }
        if self.rest.should_emit("m_Smoothness") {
            modelled.push(("m_Smoothness", Val::F32(self.smoothness)));
        }
        if self.rest.should_emit("m_Metallic") {
            modelled.push(("m_Metallic", Val::F32(self.metallic)));
        }
        if let Some(scale) = self.normal_scale {
            modelled.push(("m_NormalScale", Val::F32(scale)));
        }
        if let Some(source) = self.smoothness_source {
            modelled.push(("m_SmoothnessSource", i(source)));
        }
        if let Some(remap) = self.diffuse_remap_min {
            modelled.push(("m_DiffuseRemapMin", remap.to_val()));
        }
        if let Some(remap) = self.diffuse_remap_max {
            modelled.push(("m_DiffuseRemapMax", remap.to_val()));
        }
        if let Some(remap) = self.mask_map_remap_min {
            modelled.push(("m_MaskMapRemapMin", remap.to_val()));
        }
        if let Some(remap) = self.mask_map_remap_max {
            modelled.push(("m_MaskMapRemapMax", remap.to_val()));
        }
        self.rest.assemble(modelled)
    }
}

impl Class for TerrainLayer {
    const CLASS_ID: i32 = ids::TERRAIN_LAYER;
}

/// A typed `Terrain` (class 218): the component that draws a [`TerrainData`].
#[derive(Clone, Debug, PartialEq)]
pub struct Terrain {
    /// `m_GameObject`.
    pub game_object: PPtr,
    /// `m_Enabled`.
    pub enabled: bool,
    /// `m_TerrainData`.
    pub terrain_data: Option<PPtr>,
    /// `m_TreeDistance`: trees draw within this distance.
    pub tree_distance: Option<f32>,
    /// `m_TreeBillboardDistance`: past this, trees become billboards.
    pub tree_billboard_distance: Option<f32>,
    /// `m_TreeCrossFadeLength`.
    pub tree_cross_fade_length: Option<f32>,
    /// `m_TreeMaximumFullLODCount`.
    pub tree_maximum_full_lod_count: Option<i32>,
    /// `m_DetailObjectDistance`.
    pub detail_object_distance: Option<f32>,
    /// `m_DetailObjectDensity`.
    pub detail_object_density: Option<f32>,
    /// `m_HeightmapPixelError`: tessellation error budget in pixels.
    pub heightmap_pixel_error: Option<f32>,
    /// `m_SplatMapDistance`: past this the basemap replaces the splat blend.
    pub splat_map_distance: Option<f32>,
    /// `m_HeightmapMaximumLOD`.
    pub heightmap_maximum_lod: Option<i32>,
    /// `m_ShadowCastingMode`: one of [`shadow_casting_mode`].
    pub shadow_casting_mode: Option<i32>,
    /// `m_DrawHeightmap`.
    pub draw_heightmap: bool,
    /// `m_DrawTreesAndFoliage`.
    pub draw_trees_and_foliage: bool,
    /// `m_ReflectionProbeUsage`.
    pub reflection_probe_usage: Option<i32>,
    /// `m_MaterialTemplate`: a custom terrain material, when set.
    pub material_template: Option<PPtr>,
    /// `m_BakeLightProbesForTrees`.
    pub bake_light_probes_for_trees: Option<bool>,
    /// `m_PreserveTreePrototypeLayers`.
    pub preserve_tree_prototype_layers: Option<bool>,
    /// `m_LightmapIndex` (see [`Terrain::lightmap_index`]).
    pub lightmap_index_raw: Option<i32>,
    /// `m_LightmapScaleOffset`.
    pub lightmap_scale_offset: Option<Vec4>,
    /// `m_RealtimeLightmapIndex`.
    pub realtime_lightmap_index_raw: Option<i32>,
    /// `m_RealtimeLightmapScaleOffset`.
    pub realtime_lightmap_scale_offset: Option<Vec4>,
    /// Fields not modelled above.
    pub rest: Residual,
}

impl Terrain {
    /// The baked-lightmap page this terrain samples, when lightmapped:
    /// `None` for a missing field, `-1`, or the `65535` sentinel.
    pub fn lightmap_index(&self) -> Option<usize> {
        match self.lightmap_index_raw {
            Some(index) if index >= 0 && index != 65535 => Some(index as usize),
            _ => None,
        }
    }

    /// Whether the terrain mesh casts into the shadow map.
    pub fn casts_shadow(&self) -> bool {
        self.shadow_casting_mode.unwrap_or(shadow_casting_mode::ON) != shadow_casting_mode::OFF
    }
}

const TERRAIN_MODELLED: &[&str] = &[
    "m_GameObject",
    "m_Enabled",
    "m_TerrainData",
    "m_TreeDistance",
    "m_TreeBillboardDistance",
    "m_TreeCrossFadeLength",
    "m_TreeMaximumFullLODCount",
    "m_DetailObjectDistance",
    "m_DetailObjectDensity",
    "m_HeightmapPixelError",
    "m_SplatMapDistance",
    "m_HeightmapMaximumLOD",
    "m_ShadowCastingMode",
    "m_DrawHeightmap",
    "m_DrawTreesAndFoliage",
    "m_ReflectionProbeUsage",
    "m_MaterialTemplate",
    "m_BakeLightProbesForTrees",
    "m_PreserveTreePrototypeLayers",
    "m_LightmapIndex",
    "m_LightmapScaleOffset",
    "m_RealtimeLightmapIndex",
    "m_RealtimeLightmapScaleOffset",
];

impl Model for Terrain {
    fn from_val(v: &Val) -> Result<Terrain> {
        Ok(Terrain {
            game_object: opt_pptr(v, "m_GameObject")?.unwrap_or_default(),
            enabled: opt_bool(v, "m_Enabled")?.unwrap_or(true),
            terrain_data: opt_pptr(v, "m_TerrainData")?,
            tree_distance: opt_f32(v, "m_TreeDistance")?,
            tree_billboard_distance: opt_f32(v, "m_TreeBillboardDistance")?,
            tree_cross_fade_length: opt_f32(v, "m_TreeCrossFadeLength")?,
            tree_maximum_full_lod_count: opt_i32(v, "m_TreeMaximumFullLODCount")?,
            detail_object_distance: opt_f32(v, "m_DetailObjectDistance")?,
            detail_object_density: opt_f32(v, "m_DetailObjectDensity")?,
            heightmap_pixel_error: opt_f32(v, "m_HeightmapPixelError")?,
            splat_map_distance: opt_f32(v, "m_SplatMapDistance")?,
            heightmap_maximum_lod: opt_i32(v, "m_HeightmapMaximumLOD")?,
            shadow_casting_mode: opt_i32(v, "m_ShadowCastingMode")?,
            draw_heightmap: opt_bool(v, "m_DrawHeightmap")?.unwrap_or(true),
            draw_trees_and_foliage: opt_bool(v, "m_DrawTreesAndFoliage")?.unwrap_or(true),
            reflection_probe_usage: opt_i32(v, "m_ReflectionProbeUsage")?,
            material_template: opt_pptr(v, "m_MaterialTemplate")?,
            bake_light_probes_for_trees: opt_bool(v, "m_BakeLightProbesForTrees")?,
            preserve_tree_prototype_layers: opt_bool(v, "m_PreserveTreePrototypeLayers")?,
            lightmap_index_raw: opt_i32(v, "m_LightmapIndex")?,
            lightmap_scale_offset: opt_model(v, "m_LightmapScaleOffset")?,
            realtime_lightmap_index_raw: opt_i32(v, "m_RealtimeLightmapIndex")?,
            realtime_lightmap_scale_offset: opt_model(v, "m_RealtimeLightmapScaleOffset")?,
            rest: Residual::split(v, TERRAIN_MODELLED)?,
        })
    }

    fn to_val(&self) -> Val {
        let mut modelled = vec![
            ("m_GameObject", self.game_object.to_val()),
            ("m_Enabled", Val::Bool(self.enabled)),
        ];
        if let Some(data) = self.terrain_data {
            modelled.push(("m_TerrainData", data.to_val()));
        }
        fn push_f32(
            modelled: &mut Vec<(&'static str, Val)>,
            name: &'static str,
            value: Option<f32>,
        ) {
            if let Some(value) = value {
                modelled.push((name, Val::F32(value)));
            }
        }
        push_f32(&mut modelled, "m_TreeDistance", self.tree_distance);
        push_f32(
            &mut modelled,
            "m_TreeBillboardDistance",
            self.tree_billboard_distance,
        );
        push_f32(
            &mut modelled,
            "m_TreeCrossFadeLength",
            self.tree_cross_fade_length,
        );
        if let Some(count) = self.tree_maximum_full_lod_count {
            modelled.push(("m_TreeMaximumFullLODCount", i(count)));
        }
        push_f32(
            &mut modelled,
            "m_DetailObjectDistance",
            self.detail_object_distance,
        );
        push_f32(
            &mut modelled,
            "m_DetailObjectDensity",
            self.detail_object_density,
        );
        push_f32(
            &mut modelled,
            "m_HeightmapPixelError",
            self.heightmap_pixel_error,
        );
        push_f32(&mut modelled, "m_SplatMapDistance", self.splat_map_distance);
        if let Some(lod) = self.heightmap_maximum_lod {
            modelled.push(("m_HeightmapMaximumLOD", i(lod)));
        }
        if let Some(mode) = self.shadow_casting_mode {
            modelled.push(("m_ShadowCastingMode", i(mode)));
        }
        if self.rest.should_emit("m_DrawHeightmap") {
            modelled.push(("m_DrawHeightmap", Val::Bool(self.draw_heightmap)));
        }
        if self.rest.should_emit("m_DrawTreesAndFoliage") {
            modelled.push((
                "m_DrawTreesAndFoliage",
                Val::Bool(self.draw_trees_and_foliage),
            ));
        }
        if let Some(usage) = self.reflection_probe_usage {
            modelled.push(("m_ReflectionProbeUsage", i(usage)));
        }
        if let Some(material) = self.material_template {
            modelled.push(("m_MaterialTemplate", material.to_val()));
        }
        if let Some(bake) = self.bake_light_probes_for_trees {
            modelled.push(("m_BakeLightProbesForTrees", Val::Bool(bake)));
        }
        if let Some(preserve) = self.preserve_tree_prototype_layers {
            modelled.push(("m_PreserveTreePrototypeLayers", Val::Bool(preserve)));
        }
        if let Some(index) = self.lightmap_index_raw {
            modelled.push(("m_LightmapIndex", i(index)));
        }
        if let Some(st) = self.lightmap_scale_offset {
            modelled.push(("m_LightmapScaleOffset", st.to_val()));
        }
        if let Some(index) = self.realtime_lightmap_index_raw {
            modelled.push(("m_RealtimeLightmapIndex", i(index)));
        }
        if let Some(st) = self.realtime_lightmap_scale_offset {
            modelled.push(("m_RealtimeLightmapScaleOffset", st.to_val()));
        }
        self.rest.assemble(modelled)
    }
}

impl Class for Terrain {
    const CLASS_ID: i32 = ids::TERRAIN;
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::fields::obj;

    fn pptr(path_id: i64) -> Val {
        PPtr {
            file_id: 0,
            path_id,
        }
        .to_val()
    }

    fn sample_data() -> Val {
        obj(vec![
            ("m_Name", Val::Str("Terrain".into())),
            (
                "m_Heightmap",
                obj(vec![
                    ("m_Resolution", i(3)),
                    ("m_Scale", Vec3::new(2.0, 10.0, 2.0).to_val()),
                    (
                        "m_Heights",
                        Val::Arr(vec![
                            u(0u32),
                            u(16384u32),
                            u(32768u32),
                            u(65535u32),
                            u(32768u32),
                            u(0u32),
                            u(0u32),
                            u(0u32),
                            u(65535u32),
                        ]),
                    ),
                ]),
            ),
            (
                "m_SplatDatabase",
                obj(vec![
                    ("m_AlphaTextures", Val::Arr(vec![pptr(20)])),
                    ("m_TerrainLayers", Val::Arr(vec![pptr(21), pptr(22)])),
                    ("m_AlphamapResolution", i(512)),
                    ("m_BaseMapResolution", i(1024)),
                ]),
            ),
            (
                "m_DetailDatabase",
                obj(vec![
                    (
                        "m_DetailPrototypes",
                        Val::Arr(vec![obj(vec![
                            ("m_PrototypeTexture", pptr(30)),
                            ("m_RenderMode", i(detail_render_mode::GRASS)),
                            (
                                "m_HealthyColor",
                                Color {
                                    r: 0.2,
                                    g: 0.6,
                                    b: 0.2,
                                    a: 1.0,
                                }
                                .to_val(),
                            ),
                        ])]),
                    ),
                    (
                        "m_Patches",
                        Val::Arr(vec![obj(vec![
                            ("m_NumberOfObjects", i(42)),
                            ("m_SomeFutureField", Val::F32(1.5)),
                        ])]),
                    ),
                    ("m_PatchResolution", i(16)),
                    ("m_PatchCount", i(8)),
                ]),
            ),
            (
                "m_TreeInstances",
                Val::Arr(vec![obj(vec![
                    ("m_Position", Vec3::new(0.25, 0.5, 0.75).to_val()),
                    ("m_WidthScale", Val::F32(1.2)),
                    ("m_HeightScale", Val::F32(0.9)),
                    ("m_Color", obj(vec![("rgba", u(0xff80_4020u32))])),
                    ("m_PrototypeIndex", i(1)),
                    ("m_Rotation", Val::F32(1.57)),
                ])]),
            ),
            (
                "m_TreePrototypes",
                Val::Arr(vec![
                    obj(vec![
                        ("m_Prefab", pptr(40)),
                        ("m_BendFactor", Val::F32(0.5)),
                    ]),
                    obj(vec![
                        ("m_Prefab", pptr(41)),
                        ("m_BendFactor", Val::F32(0.0)),
                    ]),
                ]),
            ),
            ("m_WavingGrassStrength", Val::F32(0.5)),
            ("m_UnknownFutureField", i(7)),
        ])
    }

    #[test]
    fn terrain_data_round_trips_with_residual() {
        let data = TerrainData::from_val(&sample_data()).expect("parse");
        assert_eq!(data.name, "Terrain");
        assert_eq!(data.heightmap.effective_resolution(), 3);
        assert_eq!(data.heightmap.size(), Vec3::new(4.0, 10.0, 4.0));
        assert_eq!(data.heightmap.normalized_at(0, 1), 1.0);
        assert_eq!(data.heightmap.normalized_at(2, 0), 32768.0 / 65535.0);
        // Clamped outside the grid.
        assert_eq!(
            data.heightmap.normalized_at(-5, 99),
            0.0,
            "clamped to (0, 2)"
        );
        assert_eq!(data.splat_database.alpha_textures[0].path_id, 20);
        assert_eq!(data.splat_database.terrain_layers.len(), 2);
        assert_eq!(data.splat_database.alphamap_resolution, 512);
        assert_eq!(data.detail_database.detail_prototypes.len(), 1);
        assert_eq!(
            data.detail_database.detail_prototypes[0].render_mode,
            detail_render_mode::GRASS
        );
        // The patch is residual-only but readable and round-trips.
        assert_eq!(
            data.detail_database.patches[0].number_of_objects(),
            Some(42)
        );
        assert_eq!(data.tree_instances.len(), 1);
        assert_eq!(data.tree_instances[0].prototype_index, 1);
        assert_eq!(data.tree_instances[0].color.to_rgba_f32()[0], 32.0 / 255.0);
        assert_eq!(data.tree_prototypes[1].prefab.map(|p| p.path_id), Some(41));
        assert_eq!(data.rest.get("m_UnknownFutureField"), Some(&i(7)));
        let back = TerrainData::from_val(&data.to_val()).expect("re-parse");
        assert_eq!(back, data);
        assert!(sample_data().identical(&data.to_val()));
    }

    #[test]
    fn detail_patch_density_and_instances_are_read_tolerantly() {
        // Density form: two layers of 2x2 grids in one byte blob.
        let patch = DetailPatch::from_val(&obj(vec![
            ("m_NumberOfObjects", i(5)),
            ("m_LayerData", Val::Bytes(vec![1, 0, 2, 0, 0, 3, 0, 0])),
            ("m_SomeFutureField", Val::F32(1.5)),
        ]))
        .expect("parse density patch");
        assert_eq!(
            patch.data(2, 2),
            DetailPatchData::Density(vec![vec![1, 0, 2, 0], vec![0, 3, 0, 0]])
        );
        // The residual still round-trips exactly, future field included.
        let back = DetailPatch::from_val(&patch.to_val()).expect("re-parse");
        assert_eq!(back, patch);

        // Integer-array density, truncated to the prototype count.
        let patch = DetailPatch::from_val(&obj(vec![(
            "m_Density",
            Val::Arr(vec![i(1), i(1), i(1), i(1), i(9), i(9), i(9), i(9)]),
        )]))
        .expect("parse int density");
        assert_eq!(
            patch.data(2, 1),
            DetailPatchData::Density(vec![vec![1, 1, 1, 1]])
        );

        // Instance form: layers from the per-layer counts when an entry
        // carries none of its own.
        let instance = |x: f32, z: f32| {
            obj(vec![
                ("m_Position", Vec3::new(x, 0.0, z).to_val()),
                ("m_Scale", Val::F32(1.5)),
            ])
        };
        let patch = DetailPatch::from_val(&obj(vec![
            ("m_NumberOfObjects", i(3)),
            ("m_LayerCounts", Val::Arr(vec![i(2), i(1)])),
            (
                "m_Instances",
                Val::Arr(vec![
                    instance(0.1, 0.2),
                    instance(0.3, 0.4),
                    instance(0.5, 0.6),
                ]),
            ),
        ]))
        .expect("parse instance patch");
        assert_eq!(patch.layer_counts(), vec![2, 1]);
        let DetailPatchData::Instances(instances) = patch.data(16, 2) else {
            panic!("expected instances");
        };
        assert_eq!(instances.len(), 3);
        assert_eq!(instances[0].layer, 0);
        assert_eq!(instances[2].layer, 1);
        assert_eq!(instances[0].scale, 1.5);
        assert_eq!(instances[1].position, Vec3::new(0.3, 0.0, 0.4));

        // Nothing recognisable: empty, but still round-tripping.
        let patch = DetailPatch::from_val(&obj(vec![("m_NumberOfObjects", i(0))]))
            .expect("parse empty patch");
        assert_eq!(patch.data(16, 2), DetailPatchData::Empty);
    }

    #[test]
    fn heights_accept_floats_and_byte_blobs() {
        let floats = Heights::from_val(&Val::Arr(vec![Val::F32(0.0), Val::F32(0.5)])).unwrap();
        assert_eq!(floats.normalized(1), 0.5);
        let bytes = Heights::from_val(&Val::Typeless(vec![0xff, 0xff, 0x00, 0x80])).unwrap();
        assert_eq!(bytes.normalized(0), 1.0);
        assert_eq!(bytes.normalized(1), 32768.0 / 65535.0);
        // A resolution field that disagrees with the sample count is ignored
        // in favour of the square root.
        let map = Heightmap {
            resolution: 513,
            heights: Heights::U16(vec![0; 25]),
            ..Default::default()
        };
        assert_eq!(map.effective_resolution(), 5);
    }

    #[test]
    fn legacy_splats_and_minimal_data_default() {
        let v = obj(vec![(
            "m_SplatDatabase",
            obj(vec![(
                "m_Splats",
                Val::Arr(vec![obj(vec![
                    ("m_Texture", pptr(5)),
                    ("m_TileSize", Vec2::new(8.0, 8.0).to_val()),
                ])]),
            )]),
        )]);
        let data = TerrainData::from_val(&v).expect("parse legacy");
        assert_eq!(data.splat_database.splats.len(), 1);
        assert_eq!(data.splat_database.splats[0].tile_size, Vec2::new(8.0, 8.0));
        assert!(data.heightmap.heights.is_empty());
        let back = TerrainData::from_val(&data.to_val()).expect("re-parse");
        assert_eq!(back, data);

        let empty = TerrainData::from_val(&obj(vec![])).expect("parse empty");
        assert_eq!(empty.heightmap.effective_resolution(), 0);
    }

    #[test]
    fn terrain_layer_and_component_round_trip() {
        let layer = obj(vec![
            ("m_Name", Val::Str("Grass".into())),
            ("m_DiffuseTexture", pptr(50)),
            ("m_NormalMapTexture", pptr(51)),
            ("m_MaskMapTexture", pptr(52)),
            ("m_TileSize", Vec2::new(10.0, 10.0).to_val()),
            ("m_TileOffset", Vec2::new(0.5, 0.25).to_val()),
            ("m_Smoothness", Val::F32(0.3)),
            ("m_Metallic", Val::F32(0.1)),
            ("m_NormalScale", Val::F32(0.8)),
        ]);
        let parsed = TerrainLayer::from_val(&layer).expect("parse layer");
        assert_eq!(parsed.diffuse_texture.map(|p| p.path_id), Some(50));
        assert_eq!(parsed.normal_scale, Some(0.8));
        assert!(layer.identical(&parsed.to_val()));
        assert_eq!(TerrainLayer::CLASS_ID, 1953259897);

        let terrain = obj(vec![
            ("m_GameObject", pptr(1)),
            ("m_Enabled", Val::Bool(true)),
            ("m_TerrainData", pptr(2)),
            ("m_TreeDistance", Val::F32(2000.0)),
            ("m_TreeBillboardDistance", Val::F32(50.0)),
            ("m_DetailObjectDistance", Val::F32(80.0)),
            ("m_SplatMapDistance", Val::F32(1000.0)),
            ("m_ShadowCastingMode", i(shadow_casting_mode::TWO_SIDED)),
            ("m_DrawHeightmap", Val::Bool(true)),
            ("m_DrawTreesAndFoliage", Val::Bool(false)),
            ("m_LightmapIndex", i(3)),
            (
                "m_LightmapScaleOffset",
                Vec4::new(0.5, 0.5, 0.0, 0.5).to_val(),
            ),
        ]);
        let parsed = Terrain::from_val(&terrain).expect("parse terrain");
        assert_eq!(parsed.terrain_data.map(|p| p.path_id), Some(2));
        assert!(!parsed.draw_trees_and_foliage);
        assert!(parsed.casts_shadow());
        assert_eq!(parsed.lightmap_index(), Some(3));
        assert!(terrain.identical(&parsed.to_val()));

        // Minimal terrain: defaults are Unity's (drawn, shadows on, no page).
        let minimal = Terrain::from_val(&obj(vec![("m_GameObject", pptr(1))])).unwrap();
        assert!(minimal.enabled && minimal.draw_heightmap && minimal.draw_trees_and_foliage);
        assert!(minimal.casts_shadow());
        assert_eq!(minimal.lightmap_index(), None);
    }
}
