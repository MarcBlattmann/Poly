//! Clean-room host-testable state and ABI constants for Poly's
//! `Metal.framework` and `OpenGL.framework` shims.
//!
//! No hardware GPU is exposed in v0: `MTLCreateSystemDefaultDevice()` returns
//! null and `MTLCopyAllDevices()` returns an empty array so Chromium and other
//! macOS apps gracefully fall back to software/SwiftShader rendering.
//!
//! Constants cite Apple's public `Metal` and `OpenGL/CGLTypes.h` documentation.

#![no_std]

extern crate alloc;

pub mod cgl;
pub mod metal;
pub mod software;

pub use cgl::{
    CGL_BAD_ADDRESS, CGL_BAD_ATTRIBUTE, CGL_BAD_MATCH, CGL_BAD_RENDERER_INFO, CGL_NO_ERROR, CGL_PFA_ACCELERATED,
    CGL_PFA_ALLOW_OFFLINE_RENDERERS, CGL_PFA_ALPHA_SIZE, CGL_PFA_COLOR_SIZE, CGL_PFA_DEPTH_SIZE, CGL_PFA_DOUBLE_BUFFER,
    CGL_PFA_NO_RECOVERY, CGL_PFA_OPENGL_PROFILE, CGL_PFA_STENCIL_SIZE, CGL_PFA_SUPERSAMPLE, PixelFormatRequest,
    choose_pixel_format, parse_pixel_format_attributes,
};
pub use metal::{
    MTL_COMMON_COUNTER_SET_TIMESTAMP, MTL_COMMON_COUNTER_TIMESTAMP, MTL_DEVICE_REMOVAL_REQUESTED_NOTIFICATION,
    MTL_DEVICE_WAS_REMOVED_NOTIFICATION, MetalRuntime, MtlPixelFormat, TextureDescriptor,
};
pub use software::{
    BufferId, DrawableId, MtlBlitCommandEncoder, MtlBlitOp, MtlBuffer, MtlClearColor, MtlCommand, MtlCommandBuffer,
    MtlCommandBufferStatus, MtlCommandQueue, MtlDevice, MtlDrawable, MtlError, MtlLoadAction, MtlOrigin, MtlRegion,
    MtlRenderCommandEncoder, MtlRenderOp, MtlRenderPassColorAttachment, MtlRenderPassDescriptor, MtlScissorRect,
    MtlSize, MtlStoreAction, MtlTexture, MtlViewport, QueueId, TextureId,
};
