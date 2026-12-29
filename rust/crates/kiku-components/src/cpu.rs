//! Whether this computer is strong enough to recommend the streaming local models. Only a
//! recommendation for the environment page: the app never switches a model by itself.
//!
//! The streaming models decode every 160–560 ms chunk as it arrives, so they need the CPU all the
//! time; the offline ones re-decode about once a second and are idle between utterances. On a
//! 4-core laptop without VNNI (e.g. an i5-8250U, where int8 ONNX is slow) the offline models leave
//! room for the browser and screen recording; 8 physical cores, or int8 dot-product instructions
//! (AVX-512 VNNI / AVX-VNNI) on at least 4 cores, keep a streaming model ahead of the audio.

use serde::Serialize;

/// The facts the recommendation depends on (injected in tests).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct CpuFacts {
    pub physical_cores: usize,
    pub logical_cores: usize,
    /// AVX-512 VNNI or AVX-VNNI: int8 dot products in one instruction.
    pub vnni: bool,
}

/// Physical cores that recommend streaming on their own.
pub const STRONG_CPU_CORES: usize = 8;
/// Physical cores that recommend streaming together with VNNI.
pub const VNNI_CPU_CORES: usize = 4;

impl CpuFacts {
    /// This computer.
    pub fn detect() -> Self {
        let logical_cores = std::thread::available_parallelism().map_or(1, |n| n.get());
        Self { physical_cores: physical_cores().unwrap_or(logical_cores).max(1), logical_cores, vnni: vnni() }
    }

    /// Streaming local models are recommended (see the module docs).
    pub fn recommends_streaming(&self) -> bool {
        self.physical_cores >= STRONG_CPU_CORES || (self.vnni && self.physical_cores >= VNNI_CPU_CORES)
    }
}

#[cfg(any(target_arch = "x86", target_arch = "x86_64"))]
fn vnni() -> bool {
    std::arch::is_x86_feature_detected!("avx512vnni") || std::arch::is_x86_feature_detected!("avxvnni")
}

#[cfg(not(any(target_arch = "x86", target_arch = "x86_64")))]
fn vnni() -> bool {
    false
}

#[cfg(windows)]
fn physical_cores() -> Option<usize> {
    use windows_sys::Win32::System::SystemInformation::{
        GetLogicalProcessorInformation, RelationProcessorCore, SYSTEM_LOGICAL_PROCESSOR_INFORMATION,
    };
    let size = std::mem::size_of::<SYSTEM_LOGICAL_PROCESSOR_INFORMATION>();
    let mut bytes: u32 = 0;
    // SAFETY: a null buffer asks for the needed length.
    unsafe { GetLogicalProcessorInformation(std::ptr::null_mut(), &mut bytes) };
    if bytes == 0 {
        return None;
    }
    // SAFETY: all-zero is a valid value of this plain C struct.
    let mut info = vec![unsafe { std::mem::zeroed::<SYSTEM_LOGICAL_PROCESSOR_INFORMATION>() }; (bytes as usize).div_ceil(size)];
    // SAFETY: the buffer holds `bytes` bytes.
    if unsafe { GetLogicalProcessorInformation(info.as_mut_ptr(), &mut bytes) } == 0 {
        return None;
    }
    let cores = info[..bytes as usize / size].iter().filter(|i| i.Relationship == RelationProcessorCore).count();
    (cores > 0).then_some(cores)
}

#[cfg(not(windows))]
fn physical_cores() -> Option<usize> {
    None
}

#[cfg(test)]
mod tests {
    use super::*;

    fn cpu(physical_cores: usize, vnni: bool) -> CpuFacts {
        CpuFacts { physical_cores, logical_cores: physical_cores * 2, vnni }
    }

    #[test]
    fn streaming_is_recommended_on_8_cores_or_vnni_with_4() {
        // i5-8250U: 4 cores / 8 threads, AVX2 only.
        assert!(!cpu(4, false).recommends_streaming());
        assert!(!cpu(6, false).recommends_streaming());
        assert!(cpu(8, false).recommends_streaming());
        // Ryzen 7 7700: 8 cores with AVX-512 VNNI; a 4-core Alder Lake with AVX-VNNI.
        assert!(cpu(8, true).recommends_streaming());
        assert!(cpu(4, true).recommends_streaming());
        assert!(!cpu(2, true).recommends_streaming());
    }

    #[test]
    fn detection_reports_at_least_one_core() {
        let facts = CpuFacts::detect();
        assert!(facts.physical_cores >= 1 && facts.logical_cores >= 1);
    }
}
