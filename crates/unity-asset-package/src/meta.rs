//! `.meta` files: the importer block Unity writes next to every asset.
//!
//! Key order and spelling follow the metas of a real extracted package: every block ends in
//! `userData: `, `assetBundleName: `, `assetBundleVariant: ` (note the trailing space), and
//! `NativeFormatImporter` carries the `mainObjectFileID` of the asset's main object.

use crate::guid::Guid;
use std::fmt::Write;

/// The importer family named by a meta's top-level `...Importer:` key.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Importer {
    /// `PrefabImporter` (`.prefab`).
    Prefab,
    /// `TextureImporter` (`.png`, ...).
    Texture,
    /// `NativeFormatImporter` (`.asset`, `.mat`, `.anim`, `.controller`, ...).
    NativeFormat,
    /// `MonoImporter` (`.cs`).
    Mono,
    /// `DefaultImporter` (folders and unknown files).
    Default,
    /// `ModelImporter` (`.fbx`).
    Model,
    /// Any other `<Name>Importer`.
    Other(String),
}

/// Settings of a generated `TextureImporter` block.
#[derive(Clone, Debug, PartialEq)]
pub struct TextureImport {
    /// `sRGBTexture`.
    pub srgb: bool,
    /// `enableMipMap`.
    pub mip_maps: bool,
    /// `isReadable`.
    pub readable: bool,
    /// `textureSettings.filterMode` (0 point, 1 bilinear, 2 trilinear).
    pub filter_mode: i32,
    /// `textureSettings.aniso`.
    pub aniso: i32,
    /// `textureSettings.mipBias`.
    pub mip_bias: f32,
    /// `wrapU`, `wrapV`, `wrapW`.
    pub wrap: [i32; 3],
    /// `maxTextureSize` (also written to the default platform entry).
    pub max_size: u32,
}

impl Default for TextureImport {
    fn default() -> Self {
        TextureImport {
            srgb: true,
            mip_maps: true,
            readable: false,
            filter_mode: 1,
            aniso: 1,
            mip_bias: 0.0,
            wrap: [0, 0, 0],
            max_size: 2048,
        }
    }
}

/// The text of one `asset.meta`.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Meta {
    text: String,
}

const TAIL: &str = "  userData: \n  assetBundleName: \n  assetBundleVariant: \n";

fn head(guid: &Guid) -> String {
    format!("fileFormatVersion: 2\nguid: {guid}\n")
}

impl Meta {
    /// Wrap existing meta text unchanged (used when reading packages).
    pub fn from_text(text: impl Into<String>) -> Meta {
        Meta { text: text.into() }
    }

    /// `PrefabImporter`.
    pub fn prefab(guid: &Guid) -> Meta {
        let t = format!(
            "{}PrefabImporter:\n  externalObjects: {{}}\n{TAIL}",
            head(guid)
        );
        Meta { text: t }
    }

    /// `NativeFormatImporter` with the file id of the asset's main object
    /// (class id × 100000 for the usual main objects, `11400000` for a ScriptableObject).
    pub fn native(guid: &Guid, main_object_file_id: i64) -> Meta {
        let t = format!(
            "{}NativeFormatImporter:\n  externalObjects: {{}}\n  mainObjectFileID: {main_object_file_id}\n{TAIL}",
            head(guid)
        );
        Meta { text: t }
    }

    /// `MonoImporter` for a script.
    pub fn mono(guid: &Guid) -> Meta {
        let t = format!(
            "{}MonoImporter:\n  externalObjects: {{}}\n  serializedVersion: 2\n  defaultReferences: []\n  executionOrder: 0\n  icon: {{instanceID: 0}}\n{TAIL}",
            head(guid)
        );
        Meta { text: t }
    }

    /// `DefaultImporter` with `folderAsset: yes`.
    pub fn folder(guid: &Guid) -> Meta {
        let t = format!(
            "{}folderAsset: yes\nDefaultImporter:\n  externalObjects: {{}}\n{TAIL}",
            head(guid)
        );
        Meta { text: t }
    }

    /// `TextureImporter`, uncompressed, with alpha treated as transparency.
    pub fn texture(guid: &Guid, s: &TextureImport) -> Meta {
        let b = |v: bool| i32::from(v);
        let mut t = head(guid);
        // Writing to a String cannot fail.
        let _ = write!(
            t,
            "TextureImporter:\n  internalIDToNameTable: []\n  externalObjects: {{}}\n  serializedVersion: 12\n  mipmaps:\n    mipMapMode: 0\n    enableMipMap: {mip}\n    sRGBTexture: {srgb}\n    linearTexture: 0\n    fadeOut: 0\n    borderMipMap: 0\n    mipMapsPreserveCoverage: 0\n    alphaTestReferenceValue: 0.5\n    mipMapFadeDistanceStart: 1\n    mipMapFadeDistanceEnd: 3\n  bumpmap:\n    convertToNormalMap: 0\n    externalNormalMap: 0\n    heightScale: 0.25\n    normalMapFilter: 0\n    flipGreenChannel: 0\n  isReadable: {read}\n  streamingMipmaps: 0\n  streamingMipmapsPriority: 0\n  vTOnly: 0\n  ignoreMipmapLimit: 0\n  grayScaleToAlpha: 0\n  generateCubemap: 6\n  cubemapConvolution: 0\n  seamlessCubemap: 0\n  textureFormat: 1\n  maxTextureSize: {max}\n  textureSettings:\n    serializedVersion: 2\n    filterMode: {filter}\n    aniso: {aniso}\n    mipBias: {bias}\n    wrapU: {u}\n    wrapV: {v}\n    wrapW: {w}\n  nPOTScale: 1\n  lightmap: 0\n  compressionQuality: 50\n  spriteMode: 0\n  spriteExtrude: 1\n  spriteMeshType: 1\n  alignment: 0\n  spritePivot: {{x: 0.5, y: 0.5}}\n  spritePixelsToUnits: 100\n  spriteBorder: {{x: 0, y: 0, z: 0, w: 0}}\n  spriteGenerateFallbackPhysicsShape: 1\n  alphaUsage: 1\n  alphaIsTransparency: 1\n  spriteTessellationDetail: -1\n  textureType: 0\n  textureShape: 1\n  singleChannelComponent: 0\n  flipbookRows: 1\n  flipbookColumns: 1\n  maxTextureSizeSet: 0\n  compressionQualitySet: 0\n  textureFormatSet: 0\n  ignorePngGamma: 0\n  applyGammaDecoding: 0\n  swizzle: 50462976\n  cookieLightType: 0\n  platformSettings:\n  - serializedVersion: 3\n    buildTarget: DefaultTexturePlatform\n    maxTextureSize: {max}\n    resizeAlgorithm: 0\n    textureFormat: -1\n    textureCompression: 0\n    compressionQuality: 50\n    crunchedCompression: 0\n    allowsAlphaSplitting: 0\n    overridden: 0\n    ignorePlatformSupport: 0\n    androidETC2FallbackOverride: 0\n    forceMaximumCompressionQuality_BC6H_BC7: 0\n  spriteSheet:\n    serializedVersion: 2\n    sprites: []\n    outline: []\n    physicsShape: []\n    bones: []\n    spriteID: \n    internalID: 0\n    vertices: []\n    indices: \n    edges: []\n    weights: []\n    secondaryTextures: []\n    nameFileIdTable: {{}}\n  mipmapLimitGroupName: \n  pSDRemoveMatte: 0\n{TAIL}",
            mip = b(s.mip_maps),
            srgb = b(s.srgb),
            read = b(s.readable),
            max = s.max_size,
            filter = s.filter_mode,
            aniso = s.aniso,
            bias = s.mip_bias,
            u = s.wrap[0],
            v = s.wrap[1],
            w = s.wrap[2],
        );
        Meta { text: t }
    }

    /// The meta Unity would write for a file with extension `ext` (without the dot):
    /// `prefab` → prefab, `png` → texture (defaults), `cs` → mono, an empty extension →
    /// folder, everything else native format with `main_object_file_id`
    /// (falling back to the class-based default for `mat`, `anim`, `mesh`, `controller`,
    /// `mask` and `11400000` for `asset`).
    pub fn for_extension(guid: &Guid, ext: &str, main_object_file_id: Option<i64>) -> Meta {
        match ext {
            "prefab" => Meta::prefab(guid),
            "png" => Meta::texture(guid, &TextureImport::default()),
            "cs" => Meta::mono(guid),
            "" => Meta::folder(guid),
            other => {
                let id = main_object_file_id.unwrap_or(match other {
                    "mat" => 2_100_000,
                    "anim" => 7_400_000,
                    "mesh" => 4_300_000,
                    "controller" => 9_100_000,
                    "mask" => 31_900_000,
                    _ => 11_400_000,
                });
                Meta::native(guid, id)
            }
        }
    }

    /// The meta text.
    pub fn text(&self) -> &str {
        &self.text
    }

    /// The top-level `guid:` value, if it is a valid GUID.
    pub fn guid(&self) -> Option<Guid> {
        self.text
            .lines()
            .find_map(|l| l.strip_prefix("guid:"))
            .and_then(|v| Guid::parse(v.trim()).ok())
    }

    /// `fileFormatVersion`.
    pub fn file_format_version(&self) -> Option<u32> {
        self.text
            .lines()
            .find_map(|l| l.strip_prefix("fileFormatVersion:"))
            .and_then(|v| v.trim().parse().ok())
    }

    /// The first top-level `<Name>Importer:` key.
    pub fn importer_name(&self) -> Option<&str> {
        self.text.lines().find_map(|l| {
            let k = l.strip_suffix(':')?;
            (k.ends_with("Importer") && !k.starts_with(' ') && !k.contains(' ')).then_some(k)
        })
    }

    /// The importer family.
    pub fn importer(&self) -> Option<Importer> {
        Some(match self.importer_name()? {
            "PrefabImporter" => Importer::Prefab,
            "TextureImporter" => Importer::Texture,
            "NativeFormatImporter" => Importer::NativeFormat,
            "MonoImporter" => Importer::Mono,
            "DefaultImporter" => Importer::Default,
            "ModelImporter" => Importer::Model,
            other => Importer::Other(other.to_owned()),
        })
    }

    /// `mainObjectFileID` of a native-format meta.
    pub fn main_object_file_id(&self) -> Option<i64> {
        self.text
            .lines()
            .find_map(|l| l.trim_start().strip_prefix("mainObjectFileID:"))
            .and_then(|v| v.trim().parse().ok())
    }

    /// Whether this is a folder meta (`folderAsset: yes`).
    pub fn is_folder(&self) -> bool {
        self.text.lines().any(|l| l == "folderAsset: yes")
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn g() -> Guid {
        Guid::parse("0123456789abcdef0123456789abcdef").unwrap()
    }

    #[test]
    fn prefab_and_native_match_the_fixture_shape() {
        assert_eq!(
            Meta::prefab(&g()).text(),
            "fileFormatVersion: 2\nguid: 0123456789abcdef0123456789abcdef\nPrefabImporter:\n  externalObjects: {}\n  userData: \n  assetBundleName: \n  assetBundleVariant: \n"
        );
        let m = Meta::native(&g(), 7_400_000);
        assert!(m.text().contains("NativeFormatImporter:\n  externalObjects: {}\n  mainObjectFileID: 7400000\n  userData: \n"));
        assert_eq!(m.main_object_file_id(), Some(7_400_000));
    }

    #[test]
    fn folder_and_dispatch() {
        let f = Meta::for_extension(&g(), "", None);
        assert!(f.is_folder());
        assert_eq!(f.importer(), Some(Importer::Default));
        assert_eq!(
            Meta::for_extension(&g(), "mat", None).main_object_file_id(),
            Some(2_100_000)
        );
        assert_eq!(
            Meta::for_extension(&g(), "asset", None).main_object_file_id(),
            Some(11_400_000)
        );
        assert_eq!(
            Meta::for_extension(&g(), "cs", None).importer(),
            Some(Importer::Mono)
        );
        assert_eq!(
            Meta::for_extension(&g(), "png", None).importer(),
            Some(Importer::Texture)
        );
    }

    #[test]
    fn texture_meta_reads_back() {
        let m = Meta::texture(&g(), &TextureImport::default());
        assert_eq!(m.guid(), Some(g()));
        assert_eq!(m.file_format_version(), Some(2));
        assert!(m.text().contains("alphaIsTransparency: 1"));
        assert!(m.text().contains("textureCompression: 0"));
        assert!(m.text().ends_with("assetBundleVariant: \n"));
    }
}
