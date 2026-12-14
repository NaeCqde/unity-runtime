//! Per-feature compute-backend selection from launch flags.
//!
//! A game (or this viewer) can expose `--backend <feature>=<chip>` launch
//! flags so the end user chooses which chip runs each feature:
//!
//! ```text
//! unity-render scene.vrca --backend hidden-mesh=gpu --backend skinning=cpu
//! unity-render scene.vrca --backend texture-sr=npu
//! unity-render scene.vrca --backend skinning=gpu@70+npu@30
//! ```
//!
//! A chip may carry a share weight (`gpu@70+npu@30`): matrix-shaped
//! work (bone palettes, texture super-resolution) then divides its
//! rows between chips in that proportion. `tensor` names a discrete
//! GPU's tensor cores; without a host tensor provider the share runs
//! the tiled compute kernel on that GPU (see `unity_scene::matmul`),
//! and the fallback is reported, never silent.
//!
//! A `gpu` chip may name a device after a colon: `gpu:igpu` runs the
//! feature on integrated graphics (background compute while the
//! discrete GPU renders), `gpu:dgpu` pins it to the discrete GPU,
//! and `gpu:<index>` or `gpu:name:<substring>` pick one enumerated
//! adapter. `gpu:dual` is a ratio preset, not a separate mechanism:
//! it is shorthand for `gpu:dgpu@74+gpu:igpu@26` and expands into
//! those plain shares at parse time (scaled by any weight on the
//! preset, so `gpu:dual@50+cpu@50` means
//! `gpu:dgpu@37+gpu:igpu@13+cpu@50`). The primary rendering device
//! is chosen separately with `--gpu-device`.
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
    /// Discrete-GPU tensor cores (matrix units).
    Tensor,
}

impl Backend {
    pub fn from_name(name: &str) -> Option<Self> {
        match name.trim().to_ascii_lowercase().as_str() {
            "auto" => Some(Self::Auto),
            "cpu" => Some(Self::Cpu),
            "gpu" => Some(Self::Gpu),
            "npu" => Some(Self::Npu),
            "tensor" | "tensorcore" | "tensor-core" => Some(Self::Tensor),
            _ => None,
        }
    }

    pub fn as_str(&self) -> &'static str {
        match self {
            Self::Auto => "auto",
            Self::Cpu => "cpu",
            Self::Gpu => "gpu",
            Self::Npu => "npu",
            Self::Tensor => "tensor",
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
    /// Matrix-shaped features (skinning palettes, texture-sr) execute on
    /// every chip through `unity_scene::matmul`; NPU/Tensor shares without
    /// a linked device provider run the tiled kernel and report it.
    pub fn available(&self) -> &'static [Backend] {
        match self {
            // The GPU compute path is compiled in with this crate's
            // `hidden-mesh-close` feature; `backend-cpu`/`backend-gpu`
            // then select which determination engines exist at all
            // (neither feature = both). NPU ray casting is not viable
            // and always falls back.
            #[cfg(all(
                feature = "hidden-mesh-close",
                feature = "backend-cpu",
                feature = "backend-gpu"
            ))]
            Self::HiddenMesh => &[Backend::Cpu, Backend::Gpu],
            #[cfg(all(feature = "hidden-mesh-close", not(feature = "backend-cpu")))]
            Self::HiddenMesh => &[Backend::Gpu],
            #[cfg(any(not(feature = "hidden-mesh-close"), not(feature = "backend-gpu")))]
            Self::HiddenMesh => &[Backend::Cpu],
            Self::TextureSr => &[Backend::Cpu, Backend::Gpu, Backend::Npu, Backend::Tensor],
            Self::Skinning => &[Backend::Cpu, Backend::Gpu, Backend::Npu, Backend::Tensor],
        }
    }

    /// What `auto` picks when nothing better is available.
    fn auto_default(&self) -> Backend {
        match self {
            // With the GPU path compiled in, `auto` stays `auto` and the
            // backend itself picks by problem size.
            #[cfg(all(feature = "hidden-mesh-close", feature = "backend-gpu"))]
            Self::HiddenMesh => Backend::Auto,
            #[cfg(any(not(feature = "hidden-mesh-close"), not(feature = "backend-gpu")))]
            Self::HiddenMesh => Backend::Cpu,
            Self::TextureSr => Backend::Auto,
            Self::Skinning => Backend::Gpu,
        }
    }
}

/// The end user's per-feature backend choices, from `--backend` flags.
#[derive(Debug, Clone, PartialEq, Default)]
pub struct BackendConfig {
    pub hidden_mesh: Backend,
    pub texture_sr: Backend,
    pub skinning: Backend,
    /// Primary rendering device (`--gpu-device`); `auto` is the
    /// discrete GPU when present.
    pub gpu_device: unity_render_gpu::GpuDeviceSelector,
    /// Per-feature primary GPU device from
    /// `--backend <feature>=gpu:<device>` (the largest gpu share's
    /// device; `gpu:dual` therefore reports the discrete GPU).
    pub hidden_mesh_device: Option<unity_render_gpu::GpuDeviceSelector>,
    pub texture_sr_device: Option<unity_render_gpu::GpuDeviceSelector>,
    pub skinning_device: Option<unity_render_gpu::GpuDeviceSelector>,
    /// Per-feature weighted GPU device shares, in flag order. The
    /// `gpu:dual` preset lands here already expanded:
    /// `[(Discrete, 0.74), (Integrated, 0.26)]` for a lone
    /// `gpu:dual`, exactly as if `gpu:dgpu@74+gpu:igpu@26` (scaled)
    /// had been written. Empty when no gpu share named a device.
    pub hidden_mesh_device_shares: Vec<(unity_render_gpu::GpuDeviceSelector, f32)>,
    pub texture_sr_device_shares: Vec<(unity_render_gpu::GpuDeviceSelector, f32)>,
    pub skinning_device_shares: Vec<(unity_render_gpu::GpuDeviceSelector, f32)>,
    /// Per-feature chip shares (`gpu@70+npu@30`); `None` = the single
    /// chip in the fields above carries all the work.
    pub hidden_mesh_assignment: Option<unity_scene::matmul::Assignment>,
    pub texture_sr_assignment: Option<unity_scene::matmul::Assignment>,
    pub skinning_assignment: Option<unity_scene::matmul::Assignment>,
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

    pub fn device(&self, feature: BackendFeature) -> Option<&unity_render_gpu::GpuDeviceSelector> {
        match feature {
            BackendFeature::HiddenMesh => self.hidden_mesh_device.as_ref(),
            BackendFeature::TextureSr => self.texture_sr_device.as_ref(),
            BackendFeature::Skinning => self.skinning_device.as_ref(),
        }
    }

    pub fn set_device(
        &mut self,
        feature: BackendFeature,
        device: Option<unity_render_gpu::GpuDeviceSelector>,
    ) {
        match feature {
            BackendFeature::HiddenMesh => self.hidden_mesh_device = device,
            BackendFeature::TextureSr => self.texture_sr_device = device,
            BackendFeature::Skinning => self.skinning_device = device,
        }
    }

    /// Weighted GPU device shares for a feature (dual preset already
    /// expanded; see the `*_device_shares` fields).
    pub fn device_shares(
        &self,
        feature: BackendFeature,
    ) -> &[(unity_render_gpu::GpuDeviceSelector, f32)] {
        match feature {
            BackendFeature::HiddenMesh => &self.hidden_mesh_device_shares,
            BackendFeature::TextureSr => &self.texture_sr_device_shares,
            BackendFeature::Skinning => &self.skinning_device_shares,
        }
    }

    fn set_device_shares(
        &mut self,
        feature: BackendFeature,
        shares: Vec<(unity_render_gpu::GpuDeviceSelector, f32)>,
    ) {
        match feature {
            BackendFeature::HiddenMesh => self.hidden_mesh_device_shares = shares,
            BackendFeature::TextureSr => self.texture_sr_device_shares = shares,
            BackendFeature::Skinning => self.skinning_device_shares = shares,
        }
    }

    /// The chip-share assignment for a feature: the explicit shares if
    /// given, else all work on the single chosen chip (`auto` = cpu
    /// here; feature defaults resolve separately).
    pub fn assignment(&self, feature: BackendFeature) -> unity_scene::matmul::Assignment {
        use unity_scene::matmul::{Assignment, Chip};
        let explicit = match feature {
            BackendFeature::HiddenMesh => &self.hidden_mesh_assignment,
            BackendFeature::TextureSr => &self.texture_sr_assignment,
            BackendFeature::Skinning => &self.skinning_assignment,
        };
        if let Some(a) = explicit {
            return a.clone();
        }
        Assignment::single(match self.get(feature) {
            Backend::Gpu => Chip::Gpu,
            Backend::Npu => Chip::Npu,
            Backend::Tensor => Chip::Tensor,
            Backend::Auto | Backend::Cpu => Chip::Cpu,
        })
    }

    fn set_assignment(
        &mut self,
        feature: BackendFeature,
        assignment: Option<unity_scene::matmul::Assignment>,
    ) {
        match feature {
            BackendFeature::HiddenMesh => self.hidden_mesh_assignment = assignment,
            BackendFeature::TextureSr => self.texture_sr_assignment = assignment,
            BackendFeature::Skinning => self.skinning_assignment = assignment,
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
            // Shares: `gpu@70+npu@30`, each optionally `gpu:<device>@70`.
            // `gpu:dual` is the dgpu@74+igpu@26 ratio preset and is
            // expanded into those plain shares here, so everything
            // downstream (primary chip, device shares, assignment)
            // only ever sees explicit proportions.
            let mut primary: Option<(Backend, Option<String>, f32)> = None;
            let mut device_shares: Vec<(unity_render_gpu::GpuDeviceSelector, f32)> = Vec::new();
            let mut expanded_shares: Vec<String> = Vec::new();
            let mut expanded_dual = false;
            for share in backend_name.split('+') {
                let (chip_device, weight) = match share.split_once('@') {
                    Some((cd, w)) => (
                        cd,
                        w.parse::<f32>()
                            .map_err(|_| format!("bad --backend {value:?}: weight {w:?}"))?,
                    ),
                    None => (share, 1.0),
                };
                if !weight.is_finite() || weight <= 0.0 {
                    return Err(format!("bad --backend {value:?}: weights must be positive"));
                }
                let (chip_name, device) = match chip_device.split_once(':') {
                    Some((chip, device)) => (chip, Some(device.to_string())),
                    None => (chip_device, None),
                };
                let backend = Backend::from_name(chip_name).ok_or_else(|| {
                    format!(
                        "unknown --backend chip {backend_name:?} for {}: use auto, cpu, gpu, npu or tensor, \
                         optionally gpu:igpu, gpu:dgpu or gpu:dual (the dgpu@74+igpu@26 \
                         ratio preset), with shares like gpu@70+npu@30",
                        feature.as_str()
                    )
                })?;
                if device.is_some() && backend != Backend::Gpu {
                    return Err(format!(
                        "bad --backend {value:?}: a device after ':' only applies to gpu, \
                         e.g. --backend {}=gpu:igpu",
                        feature.as_str()
                    ));
                }
                // Expand the dual ratio preset into plain shares.
                let sub_shares: Vec<(Option<String>, f32)> = if backend == Backend::Gpu
                    && matches!(
                        device
                            .as_deref()
                            .map(|d| d.trim().to_ascii_lowercase())
                            .as_deref(),
                        Some("dual" | "both" | "all")
                    ) {
                    expanded_dual = true;
                    let total = unity_scene::matmul::DUAL_PRESET_DGPU_WEIGHT
                        + unity_scene::matmul::DUAL_PRESET_IGPU_WEIGHT;
                    vec![
                        (
                            Some("dgpu".to_string()),
                            weight * unity_scene::matmul::DUAL_PRESET_DGPU_WEIGHT / total,
                        ),
                        (
                            Some("igpu".to_string()),
                            weight * unity_scene::matmul::DUAL_PRESET_IGPU_WEIGHT / total,
                        ),
                    ]
                } else {
                    vec![(device, weight)]
                };
                for (device, weight) in sub_shares {
                    expanded_shares.push(match &device {
                        Some(d) => format!("{chip_name}:{d}@{weight}"),
                        None => format!("{chip_name}@{weight}"),
                    });
                    if backend == Backend::Gpu {
                        if let Some(d) = &device {
                            device_shares
                                .push((unity_render_gpu::GpuDeviceSelector::parse(d), weight));
                        }
                    }
                    if primary
                        .as_ref()
                        .map(|(_, _, w)| weight > *w)
                        .unwrap_or(true)
                    {
                        primary = Some((backend, device, weight));
                    }
                }
            }
            let (backend, _, _) = primary.expect("at least one share");
            config.set(feature, backend);
            // Primary device: the largest gpu device share's device
            // (the discrete GPU for the dual preset).
            config.set_device(
                feature,
                device_shares
                    .iter()
                    .max_by(|a, b| a.1.total_cmp(&b.1))
                    .map(|(selector, _)| selector.clone()),
            );
            config.set_device_shares(feature, device_shares);
            // Keep explicit shares only when they say more than the
            // single primary chip (a lone `gpu@100` is just `gpu`).
            // An expanded dual preset always counts: it is two shares.
            let assignment =
                if backend_name.contains('+') || backend_name.contains('@') || expanded_dual {
                    Some(
                        unity_scene::matmul::Assignment::parse(&expanded_shares.join("+"))
                            .map_err(|e| format!("bad --backend {value:?}: {e}"))?,
                    )
                } else {
                    None
                };
            config.set_assignment(feature, assignment);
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
            // NPU/Tensor matrix shares execute, but with no device
            // provider linked they run the tiled kernel (reported by
            // the matmul outcome); say so up front too.
            let warning = match requested {
                Backend::Npu if !unity_scene::matmul::Chip::Npu.provider_may_be_linked() => {
                    Some(format!(
                        "--backend {}=npu: no NPU provider linked in this build; \
                         matrix shares run the tiled kernel",
                        feature.as_str()
                    ))
                }
                Backend::Tensor if !unity_scene::matmul::Chip::Tensor.provider_may_be_linked() => {
                    Some(format!(
                        "--backend {}=tensor: no tensor-core provider linked in this build; \
                         matrix shares run the tiled compute kernel on the discrete GPU",
                        feature.as_str()
                    ))
                }
                _ => None,
            };
            return ResolvedBackend {
                feature,
                requested,
                used: requested,
                warning,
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

/// Hidden-mesh closing as an [`unity_scene::matmul::AssignedWork`]:
/// a CPU/GPU-only job sharing the same assignment/outcome interface
/// as the matrix jobs. Capability declaration says cpu/gpu only, so
/// npu/tensor shares fall back to CPU and report it. The share body
/// itself is the conventional ray determination, unchanged.
#[cfg(feature = "hidden-mesh-close")]
pub struct HiddenMeshWork<'a> {
    pub config: &'a BackendConfig,
    /// Ranges actually handed to each chip, in execution order.
    pub executed: Vec<(unity_scene::matmul::Chip, std::ops::Range<usize>)>,
}

#[cfg(feature = "hidden-mesh-close")]
impl unity_scene::matmul::AssignedWork for HiddenMeshWork<'_> {
    fn name(&self) -> &'static str {
        "hidden-mesh"
    }
    fn available_chips(&self) -> &'static [unity_scene::matmul::Chip] {
        use unity_scene::matmul::Chip;
        &[Chip::Cpu, Chip::Gpu]
    }
    fn run_share(
        &mut self,
        chip: unity_scene::matmul::Chip,
        rows: std::ops::Range<usize>,
    ) -> unity_scene::matmul::Chip {
        self.executed.push((chip, rows));
        chip
    }
}

/// GPU devices hidden-mesh work is assigned to: empty means the
/// dual ratio preset (`gpu:dgpu@74+gpu:igpu@26`). A `gpu:dual` flag
/// lands here already expanded to `[Discrete, Integrated]`.
#[cfg(feature = "hidden-mesh-close")]
pub fn hidden_mesh_devices(config: &BackendConfig) -> Vec<unity_render_gpu::GpuDeviceSelector> {
    if !config.hidden_mesh_device_shares.is_empty() {
        return config
            .hidden_mesh_device_shares
            .iter()
            .map(|(selector, _)| selector.clone())
            .collect();
    }
    match &config.hidden_mesh_device {
        Some(device) => vec![device.clone()],
        None => Vec::new(),
    }
}

/// Weighted GPU device shares for hidden-mesh work, for
/// `close_hidden_mesh_with_weighted_devices`. Empty means the dual
/// ratio preset; a `gpu:dual` flag is already expanded to
/// `[(Discrete, 0.74), (Integrated, 0.26)]`.
#[cfg(feature = "hidden-mesh-close")]
pub fn hidden_mesh_device_shares(
    config: &BackendConfig,
) -> Vec<(unity_render_gpu::GpuDeviceSelector, f64)> {
    if !config.hidden_mesh_device_shares.is_empty() {
        return config
            .hidden_mesh_device_shares
            .iter()
            .map(|(selector, weight)| (selector.clone(), *weight as f64))
            .collect();
    }
    match &config.hidden_mesh_device {
        // A manually-set Dual selector is the same preset.
        Some(unity_render_gpu::GpuDeviceSelector::Dual) => {
            unity_render_gpu::GpuDeviceSelector::dual_preset_shares()
                .into_iter()
                .collect()
        }
        Some(device) => vec![(device.clone(), 100.0)],
        None => Vec::new(),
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
        Backend::Npu | Backend::Tensor => unity_render_gpu::HiddenMeshBackend::Npu,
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
        // texture-sr and skinning are matrix work: npu shares execute
        // (tiled-kernel fallback reported), they do not fall back.
        let texture = config.resolve(BackendFeature::TextureSr);
        assert_eq!(texture.used, Backend::Npu);
        let skinning = config.resolve(BackendFeature::Skinning);
        assert_eq!(skinning.used, Backend::Npu);
        assert!(!config.warnings().is_empty());
    }

    #[test]
    fn chip_shares_parse_and_primary_wins() {
        let config = parse(&["skinning=gpu@70+npu@30", "texture-sr=tensor@50+cpu@50"]).unwrap();
        assert_eq!(config.skinning, Backend::Gpu);
        let a = config.assignment(BackendFeature::Skinning);
        assert_eq!(a.split_ranges(100)[0].1, 0..70);
        assert_eq!(a.split_ranges(100)[1].1, 70..100);
        assert_eq!(config.texture_sr, Backend::Tensor);
        assert!(parse(&["skinning=gpu@0"]).is_err());
        assert!(parse(&["skinning=gpu@x"]).is_err());
        // A later plain flag clears earlier shares.
        let config = parse(&["skinning=gpu@70+npu@30", "skinning=cpu"]).unwrap();
        assert_eq!(config.skinning_assignment, None);
    }

    #[test]
    fn gpu_device_suffix_parses_per_feature() {
        use unity_render_gpu::GpuDeviceSelector;
        let config = parse(&[
            "hidden-mesh=gpu:igpu",
            "skinning=gpu:dual",
            "texture-sr=gpu:name:5080",
        ])
        .unwrap();
        assert_eq!(config.hidden_mesh, Backend::Gpu);
        assert_eq!(
            config.hidden_mesh_device,
            Some(GpuDeviceSelector::Integrated)
        );
        // `gpu:dual` is the dgpu@74+igpu@26 ratio preset: it expands
        // at parse time, so the primary device is the discrete GPU
        // and the shares carry the preset proportions.
        assert_eq!(config.skinning_device, Some(GpuDeviceSelector::Discrete));
        assert_eq!(
            config.skinning_device_shares,
            vec![
                (GpuDeviceSelector::Discrete, 0.74),
                (GpuDeviceSelector::Integrated, 0.26)
            ]
        );
        let a = config.assignment(BackendFeature::Skinning);
        assert_eq!(a.split_ranges(100)[0].1, 0..74);
        assert_eq!(a.split_ranges(100)[1].1, 74..100);
        // The preset scales with its own weight and composes with
        // other chips exactly like the explicit form.
        let preset = parse(&["skinning=gpu:dual@50+cpu@50"]).unwrap();
        assert_eq!(
            preset.skinning_device_shares,
            vec![
                (GpuDeviceSelector::Discrete, 37.0),
                (GpuDeviceSelector::Integrated, 13.0)
            ]
        );
        let explicit = parse(&["skinning=gpu:dgpu@37+gpu:igpu@13+cpu@50"]).unwrap();
        assert_eq!(
            preset.assignment(BackendFeature::Skinning),
            explicit.assignment(BackendFeature::Skinning)
        );
        assert_eq!(
            preset.skinning_device_shares,
            explicit.skinning_device_shares
        );
        // Preset constants agree across crates.
        assert_eq!(
            unity_scene::matmul::DUAL_PRESET_DGPU_WEIGHT as f64,
            unity_render_gpu::DUAL_PRESET_DGPU_WEIGHT
        );
        assert_eq!(
            unity_scene::matmul::DUAL_PRESET_IGPU_WEIGHT as f64,
            unity_render_gpu::DUAL_PRESET_IGPU_WEIGHT
        );
        assert_eq!(
            config.texture_sr_device,
            Some(GpuDeviceSelector::Name("5080".to_string()))
        );
        // Plain gpu clears a previous device assignment.
        let config = parse(&["hidden-mesh=gpu:igpu", "hidden-mesh=gpu"]).unwrap();
        assert_eq!(config.hidden_mesh_device, None);
        // A device suffix on a non-GPU chip is a clear error.
        assert!(parse(&["skinning=cpu:igpu"]).is_err());
    }

    #[test]
    fn available_requests_run_as_asked() {
        let config = parse(&["hidden-mesh=cpu", "skinning=cpu"]).unwrap();
        assert_eq!(
            config.resolve(BackendFeature::HiddenMesh).used,
            Backend::Cpu
        );
        assert_eq!(config.resolve(BackendFeature::Skinning).used, Backend::Cpu);
        assert!(config.warnings().is_empty());
    }
}
