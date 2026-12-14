//! Per-feature compute-backend selection from launch flags.
//!
//! A game (or this viewer) can expose `--backend <feature>=<chip>` launch
//! flags so the end user chooses which chip runs each feature:
//!
//! ```text
//! unity-render scene.vrca --backend hidden-mesh=gpu --backend skinning=cpu
//! unity-render scene.vrca --backend texture-sr=npu
//! ```
//!
//! Every feature defaults to [`Backend::Auto`]. A requested backend that
//! this build or machine cannot run never crashes the program: it falls
//! back (see [`BackendConfig::resolve`]) and the caller prints the warning.

/// Which chip a feature should run on.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum Backend {
    /// Let the feature decide (problem size, availability, quality tier).
    #[default]
    Auto,
    Cpu,
    Gpu,
    Npu,
}

impl Backend {
    pub fn from_name(name: &str) -> Option<Self> {
        match name.trim().to_ascii_lowercase().as_str() {
            "auto" => Some(Self::Auto),
            "cpu" => Some(Self::Cpu),
            "gpu" => Some(Self::Gpu),
            "npu" => Some(Self::Npu),
            _ => None,
        }
    }

    pub fn as_str(&self) -> &'static str {
        match self {
            Self::Auto => "auto",
            Self::Cpu => "cpu",
            Self::Gpu => "gpu",
            Self::Npu => "npu",
        }
    }
}

/// A feature whose backend the end user can choose at launch.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum BackendFeature {
    /// Hidden-mesh closing (lightweighting ray determination).
    HiddenMesh,
    /// Texture super-resolution / compression at load time.
    TextureSr,
    /// Skinned-vertex evaluation.
    Skinning,
}

impl BackendFeature {
    pub const ALL: [Self; 3] = [Self::HiddenMesh, Self::TextureSr, Self::Skinning];

    pub fn from_name(name: &str) -> Option<Self> {
        match name.trim().to_ascii_lowercase().as_str() {
            "hidden-mesh" | "hidden_mesh" | "hiddenmesh" => Some(Self::HiddenMesh),
            "texture-sr" | "texture_sr" | "texturesr" => Some(Self::TextureSr),
            "skinning" => Some(Self::Skinning),
            _ => None,
        }
    }

    pub fn as_str(&self) -> &'static str {
        match self {
            Self::HiddenMesh => "hidden-mesh",
            Self::TextureSr => "texture-sr",
            Self::Skinning => "skinning",
        }
    }

    /// Backends this feature can actually run on in this build. A request
    /// outside this list falls back with a warning instead of crashing.
    /// `texture-sr` has no execution entry point yet, so every explicit
    /// request falls back until one lands; the flag is accepted now so
    /// launch scripts written today keep working.
    pub fn available(&self) -> &'static [Backend] {
        match self {
            // CPU reference path always exists. The GPU compute path is
            // compiled in with this crate's `hidden-mesh-close` feature;
            // NPU ray casting is not viable and always falls back.
            #[cfg(feature = "hidden-mesh-close")]
            Self::HiddenMesh => &[Backend::Cpu, Backend::Gpu],
            #[cfg(not(feature = "hidden-mesh-close"))]
            Self::HiddenMesh => &[Backend::Cpu],
            Self::TextureSr => &[],
            Self::Skinning => &[Backend::Cpu, Backend::Gpu],
        }
    }

    /// What `auto` picks when nothing better is available.
    fn auto_default(&self) -> Backend {
        match self {
            // With the GPU path compiled in, `auto` stays `auto` and the
            // backend itself picks by problem size.
            #[cfg(feature = "hidden-mesh-close")]
            Self::HiddenMesh => Backend::Auto,
            #[cfg(not(feature = "hidden-mesh-close"))]
            Self::HiddenMesh => Backend::Cpu,
            Self::TextureSr => Backend::Auto,
            Self::Skinning => Backend::Gpu,
        }
    }
}

/// The end user's per-feature backend choices, from `--backend` flags.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub struct BackendConfig {
    pub hidden_mesh: Backend,
    pub texture_sr: Backend,
    pub skinning: Backend,
}

/// The outcome of resolving one feature's requested backend.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ResolvedBackend {
    pub feature: BackendFeature,
    pub requested: Backend,
    /// The backend that will actually run.
    pub used: Backend,
    /// Set when the request fell back, saying why. Print it; never crash.
    pub warning: Option<String>,
}

impl BackendConfig {
    pub fn get(&self, feature: BackendFeature) -> Backend {
        match feature {
            BackendFeature::HiddenMesh => self.hidden_mesh,
            BackendFeature::TextureSr => self.texture_sr,
            BackendFeature::Skinning => self.skinning,
        }
    }

    pub fn set(&mut self, feature: BackendFeature, backend: Backend) {
        match feature {
            BackendFeature::HiddenMesh => self.hidden_mesh = backend,
            BackendFeature::TextureSr => self.texture_sr = backend,
            BackendFeature::Skinning => self.skinning = backend,
        }
    }

    /// Parse repeatable `--backend <feature>=<chip>` values. Later flags
    /// for the same feature win. Unknown features/backends are an error
    /// naming the valid choices.
    pub fn parse_assignments(values: &[String]) -> Result<Self, String> {
        let mut config = Self::default();
        for value in values {
            let (feature_name, backend_name) = value.split_once('=').ok_or_else(|| {
                format!(
                    "bad --backend {value:?}: use <feature>=<chip>, e.g. --backend hidden-mesh=gpu"
                )
            })?;
            let feature = BackendFeature::from_name(feature_name).ok_or_else(|| {
                format!(
                    "unknown --backend feature {feature_name:?}: use {}",
                    BackendFeature::ALL
                        .iter()
                        .map(|f| f.as_str())
                        .collect::<Vec<_>>()
                        .join(", ")
                )
            })?;
            let backend = Backend::from_name(backend_name).ok_or_else(|| {
                format!(
                    "unknown --backend chip {backend_name:?} for {}: use auto, cpu, gpu or npu",
                    feature.as_str()
                )
            })?;
            config.set(feature, backend);
        }
        Ok(config)
    }

    /// Resolve one feature against what this build can run. `auto` picks
    /// the feature default; an unavailable explicit request falls back
    /// to that default with a warning.
    pub fn resolve(&self, feature: BackendFeature) -> ResolvedBackend {
        let requested = self.get(feature);
        let available = feature.available();
        if requested == Backend::Auto {
            return ResolvedBackend {
                feature,
                requested,
                used: feature.auto_default(),
                warning: None,
            };
        }
        if available.contains(&requested) {
            return ResolvedBackend {
                feature,
                requested,
                used: requested,
                warning: None,
            };
        }
        let used = feature.auto_default();
        let warning = if available.is_empty() {
            format!(
                "--backend {}={} has no execution path in this build yet; falling back to {}",
                feature.as_str(),
                requested.as_str(),
                used.as_str()
            )
        } else {
            format!(
                "--backend {}={} is not available in this build (available: {}); falling back to {}",
                feature.as_str(),
                requested.as_str(),
                available
                    .iter()
                    .map(|b| b.as_str())
                    .collect::<Vec<_>>()
                    .join(", "),
                used.as_str()
            )
        };
        ResolvedBackend {
            feature,
            requested,
            used,
            warning: Some(warning),
        }
    }

    /// Warnings for every feature whose explicit request fell back.
    pub fn warnings(&self) -> Vec<String> {
        BackendFeature::ALL
            .iter()
            .filter_map(|f| self.resolve(*f).warning)
            .collect()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn parse(values: &[&str]) -> Result<BackendConfig, String> {
        BackendConfig::parse_assignments(&values.iter().map(|v| v.to_string()).collect::<Vec<_>>())
    }

    #[test]
    fn defaults_are_auto_and_resolve_without_warnings() {
        let config = BackendConfig::default();
        assert_eq!(config.hidden_mesh, Backend::Auto);
        assert!(config.warnings().is_empty());
        assert_eq!(config.resolve(BackendFeature::Skinning).used, Backend::Gpu);
        #[cfg(not(feature = "hidden-mesh-close"))]
        assert_eq!(
            config.resolve(BackendFeature::HiddenMesh).used,
            Backend::Cpu
        );
        #[cfg(feature = "hidden-mesh-close")]
        assert_eq!(
            config.resolve(BackendFeature::HiddenMesh).used,
            Backend::Auto
        );
    }

    #[test]
    fn repeatable_flags_parse_and_later_wins() {
        let config = parse(&[
            "hidden-mesh=gpu",
            "skinning=cpu",
            "texture-sr=npu",
            "hidden-mesh=cpu",
        ])
        .unwrap();
        assert_eq!(config.hidden_mesh, Backend::Cpu);
        assert_eq!(config.skinning, Backend::Cpu);
        assert_eq!(config.texture_sr, Backend::Npu);
    }

    #[test]
    fn unknown_feature_or_chip_is_a_clear_error() {
        assert!(parse(&["physbone=gpu"])
            .unwrap_err()
            .contains("hidden-mesh"));
        assert!(parse(&["skinning=tpu"]).unwrap_err().contains("auto, cpu"));
        assert!(parse(&["skinning"])
            .unwrap_err()
            .contains("<feature>=<chip>"));
    }

    #[test]
    fn unavailable_requests_fall_back_with_a_warning() {
        let config = parse(&["hidden-mesh=npu", "texture-sr=npu", "skinning=npu"]).unwrap();
        let hidden = config.resolve(BackendFeature::HiddenMesh);
        #[cfg(not(feature = "hidden-mesh-close"))]
        assert_eq!(hidden.used, Backend::Cpu);
        #[cfg(feature = "hidden-mesh-close")]
        assert_eq!(hidden.used, Backend::Auto);
        assert!(hidden.warning.unwrap().contains("falling back"));
        let texture = config.resolve(BackendFeature::TextureSr);
        assert_eq!(texture.used, Backend::Auto);
        assert!(texture.warning.is_some());
        let skinning = config.resolve(BackendFeature::Skinning);
        assert_eq!(skinning.used, Backend::Gpu);
        assert_eq!(config.warnings().len(), 3);
    }

    #[test]
    fn available_requests_run_as_asked() {
        let config = parse(&["hidden-mesh=cpu", "skinning=cpu"]).unwrap();
        #[cfg(not(feature = "hidden-mesh-close"))]
        assert_eq!(
            config.resolve(BackendFeature::HiddenMesh).used,
            Backend::Cpu
        );
        #[cfg(feature = "hidden-mesh-close")]
        assert_eq!(
            config.resolve(BackendFeature::HiddenMesh).used,
            Backend::Auto
        );
        assert_eq!(config.resolve(BackendFeature::Skinning).used, Backend::Cpu);
        assert!(config.warnings().is_empty());
    }
}

/// Map the launch-flag choice onto the GPU hidden-mesh backend,
/// for hosts that run the closing pass themselves.
#[cfg(feature = "hidden-mesh-close")]
pub fn hidden_mesh_backend(config: &BackendConfig) -> unity_render_gpu::HiddenMeshBackend {
    match config.hidden_mesh {
        Backend::Auto => unity_render_gpu::HiddenMeshBackend::Auto,
        Backend::Cpu => unity_render_gpu::HiddenMeshBackend::Cpu,
        Backend::Gpu => unity_render_gpu::HiddenMeshBackend::Gpu,
        Backend::Npu => unity_render_gpu::HiddenMeshBackend::Npu,
    }
}
