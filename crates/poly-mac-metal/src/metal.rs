//! Public `Metal.framework` constants and descriptor state models.
//!
//! Values match Apple's public Metal documentation (`MTLCounters.h`,
//! `MTLDevice.h`, `MTLTexture.h`, `MTLRenderPipeline.h`, `MTLLibrary.h`).

use alloc::string::String;

/// `MTLCommonCounterSetTimestamp` (`Metal/MTLCounters.h`).
pub const MTL_COMMON_COUNTER_SET_TIMESTAMP: &[u8] = b"timestamp\0";

/// `MTLCommonCounterTimestamp` (`Metal/MTLCounters.h`).
pub const MTL_COMMON_COUNTER_TIMESTAMP: &[u8] = b"timestamp\0";

/// `MTLDeviceRemovalRequestedNotification` (`Metal/MTLDevice.h`).
pub const MTL_DEVICE_REMOVAL_REQUESTED_NOTIFICATION: &[u8] = b"MTLDeviceRemovalRequestedNotification\0";

/// `MTLDeviceWasRemovedNotification` (`Metal/MTLDevice.h`).
pub const MTL_DEVICE_WAS_REMOVED_NOTIFICATION: &[u8] = b"MTLDeviceWasRemovedNotification\0";

/// `MTLPixelFormat` values referenced by common texture descriptors.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Default)]
#[repr(u64)]
pub enum MtlPixelFormat {
    #[default]
    Invalid = 0,
    A8Unorm = 1,
    R8Unorm = 10,
    Rgba8Unorm = 70,
    Bgra8Unorm = 80,
    Depth32Float = 252,
}

impl MtlPixelFormat {
    pub const fn from_raw(raw: u64) -> Self {
        match raw {
            1 => Self::A8Unorm,
            10 => Self::R8Unorm,
            70 => Self::Rgba8Unorm,
            80 => Self::Bgra8Unorm,
            252 => Self::Depth32Float,
            _ => Self::Invalid,
        }
    }
}

/// `MTLTextureDescriptor` state (`Metal/MTLTexture.h`).
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct TextureDescriptor {
    pub pixel_format: u64,
    pub width: u64,
    pub height: u64,
    pub depth: u64,
    pub mipmap_level_count: u64,
    pub sample_count: u64,
    pub array_length: u64,
    pub usage: u64,
    pub storage_mode: u64,
}

impl Default for TextureDescriptor {
    fn default() -> Self {
        Self {
            pixel_format: MtlPixelFormat::Rgba8Unorm as u64,
            width: 1,
            height: 1,
            depth: 1,
            mipmap_level_count: 1,
            sample_count: 1,
            array_length: 1,
            usage: 1, // MTLTextureUsageShaderRead
            storage_mode: 0,
        }
    }
}

impl TextureDescriptor {
    /// Mirrors `+[MTLTextureDescriptor texture2DDescriptorWithPixelFormat:width:height:mipmapped:]`.
    pub fn texture_2d(pixel_format: u64, width: u64, height: u64, mipmapped: bool) -> Self {
        let mut levels = 1u64;
        if mipmapped {
            let max_dim = width.max(height).max(1);
            levels = (64 - max_dim.leading_zeros()) as u64;
        }
        Self {
            pixel_format,
            width: width.max(1),
            height: height.max(1),
            depth: 1,
            mipmap_level_count: levels,
            ..Self::default()
        }
    }
}

/// `MTLCompileOptions` state (`Metal/MTLLibrary.h`).
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct CompileOptions {
    pub fast_math_enabled: bool,
    pub language_version: u64,
    pub preserve_invariance: bool,
}

impl Default for CompileOptions {
    fn default() -> Self {
        Self {
            fast_math_enabled: true,
            language_version: 0x0002_0004, // MTLLanguageVersion2_4
            preserve_invariance: false,
        }
    }
}

/// `MTLRenderPipelineDescriptor` minimal state (`Metal/MTLRenderPipeline.h`).
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct RenderPipelineDescriptor {
    pub label: Option<String>,
    pub raster_sample_count: u64,
    pub alpha_to_coverage_enabled: bool,
    pub alpha_to_one_enabled: bool,
    pub rasterization_enabled: bool,
}

/// Process-wide Metal runtime model.
///
/// In v0 no hardware GPU device is exposed so callers take the documented
/// software-rendering fallback path.
#[derive(Clone, Copy, Debug, Default)]
pub struct MetalRuntime {
    device_count: usize,
}

impl MetalRuntime {
    pub const fn new() -> Self {
        Self { device_count: 0 }
    }

    /// Number of Metal devices exposed (`MTLCopyAllDevices`). Always 0 in v0.
    pub const fn device_count(&self) -> usize {
        self.device_count
    }

    /// Whether `MTLCreateSystemDefaultDevice()` returns a device. Always false in v0.
    pub const fn has_default_device(&self) -> bool {
        self.device_count > 0
    }

    /// Symbolic names exported for `MTLCommonCounterSetTimestamp` / notifications.
    pub const fn common_counter_set_timestamp() -> &'static str {
        "timestamp"
    }

    /// Names of all 23 Objective-C classes imported by Chrome for macOS (x86_64).
    pub const CHROME_OBJC_CLASSES: &'static [&'static str] = &[
        "MTLArgumentDescriptor",
        "MTLBlitPassDescriptor",
        "MTLCaptureDescriptor",
        "MTLCaptureManager",
        "MTLCommandQueueDescriptor",
        "MTLCompileOptions",
        "MTLComputePassDescriptor",
        "MTLComputePipelineDescriptor",
        "MTLCounterSampleBufferDescriptor",
        "MTLDepthStencilDescriptor",
        "MTLFunctionConstantValues",
        "MTLIndirectCommandBufferDescriptor",
        "MTLLogStateDescriptor",
        "MTLRenderPassDescriptor",
        "MTLRenderPipelineColorAttachmentDescriptor",
        "MTLRenderPipelineDescriptor",
        "MTLSamplerDescriptor",
        "MTLSharedEventListener",
        "MTLStencilDescriptor",
        "MTLTextureDescriptor",
        "MTLVertexAttributeDescriptor",
        "MTLVertexBufferLayoutDescriptor",
        "MTLVertexDescriptor",
    ];
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn no_hardware_metal_device_is_reported() {
        let rt = MetalRuntime::new();
        assert!(!rt.has_default_device());
        assert_eq!(rt.device_count(), 0);
        assert_eq!(MetalRuntime::common_counter_set_timestamp(), "timestamp");
    }

    #[test]
    fn chrome_objc_class_list_is_complete_and_unique() {
        let classes = MetalRuntime::CHROME_OBJC_CLASSES;
        assert_eq!(classes.len(), 23);
        for (i, a) in classes.iter().enumerate() {
            for b in &classes[i + 1..] {
                assert_ne!(a, b, "duplicate Metal class {a}");
            }
        }
    }

    #[test]
    fn texture_2d_descriptor_computes_mipmap_levels() {
        let unmipped = TextureDescriptor::texture_2d(MtlPixelFormat::Bgra8Unorm as u64, 256, 128, false);
        assert_eq!(unmipped.width, 256);
        assert_eq!(unmipped.height, 128);
        assert_eq!(unmipped.mipmap_level_count, 1);

        let mipped = TextureDescriptor::texture_2d(MtlPixelFormat::Rgba8Unorm as u64, 256, 128, true);
        assert_eq!(mipped.mipmap_level_count, 9);

        let zero_clamped = TextureDescriptor::texture_2d(MtlPixelFormat::Invalid as u64, 0, 0, true);
        assert_eq!(zero_clamped.width, 1);
        assert_eq!(zero_clamped.height, 1);
        assert_eq!(zero_clamped.mipmap_level_count, 1);
    }

    #[test]
    fn compile_options_defaults_match_public_docs() {
        let opts = CompileOptions::default();
        assert!(opts.fast_math_enabled);
        assert!(!opts.preserve_invariance);
    }
}
