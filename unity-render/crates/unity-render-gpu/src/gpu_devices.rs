//! GPU adapter enumeration, selection and work splitting.
//!
//! On a machine with both a discrete GPU and integrated graphics (a
//! Windows desktop with an RTX card plus the CPU's iGPU, say), rendering
//! belongs on the discrete GPU while independent background compute can
//! be split across both. This module is the shared vocabulary for that:
//! [`GpuDeviceSelector`] names a device (`auto`, `igpu`, `dgpu`, an
//! enumeration index, a name substring, or `dual`), [`list_gpu_adapters`]
//! enumerates what the machine has, and
//! `dual` is not a separate mechanism: it is the ratio preset
//! `gpu:dgpu@74+gpu:igpu@26` (see [`DUAL_PRESET_DGPU_WEIGHT`]),
//! expanded into plain weighted shares wherever work is assigned.
//! [`split_ranges`] divides independent work items between devices in
//! proportion to their estimated throughput.
//!
//! Everything degrades to the single available device: a selector that
//! matches nothing falls back to `auto` with a warning, and `dual` on a
//! one-GPU machine (an Apple-silicon Mac, say) is just that GPU.

use std::ops::Range;

/// The `dual` ratio preset: discrete-GPU share weight. `gpu:dual`
/// means exactly `gpu:dgpu@74+gpu:igpu@26`; the numbers are the
/// historical estimated-throughput split (discrete 1.0 vs integrated
/// 0.35) rounded to percents. Kept in sync with
/// `unity_scene::matmul::DUAL_PRESET_DGPU_WEIGHT`.
pub const DUAL_PRESET_DGPU_WEIGHT: f64 = 74.0;
/// The `dual` ratio preset: integrated-GPU share weight.
/// See [`DUAL_PRESET_DGPU_WEIGHT`].
pub const DUAL_PRESET_IGPU_WEIGHT: f64 = 26.0;

/// Which GPU a piece of work should run on.
#[derive(Debug, Clone, PartialEq, Eq, Default)]
pub enum GpuDeviceSelector {
    /// The primary device: discrete GPU when present, else integrated.
    #[default]
    Auto,
    /// Integrated graphics (shared memory, low power): background work.
    Integrated,
    /// Discrete GPU (own VRAM): rendering and heavy compute.
    Discrete,
    /// Ratio preset shorthand for `gpu:dgpu@74+gpu:igpu@26`: split
    /// independent work across discrete + integrated concurrently in
    /// that proportion. Expanded into weighted shares at assignment
    /// time (see [`GpuDeviceSelector::dual_preset_shares`]); there is
    /// no separate dual execution path.
    Dual,
    /// Enumeration index from [`list_gpu_adapters`].
    Index(usize),
    /// Case-insensitive substring of the adapter name, e.g. `5080`.
    Name(String),
}

impl GpuDeviceSelector {
    pub fn parse(value: &str) -> Self {
        let v = value.trim();
        if let Some(name) = v.strip_prefix("name:") {
            return Self::Name(name.trim().to_string());
        }
        match v.to_ascii_lowercase().as_str() {
            "" | "auto" => Self::Auto,
            "igpu" | "integrated" | "integrated-gpu" => Self::Integrated,
            "dgpu" | "discrete" | "discrete-gpu" => Self::Discrete,
            "dual" | "both" | "all" => Self::Dual,
            _ => match v.parse::<usize>() {
                Ok(index) => Self::Index(index),
                Err(_) => Self::Name(v.to_string()),
            },
        }
    }

    /// The weighted shares the `dual` preset expands to:
    /// discrete GPU 74, integrated GPU 26.
    pub fn dual_preset_shares() -> [(Self, f64); 2] {
        [
            (Self::Discrete, DUAL_PRESET_DGPU_WEIGHT),
            (Self::Integrated, DUAL_PRESET_IGPU_WEIGHT),
        ]
    }

    /// Expand this selector into weighted device shares: `Dual`
    /// becomes its ratio preset, every other selector is a single
    /// full-weight share.
    pub fn expand_dual(&self) -> Vec<(Self, f64)> {
        match self {
            Self::Dual => Self::dual_preset_shares().into_iter().collect(),
            other => vec![(
                other.clone(),
                DUAL_PRESET_DGPU_WEIGHT + DUAL_PRESET_IGPU_WEIGHT,
            )],
        }
    }

    pub fn as_str(&self) -> String {
        match self {
            Self::Auto => "auto".to_string(),
            Self::Integrated => "igpu".to_string(),
            Self::Discrete => "dgpu".to_string(),
            Self::Dual => "dual".to_string(),
            Self::Index(index) => index.to_string(),
            Self::Name(name) => name.clone(),
        }
    }
}

/// What kind of GPU an adapter is.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum GpuDeviceKind {
    Integrated,
    Discrete,
    Virtual,
    Cpu,
    Other,
}

impl GpuDeviceKind {
    pub fn as_str(&self) -> &'static str {
        match self {
            Self::Integrated => "igpu",
            Self::Discrete => "dgpu",
            Self::Virtual => "virtual",
            Self::Cpu => "cpu",
            Self::Other => "other",
        }
    }

    /// Rough relative compute throughput, for splitting independent
    /// work before any measurement exists. A discrete card is taken as
    /// 1.0; an iGPU gets a smaller share so it helps without becoming
    /// the long pole. Callers with measured throughput can pass their
    /// own weights to [`split_ranges`] instead.
    pub fn estimated_weight(&self) -> f64 {
        match self {
            Self::Discrete => 1.0,
            Self::Integrated => 0.35,
            Self::Virtual => 0.2,
            Self::Other => 0.5,
            Self::Cpu => 0.05,
        }
    }

    /// Preference order for the primary (rendering) device: lower wins.
    fn primary_rank(&self) -> u8 {
        match self {
            Self::Discrete => 0,
            Self::Integrated => 1,
            Self::Virtual => 2,
            Self::Other => 3,
            Self::Cpu => 4,
        }
    }
}

impl From<wgpu::DeviceType> for GpuDeviceKind {
    fn from(device_type: wgpu::DeviceType) -> Self {
        match device_type {
            wgpu::DeviceType::IntegratedGpu => Self::Integrated,
            wgpu::DeviceType::DiscreteGpu => Self::Discrete,
            wgpu::DeviceType::VirtualGpu => Self::Virtual,
            wgpu::DeviceType::Cpu => Self::Cpu,
            wgpu::DeviceType::Other => Self::Other,
        }
    }
}

/// One enumerated GPU adapter.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct GpuAdapterInfo {
    /// Enumeration index; stable within one process run.
    pub index: usize,
    pub name: String,
    pub kind: GpuDeviceKind,
    pub backend: String,
    pub vendor: u32,
    pub device: u32,
}

impl GpuAdapterInfo {
    pub fn describe(&self) -> String {
        format!(
            "{}: {} ({}, {})",
            self.index,
            self.name,
            self.kind.as_str(),
            self.backend
        )
    }
}

pub(crate) fn adapter_info(index: usize, adapter: &wgpu::Adapter) -> GpuAdapterInfo {
    let info = adapter.get_info();
    GpuAdapterInfo {
        index,
        name: info.name,
        kind: info.device_type.into(),
        backend: format!("{:?}", info.backend),
        vendor: info.vendor,
        device: info.device,
    }
}

pub(crate) fn enumerate_adapters(instance: &wgpu::Instance) -> Vec<wgpu::Adapter> {
    pollster::block_on(instance.enumerate_adapters(wgpu::Backends::all()))
}

/// Enumerate every GPU adapter wgpu can see on this machine, in
/// enumeration order. Index 0 is not necessarily the discrete GPU;
/// use [`select_adapter_index`] with a selector instead of assuming.
pub fn list_gpu_adapters() -> Vec<GpuAdapterInfo> {
    let instance =
        wgpu::Instance::new(wgpu::InstanceDescriptor::new_without_display_handle_from_env());
    enumerate_adapters(&instance)
        .iter()
        .enumerate()
        .map(|(index, adapter)| adapter_info(index, adapter))
        .collect()
}

/// The adapter a selector names, or `None` when nothing matches.
/// `Auto` is the primary device (discrete first); `Dual` resolves to
/// the primary here — splitting is [`dual_adapter_indices`]' job.
pub fn select_adapter_index(
    infos: &[GpuAdapterInfo],
    selector: &GpuDeviceSelector,
) -> Option<usize> {
    let primary = infos
        .iter()
        .min_by_key(|info| info.kind.primary_rank())
        .map(|info| info.index);
    match selector {
        GpuDeviceSelector::Auto | GpuDeviceSelector::Dual => primary,
        GpuDeviceSelector::Integrated => infos
            .iter()
            .find(|info| info.kind == GpuDeviceKind::Integrated)
            .map(|info| info.index),
        GpuDeviceSelector::Discrete => infos
            .iter()
            .find(|info| info.kind == GpuDeviceKind::Discrete)
            .map(|info| info.index),
        GpuDeviceSelector::Index(index) => infos
            .iter()
            .find(|info| info.index == *index)
            .map(|info| info.index),
        GpuDeviceSelector::Name(name) => {
            let needle = name.to_ascii_lowercase();
            infos
                .iter()
                .find(|info| info.name.to_ascii_lowercase().contains(&needle))
                .map(|info| info.index)
        }
    }
}

/// Resolve a selector, falling back to the primary device with a
/// warning when it matches nothing. Never fails while any adapter
/// exists, so a launch flag written for another machine still runs.
pub fn resolve_adapter_index(
    infos: &[GpuAdapterInfo],
    selector: &GpuDeviceSelector,
) -> (Option<usize>, Option<String>) {
    if let Some(index) = select_adapter_index(infos, selector) {
        return (Some(index), None);
    }
    let fallback = select_adapter_index(infos, &GpuDeviceSelector::Auto);
    let warning = fallback.map(|index| {
        format!(
            "GPU device {:?} not found (available: {}); using {}",
            selector.as_str(),
            infos
                .iter()
                .map(|info| info.describe())
                .collect::<Vec<_>>()
                .join(", "),
            infos
                .iter()
                .find(|info| info.index == index)
                .map(|info| info.describe())
                .unwrap_or_default()
        )
    });
    (fallback, warning)
}

/// The preset weight for one adapter kind under `dual`: discrete 74,
/// integrated 26, anything else its estimated throughput scaled onto
/// the same percent scale.
pub fn dual_preset_weight(kind: GpuDeviceKind) -> f64 {
    match kind {
        GpuDeviceKind::Discrete => DUAL_PRESET_DGPU_WEIGHT,
        GpuDeviceKind::Integrated => DUAL_PRESET_IGPU_WEIGHT,
        other => other.estimated_weight() * DUAL_PRESET_DGPU_WEIGHT,
    }
}

/// The two adapters `dual` splits work across: discrete + integrated
/// when both exist, else the two best distinct hardware adapters,
/// else the single available one. CPU/software adapters are only used
/// when nothing else exists.
pub fn dual_adapter_indices(infos: &[GpuAdapterInfo]) -> Vec<usize> {
    let discrete = select_adapter_index(infos, &GpuDeviceSelector::Discrete);
    let integrated = select_adapter_index(infos, &GpuDeviceSelector::Integrated);
    if let (Some(d), Some(i)) = (discrete, integrated) {
        if d != i {
            return vec![d, i];
        }
    }
    let mut hardware: Vec<&GpuAdapterInfo> = infos
        .iter()
        .filter(|info| info.kind != GpuDeviceKind::Cpu)
        .collect();
    hardware.sort_by_key(|info| info.kind.primary_rank());
    let mut picked: Vec<usize> = Vec::new();
    for info in hardware {
        if !picked.contains(&info.index) {
            picked.push(info.index);
        }
        if picked.len() == 2 {
            break;
        }
    }
    if picked.is_empty() {
        if let Some(index) = select_adapter_index(infos, &GpuDeviceSelector::Auto) {
            picked.push(index);
        }
    }
    picked
}

/// Split `total` independent work items into one contiguous range per
/// weight, proportional to the weights (estimated or measured
/// throughput). Ranges cover `0..total` exactly, in order; a zero or
/// negative weight gets an empty range, and when every weight is
/// unusable the first range takes everything.
pub fn split_ranges(total: usize, weights: &[f64]) -> Vec<Range<usize>> {
    if weights.is_empty() {
        return Vec::new();
    }
    let usable: Vec<f64> = weights
        .iter()
        .map(|w| if w.is_finite() && *w > 0.0 { *w } else { 0.0 })
        .collect();
    let sum: f64 = usable.iter().sum();
    if sum <= 0.0 {
        #[allow(clippy::single_range_in_vec_init)]
        let mut ranges = vec![0..total];
        ranges.resize(weights.len(), total..total);
        return ranges;
    }
    let mut ranges = Vec::with_capacity(weights.len());
    let mut start = 0usize;
    let mut assigned = 0.0f64;
    for (i, weight) in usable.iter().enumerate() {
        let end = if i + 1 == usable.len() {
            total
        } else {
            assigned += weight / sum;
            ((total as f64 * assigned).round() as usize).clamp(start, total)
        };
        ranges.push(start..end);
        start = end;
    }
    ranges
}

#[cfg(test)]
mod tests {
    use super::*;

    fn info(index: usize, name: &str, kind: GpuDeviceKind) -> GpuAdapterInfo {
        GpuAdapterInfo {
            index,
            name: name.to_string(),
            kind,
            backend: "Vulkan".to_string(),
            vendor: 0,
            device: 0,
        }
    }

    fn dual_machine() -> Vec<GpuAdapterInfo> {
        // Enumeration order is not guaranteed: iGPU first here.
        vec![
            info(0, "AMD Radeon(TM) Graphics", GpuDeviceKind::Integrated),
            info(1, "NVIDIA GeForce RTX 5080", GpuDeviceKind::Discrete),
        ]
    }

    #[test]
    fn selector_parsing() {
        assert_eq!(GpuDeviceSelector::parse("auto"), GpuDeviceSelector::Auto);
        assert_eq!(
            GpuDeviceSelector::parse("iGPU"),
            GpuDeviceSelector::Integrated
        );
        assert_eq!(
            GpuDeviceSelector::parse("dgpu"),
            GpuDeviceSelector::Discrete
        );
        assert_eq!(GpuDeviceSelector::parse("both"), GpuDeviceSelector::Dual);
        assert_eq!(GpuDeviceSelector::parse("1"), GpuDeviceSelector::Index(1));
        assert_eq!(
            GpuDeviceSelector::parse("5080"),
            GpuDeviceSelector::Index(5080)
        );
        assert_eq!(
            GpuDeviceSelector::parse("rtx"),
            GpuDeviceSelector::Name("rtx".to_string())
        );
    }

    #[test]
    fn selection_on_dual_machine() {
        let infos = dual_machine();
        // Rendering primary is the discrete GPU even when enumerated last.
        assert_eq!(
            select_adapter_index(&infos, &GpuDeviceSelector::Auto),
            Some(1)
        );
        assert_eq!(
            select_adapter_index(&infos, &GpuDeviceSelector::Integrated),
            Some(0)
        );
        assert_eq!(
            select_adapter_index(&infos, &GpuDeviceSelector::Name("5080".into())),
            Some(1)
        );
        assert_eq!(dual_adapter_indices(&infos), vec![1, 0]);
    }

    #[test]
    fn single_device_fallbacks() {
        let infos = vec![info(0, "Apple M4", GpuDeviceKind::Integrated)];
        assert_eq!(dual_adapter_indices(&infos), vec![0]);
        let (index, warning) = resolve_adapter_index(&infos, &GpuDeviceSelector::Discrete);
        assert_eq!(index, Some(0));
        assert!(warning.unwrap().contains("not found"));
        let (index, warning) = resolve_adapter_index(&infos, &GpuDeviceSelector::Integrated);
        assert_eq!(index, Some(0));
        assert!(warning.is_none());
        assert_eq!(resolve_adapter_index(&[], &GpuDeviceSelector::Auto).0, None);
    }

    #[test]
    fn dual_is_a_ratio_preset() {
        assert_eq!(
            GpuDeviceSelector::dual_preset_shares(),
            [
                (GpuDeviceSelector::Discrete, 74.0),
                (GpuDeviceSelector::Integrated, 26.0)
            ]
        );
        assert_eq!(
            GpuDeviceSelector::Dual.expand_dual(),
            vec![
                (GpuDeviceSelector::Discrete, 74.0),
                (GpuDeviceSelector::Integrated, 26.0)
            ]
        );
        assert_eq!(
            split_ranges(1000, &[DUAL_PRESET_DGPU_WEIGHT, DUAL_PRESET_IGPU_WEIGHT]),
            vec![0..740, 740..1000]
        );
        assert_eq!(dual_preset_weight(GpuDeviceKind::Discrete), 74.0);
        assert_eq!(dual_preset_weight(GpuDeviceKind::Integrated), 26.0);
    }

    #[test]
    fn split_is_proportional_and_exact() {
        let ranges = split_ranges(1000, &[1.0, 0.35]);
        assert_eq!(ranges, vec![0..741, 741..1000]);
        // Measured-throughput weights work the same way.
        assert_eq!(split_ranges(100, &[3.0, 1.0]), vec![0..75, 75..100]);
        // Degenerate weights never lose or duplicate work.
        assert_eq!(split_ranges(10, &[0.0, 0.0]), vec![0..10, 10..10]);
        assert_eq!(split_ranges(10, &[1.0, 0.0]), vec![0..10, 10..10]);
        assert_eq!(split_ranges(0, &[1.0, 1.0]), vec![0..0, 0..0]);
        assert!(split_ranges(10, &[]).is_empty());
        let ranges = split_ranges(7, &[1.0, 1.0, 1.0]);
        assert_eq!(ranges.first().unwrap().start, 0);
        assert_eq!(ranges.last().unwrap().end, 7);
        for pair in ranges.windows(2) {
            assert_eq!(pair[0].end, pair[1].start);
        }
    }
}
