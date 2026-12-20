//! Clean-room software Metal device, buffer, texture, command queue, command
//! buffer, render pass encoder, blit encoder, and drawable pipeline.
//!
//! Mirrors Apple's public `Metal` API concepts (`MTLDevice`, `MTLBuffer`,
//! `MTLTexture`, `MTLCommandQueue`, `MTLCommandBuffer`,
//! `MTLRenderPassDescriptor`, `MTLRenderCommandEncoder`,
//! `MTLBlitCommandEncoder`) in `#![no_std]` Rust with zero third-party
//! dependencies.

use crate::metal::{MtlPixelFormat, TextureDescriptor};
use alloc::collections::BTreeMap;
use alloc::string::String;
use alloc::vec;
use alloc::vec::Vec;

#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub struct BufferId(pub u64);

#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub struct TextureId(pub u64);

#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub struct DrawableId(pub u64);

#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub struct QueueId(pub u64);

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum MtlError {
    InvalidBuffer,
    InvalidTexture,
    InvalidDrawable,
    UnsupportedPixelFormat,
    OutOfBounds,
    AlreadyCommitted,
}

/// `MTLOrigin` (`Metal/MTLTypes.h`).
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct MtlOrigin {
    pub x: usize,
    pub y: usize,
    pub z: usize,
}

impl MtlOrigin {
    pub const ZERO: Self = Self { x: 0, y: 0, z: 0 };

    pub const fn new(x: usize, y: usize, z: usize) -> Self {
        Self { x, y, z }
    }
}

/// `MTLSize` (`Metal/MTLTypes.h`).
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct MtlSize {
    pub width: usize,
    pub height: usize,
    pub depth: usize,
}

impl MtlSize {
    pub const fn new(width: usize, height: usize, depth: usize) -> Self {
        Self { width, height, depth }
    }

    pub const fn size_2d(width: usize, height: usize) -> Self {
        Self { width, height, depth: 1 }
    }
}

/// `MTLRegion` (`Metal/MTLTypes.h`).
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct MtlRegion {
    pub origin: MtlOrigin,
    pub size: MtlSize,
}

impl MtlRegion {
    pub const fn make_2d(x: usize, y: usize, width: usize, height: usize) -> Self {
        Self { origin: MtlOrigin::new(x, y, 0), size: MtlSize::size_2d(width, height) }
    }
}

/// `MTLViewport` (`Metal/MTLRenderCommandEncoder.h`).
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct MtlViewport {
    pub origin_x: f64,
    pub origin_y: f64,
    pub width: f64,
    pub height: f64,
    pub znear: f64,
    pub zfar: f64,
}

impl MtlViewport {
    pub const fn new(origin_x: f64, origin_y: f64, width: f64, height: f64, znear: f64, zfar: f64) -> Self {
        Self { origin_x, origin_y, width, height, znear, zfar }
    }
}

/// `MTLScissorRect` (`Metal/MTLRenderCommandEncoder.h`).
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct MtlScissorRect {
    pub x: usize,
    pub y: usize,
    pub width: usize,
    pub height: usize,
}

impl MtlScissorRect {
    pub const fn new(x: usize, y: usize, width: usize, height: usize) -> Self {
        Self { x, y, width, height }
    }
}

/// `MTLClearColor` (`Metal/MTLRenderPass.h`).
#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub struct MtlClearColor {
    pub red: f64,
    pub green: f64,
    pub blue: f64,
    pub alpha: f64,
}

impl MtlClearColor {
    pub const BLACK: Self = Self { red: 0.0, green: 0.0, blue: 0.0, alpha: 1.0 };
    pub const CLEAR: Self = Self { red: 0.0, green: 0.0, blue: 0.0, alpha: 0.0 };

    pub const fn new(red: f64, green: f64, blue: f64, alpha: f64) -> Self {
        Self { red, green, blue, alpha }
    }

    pub fn to_rgba8(self) -> [u8; 4] {
        [to_u8(self.red), to_u8(self.green), to_u8(self.blue), to_u8(self.alpha)]
    }

    pub fn to_bgra8(self) -> [u8; 4] {
        [to_u8(self.blue), to_u8(self.green), to_u8(self.red), to_u8(self.alpha)]
    }

    pub fn to_pixel_bytes(self, format: MtlPixelFormat) -> Option<[u8; 4]> {
        match format {
            MtlPixelFormat::Rgba8Unorm => Some(self.to_rgba8()),
            MtlPixelFormat::Bgra8Unorm => Some(self.to_bgra8()),
            MtlPixelFormat::A8Unorm => Some([to_u8(self.alpha), 0, 0, 0]),
            MtlPixelFormat::R8Unorm => Some([to_u8(self.red), 0, 0, 0]),
            MtlPixelFormat::Depth32Float | MtlPixelFormat::Invalid => None,
        }
    }
}

/// `MTLLoadAction` (`Metal/MTLRenderPass.h`).
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
#[repr(u64)]
pub enum MtlLoadAction {
    #[default]
    DontCare = 0,
    Load = 1,
    Clear = 2,
}

/// `MTLStoreAction` (`Metal/MTLRenderPass.h`).
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
#[repr(u64)]
pub enum MtlStoreAction {
    #[default]
    DontCare = 0,
    Store = 1,
}

/// `MTLCommandBufferStatus` (`Metal/MTLCommandBuffer.h`).
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
#[repr(u64)]
pub enum MtlCommandBufferStatus {
    #[default]
    NotEnqueued = 0,
    Committed = 2,
    Completed = 4,
    Error = 5,
}

impl MtlPixelFormat {
    /// Bytes per pixel for formats supported by the software texture pipeline.
    pub const fn bytes_per_pixel(self) -> usize {
        match self {
            Self::A8Unorm | Self::R8Unorm => 1,
            Self::Rgba8Unorm | Self::Bgra8Unorm | Self::Depth32Float => 4,
            Self::Invalid => 0,
        }
    }

    /// True if this format can be used as a software color render attachment.
    pub const fn is_color_renderable(self) -> bool {
        matches!(self, Self::Rgba8Unorm | Self::Bgra8Unorm | Self::A8Unorm | Self::R8Unorm)
    }
}

/// Software-backed `MTLBuffer`.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct MtlBuffer {
    pub id: BufferId,
    pub label: Option<String>,
    data: Vec<u8>,
}

impl MtlBuffer {
    pub fn length(&self) -> usize {
        self.data.len()
    }

    pub fn contents(&self) -> &[u8] {
        &self.data
    }

    pub fn contents_mut(&mut self) -> &mut [u8] {
        &mut self.data
    }

    pub fn write_bytes(&mut self, offset: usize, src: &[u8]) -> bool {
        let Some(end) = offset.checked_add(src.len()) else {
            return false;
        };
        if end > self.data.len() {
            return false;
        }
        self.data[offset..end].copy_from_slice(src);
        true
    }

    pub fn read_bytes(&self, offset: usize, dst: &mut [u8]) -> bool {
        let Some(end) = offset.checked_add(dst.len()) else {
            return false;
        };
        if end > self.data.len() {
            return false;
        }
        dst.copy_from_slice(&self.data[offset..end]);
        true
    }
}

/// Software-backed 2D `MTLTexture`.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct MtlTexture {
    pub id: TextureId,
    pub descriptor: TextureDescriptor,
    pub label: Option<String>,
    data: Vec<u8>,
}

impl MtlTexture {
    pub fn width(&self) -> usize {
        self.descriptor.width as usize
    }

    pub fn height(&self) -> usize {
        self.descriptor.height as usize
    }

    pub fn pixel_format(&self) -> MtlPixelFormat {
        MtlPixelFormat::from_raw(self.descriptor.pixel_format)
    }

    pub fn bytes_per_pixel(&self) -> usize {
        self.pixel_format().bytes_per_pixel()
    }

    pub fn row_stride(&self) -> usize {
        self.width().saturating_mul(self.bytes_per_pixel())
    }

    pub fn data(&self) -> &[u8] {
        &self.data
    }

    /// Mirrors `-[MTLTexture replaceRegion:mipmapLevel:withBytes:bytesPerRow:]`
    /// for 2D mip level 0.
    pub fn replace_region(
        &mut self,
        region: MtlRegion,
        mipmap_level: usize,
        bytes: &[u8],
        bytes_per_row: usize,
    ) -> bool {
        if mipmap_level != 0 {
            return false;
        }
        let bpp = self.bytes_per_pixel();
        if bpp == 0 || region.size.depth != 1 || region.origin.z != 0 {
            return false;
        }
        let Some(end_x) = region.origin.x.checked_add(region.size.width) else {
            return false;
        };
        let Some(end_y) = region.origin.y.checked_add(region.size.height) else {
            return false;
        };
        if end_x > self.width() || end_y > self.height() {
            return false;
        }
        let Some(copy_bytes) = region.size.width.checked_mul(bpp) else {
            return false;
        };
        if bytes_per_row < copy_bytes {
            return false;
        }
        if region.size.height > 0 {
            let Some(needed) =
                (region.size.height - 1).checked_mul(bytes_per_row).and_then(|n| n.checked_add(copy_bytes))
            else {
                return false;
            };
            if bytes.len() < needed {
                return false;
            }
        }
        let dst_stride = self.row_stride();
        for row in 0..region.size.height {
            let src_off = row * bytes_per_row;
            let dst_off = (region.origin.y + row) * dst_stride + region.origin.x * bpp;
            self.data[dst_off..dst_off + copy_bytes].copy_from_slice(&bytes[src_off..src_off + copy_bytes]);
        }
        true
    }

    /// Mirrors `-[MTLTexture getBytes:bytesPerRow:fromRegion:mipmapLevel:]`
    /// for 2D mip level 0.
    pub fn get_bytes(&self, dst: &mut [u8], bytes_per_row: usize, region: MtlRegion, mipmap_level: usize) -> bool {
        if mipmap_level != 0 {
            return false;
        }
        let bpp = self.bytes_per_pixel();
        if bpp == 0 || region.size.depth != 1 || region.origin.z != 0 {
            return false;
        }
        let Some(end_x) = region.origin.x.checked_add(region.size.width) else {
            return false;
        };
        let Some(end_y) = region.origin.y.checked_add(region.size.height) else {
            return false;
        };
        if end_x > self.width() || end_y > self.height() {
            return false;
        }
        let Some(copy_bytes) = region.size.width.checked_mul(bpp) else {
            return false;
        };
        if bytes_per_row < copy_bytes {
            return false;
        }
        if region.size.height > 0 {
            let Some(needed) =
                (region.size.height - 1).checked_mul(bytes_per_row).and_then(|n| n.checked_add(copy_bytes))
            else {
                return false;
            };
            if dst.len() < needed {
                return false;
            }
        }
        let src_stride = self.row_stride();
        for row in 0..region.size.height {
            let src_off = (region.origin.y + row) * src_stride + region.origin.x * bpp;
            let dst_off = row * bytes_per_row;
            dst[dst_off..dst_off + copy_bytes].copy_from_slice(&self.data[src_off..src_off + copy_bytes]);
        }
        true
    }

    pub fn clear(&mut self, color: MtlClearColor) -> bool {
        let full = MtlScissorRect::new(0, 0, self.width(), self.height());
        self.clear_rect(color, full)
    }

    pub fn clear_rect(&mut self, color: MtlClearColor, rect: MtlScissorRect) -> bool {
        let fmt = self.pixel_format();
        let Some(pixel) = color.to_pixel_bytes(fmt) else {
            return false;
        };
        let bpp = fmt.bytes_per_pixel();
        let x0 = rect.x.min(self.width());
        let y0 = rect.y.min(self.height());
        let x1 = rect.x.saturating_add(rect.width).min(self.width());
        let y1 = rect.y.saturating_add(rect.height).min(self.height());
        let stride = self.row_stride();
        for y in y0..y1 {
            let row = y * stride;
            for x in x0..x1 {
                let off = row + x * bpp;
                self.data[off..off + bpp].copy_from_slice(&pixel[..bpp]);
            }
        }
        true
    }

    /// Read a pixel normalized to `[r, g, b, a]` bytes for `Rgba8Unorm`/`Bgra8Unorm`.
    pub fn read_pixel_rgba8(&self, x: usize, y: usize) -> Option<[u8; 4]> {
        if x >= self.width() || y >= self.height() {
            return None;
        }
        let bpp = self.bytes_per_pixel();
        let off = y * self.row_stride() + x * bpp;
        match self.pixel_format() {
            MtlPixelFormat::Rgba8Unorm => {
                Some([self.data[off], self.data[off + 1], self.data[off + 2], self.data[off + 3]])
            }
            MtlPixelFormat::Bgra8Unorm => {
                Some([self.data[off + 2], self.data[off + 1], self.data[off], self.data[off + 3]])
            }
            MtlPixelFormat::A8Unorm => Some([0, 0, 0, self.data[off]]),
            MtlPixelFormat::R8Unorm => Some([self.data[off], 0, 0, 255]),
            MtlPixelFormat::Depth32Float | MtlPixelFormat::Invalid => None,
        }
    }
}

/// `MTLRenderPassColorAttachmentDescriptor` software state.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct MtlRenderPassColorAttachment {
    pub texture: Option<TextureId>,
    pub load_action: MtlLoadAction,
    pub store_action: MtlStoreAction,
    pub clear_color: MtlClearColor,
}

/// `MTLRenderPassDescriptor` software state.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct MtlRenderPassDescriptor {
    pub color_attachments: Vec<MtlRenderPassColorAttachment>,
}

impl MtlRenderPassDescriptor {
    pub fn new() -> Self {
        Self::default()
    }

    pub fn color_attachment_0(texture: TextureId, load_action: MtlLoadAction, clear_color: MtlClearColor) -> Self {
        Self {
            color_attachments: vec![MtlRenderPassColorAttachment {
                texture: Some(texture),
                load_action,
                store_action: MtlStoreAction::Store,
                clear_color,
            }],
        }
    }
}

/// Software-backed `MTLDrawable` referencing a texture.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct MtlDrawable {
    pub id: DrawableId,
    pub texture: TextureId,
    pub presented: bool,
}

#[derive(Clone, Debug, PartialEq)]
pub enum MtlRenderOp {
    SetViewport(MtlViewport),
    SetScissorRect(MtlScissorRect),
    /// Fill the current scissor rect (or full attachment if unset) with `color`.
    FillScissor {
        attachment_index: usize,
        color: MtlClearColor,
    },
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum MtlBlitOp {
    CopyTextureToTexture {
        src: TextureId,
        src_origin: MtlOrigin,
        size: MtlSize,
        dst: TextureId,
        dst_origin: MtlOrigin,
    },
    CopyBufferToTexture {
        src_buffer: BufferId,
        src_offset: usize,
        src_bytes_per_row: usize,
        dst_texture: TextureId,
        dst_origin: MtlOrigin,
        size: MtlSize,
    },
    CopyTextureToBuffer {
        src_texture: TextureId,
        src_origin: MtlOrigin,
        size: MtlSize,
        dst_buffer: BufferId,
        dst_offset: usize,
        dst_bytes_per_row: usize,
    },
    CopyBufferToBuffer {
        src_buffer: BufferId,
        src_offset: usize,
        dst_buffer: BufferId,
        dst_offset: usize,
        size: usize,
    },
    FillBuffer {
        buffer: BufferId,
        offset: usize,
        length: usize,
        value: u8,
    },
}

#[derive(Clone, Debug, PartialEq)]
pub enum MtlCommand {
    RenderPass { descriptor: MtlRenderPassDescriptor, ops: Vec<MtlRenderOp> },
    Blit(Vec<MtlBlitOp>),
    PresentDrawable(DrawableId),
}

/// Software `MTLCommandQueue`.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct MtlCommandQueue {
    pub id: QueueId,
}

impl MtlCommandQueue {
    pub fn command_buffer(&self) -> MtlCommandBuffer {
        MtlCommandBuffer { queue_id: self.id, commands: Vec::new(), status: MtlCommandBufferStatus::NotEnqueued }
    }
}

/// Software `MTLCommandBuffer` recording render, blit, and present commands.
#[derive(Clone, Debug)]
pub struct MtlCommandBuffer {
    pub queue_id: QueueId,
    commands: Vec<MtlCommand>,
    status: MtlCommandBufferStatus,
}

impl MtlCommandBuffer {
    pub fn status(&self) -> MtlCommandBufferStatus {
        self.status
    }

    pub fn commands(&self) -> &[MtlCommand] {
        &self.commands
    }

    pub fn render_command_encoder(&mut self, descriptor: MtlRenderPassDescriptor) -> MtlRenderCommandEncoder<'_> {
        MtlRenderCommandEncoder { cmd_buf: self, descriptor, ops: Vec::new(), finished: false }
    }

    pub fn blit_command_encoder(&mut self) -> MtlBlitCommandEncoder<'_> {
        MtlBlitCommandEncoder { cmd_buf: self, ops: Vec::new(), finished: false }
    }

    pub fn present_drawable(&mut self, drawable: DrawableId) {
        if self.status == MtlCommandBufferStatus::NotEnqueued {
            self.commands.push(MtlCommand::PresentDrawable(drawable));
        }
    }

    pub fn commit(&mut self, device: &mut MtlDevice) -> Result<(), MtlError> {
        if self.status != MtlCommandBufferStatus::NotEnqueued {
            return Err(MtlError::AlreadyCommitted);
        }
        self.status = MtlCommandBufferStatus::Committed;
        match device.execute(self) {
            Ok(()) => {
                self.status = MtlCommandBufferStatus::Completed;
                Ok(())
            }
            Err(e) => {
                self.status = MtlCommandBufferStatus::Error;
                Err(e)
            }
        }
    }
}

/// Software `MTLRenderCommandEncoder`.
#[derive(Debug)]
pub struct MtlRenderCommandEncoder<'a> {
    cmd_buf: &'a mut MtlCommandBuffer,
    descriptor: MtlRenderPassDescriptor,
    ops: Vec<MtlRenderOp>,
    finished: bool,
}

impl<'a> MtlRenderCommandEncoder<'a> {
    pub fn set_viewport(&mut self, viewport: MtlViewport) {
        if !self.finished {
            self.ops.push(MtlRenderOp::SetViewport(viewport));
        }
    }

    pub fn set_scissor_rect(&mut self, scissor: MtlScissorRect) {
        if !self.finished {
            self.ops.push(MtlRenderOp::SetScissorRect(scissor));
        }
    }

    pub fn fill_scissor(&mut self, attachment_index: usize, color: MtlClearColor) {
        if !self.finished {
            self.ops.push(MtlRenderOp::FillScissor { attachment_index, color });
        }
    }

    pub fn end_encoding(mut self) {
        self.flush();
    }

    fn flush(&mut self) {
        if !self.finished {
            self.finished = true;
            let desc = core::mem::take(&mut self.descriptor);
            let ops = core::mem::take(&mut self.ops);
            self.cmd_buf.commands.push(MtlCommand::RenderPass { descriptor: desc, ops });
        }
    }
}

impl Drop for MtlRenderCommandEncoder<'_> {
    fn drop(&mut self) {
        self.flush();
    }
}

/// Software `MTLBlitCommandEncoder`.
#[derive(Debug)]
pub struct MtlBlitCommandEncoder<'a> {
    cmd_buf: &'a mut MtlCommandBuffer,
    ops: Vec<MtlBlitOp>,
    finished: bool,
}

impl<'a> MtlBlitCommandEncoder<'a> {
    pub fn copy_from_texture(
        &mut self,
        src: TextureId,
        src_origin: MtlOrigin,
        size: MtlSize,
        dst: TextureId,
        dst_origin: MtlOrigin,
    ) {
        if !self.finished {
            self.ops.push(MtlBlitOp::CopyTextureToTexture { src, src_origin, size, dst, dst_origin });
        }
    }

    pub fn copy_from_buffer_to_texture(
        &mut self,
        src_buffer: BufferId,
        src_offset: usize,
        src_bytes_per_row: usize,
        size: MtlSize,
        dst_texture: TextureId,
        dst_origin: MtlOrigin,
    ) {
        if !self.finished {
            self.ops.push(MtlBlitOp::CopyBufferToTexture {
                src_buffer,
                src_offset,
                src_bytes_per_row,
                dst_texture,
                dst_origin,
                size,
            });
        }
    }

    pub fn copy_from_texture_to_buffer(
        &mut self,
        src_texture: TextureId,
        src_origin: MtlOrigin,
        size: MtlSize,
        dst_buffer: BufferId,
        dst_offset: usize,
        dst_bytes_per_row: usize,
    ) {
        if !self.finished {
            self.ops.push(MtlBlitOp::CopyTextureToBuffer {
                src_texture,
                src_origin,
                size,
                dst_buffer,
                dst_offset,
                dst_bytes_per_row,
            });
        }
    }

    pub fn copy_from_buffer(
        &mut self,
        src_buffer: BufferId,
        src_offset: usize,
        dst_buffer: BufferId,
        dst_offset: usize,
        size: usize,
    ) {
        if !self.finished {
            self.ops.push(MtlBlitOp::CopyBufferToBuffer { src_buffer, src_offset, dst_buffer, dst_offset, size });
        }
    }

    pub fn fill_buffer(&mut self, buffer: BufferId, offset: usize, length: usize, value: u8) {
        if !self.finished {
            self.ops.push(MtlBlitOp::FillBuffer { buffer, offset, length, value });
        }
    }

    pub fn end_encoding(mut self) {
        self.flush();
    }

    fn flush(&mut self) {
        if !self.finished {
            self.finished = true;
            let ops = core::mem::take(&mut self.ops);
            self.cmd_buf.commands.push(MtlCommand::Blit(ops));
        }
    }
}

impl Drop for MtlBlitCommandEncoder<'_> {
    fn drop(&mut self) {
        self.flush();
    }
}

/// Software-executing `MTLDevice`.
#[derive(Clone, Debug)]
pub struct MtlDevice {
    pub name: String,
    pub last_viewport: Option<MtlViewport>,
    pub last_scissor: Option<MtlScissorRect>,
    next_id: u64,
    buffers: BTreeMap<BufferId, MtlBuffer>,
    textures: BTreeMap<TextureId, MtlTexture>,
    drawables: BTreeMap<DrawableId, MtlDrawable>,
    presented_log: Vec<DrawableId>,
}

impl Default for MtlDevice {
    fn default() -> Self {
        Self::new_software("Poly Software Metal Device")
    }
}

impl MtlDevice {
    pub fn new_software(name: &str) -> Self {
        Self {
            name: String::from(name),
            last_viewport: None,
            last_scissor: None,
            next_id: 1,
            buffers: BTreeMap::new(),
            textures: BTreeMap::new(),
            drawables: BTreeMap::new(),
            presented_log: Vec::new(),
        }
    }

    fn alloc_id(&mut self) -> u64 {
        let id = self.next_id;
        self.next_id = self.next_id.wrapping_add(1).max(1);
        id
    }

    pub fn new_command_queue(&mut self) -> MtlCommandQueue {
        MtlCommandQueue { id: QueueId(self.alloc_id()) }
    }

    pub fn new_buffer(&mut self, length: usize) -> BufferId {
        let id = BufferId(self.alloc_id());
        self.buffers.insert(id, MtlBuffer { id, label: None, data: vec![0u8; length] });
        id
    }

    pub fn new_buffer_with_bytes(&mut self, bytes: &[u8]) -> BufferId {
        let id = BufferId(self.alloc_id());
        self.buffers.insert(id, MtlBuffer { id, label: None, data: bytes.to_vec() });
        id
    }

    pub fn new_texture(&mut self, descriptor: TextureDescriptor) -> Option<TextureId> {
        let fmt = MtlPixelFormat::from_raw(descriptor.pixel_format);
        let bpp = fmt.bytes_per_pixel();
        if bpp == 0 || descriptor.width == 0 || descriptor.height == 0 {
            return None;
        }
        let len = (descriptor.width as usize).checked_mul(descriptor.height as usize)?.checked_mul(bpp)?;
        let id = TextureId(self.alloc_id());
        self.textures.insert(id, MtlTexture { id, descriptor, label: None, data: vec![0u8; len] });
        Some(id)
    }

    pub fn new_drawable(&mut self, texture: TextureId) -> Option<DrawableId> {
        if !self.textures.contains_key(&texture) {
            return None;
        }
        let id = DrawableId(self.alloc_id());
        self.drawables.insert(id, MtlDrawable { id, texture, presented: false });
        Some(id)
    }

    pub fn buffer(&self, id: BufferId) -> Option<&MtlBuffer> {
        self.buffers.get(&id)
    }

    pub fn buffer_mut(&mut self, id: BufferId) -> Option<&mut MtlBuffer> {
        self.buffers.get_mut(&id)
    }

    pub fn texture(&self, id: TextureId) -> Option<&MtlTexture> {
        self.textures.get(&id)
    }

    pub fn texture_mut(&mut self, id: TextureId) -> Option<&mut MtlTexture> {
        self.textures.get_mut(&id)
    }

    pub fn drawable(&self, id: DrawableId) -> Option<&MtlDrawable> {
        self.drawables.get(&id)
    }

    pub fn presented_drawables(&self) -> &[DrawableId] {
        &self.presented_log
    }

    pub fn execute(&mut self, cmd_buf: &MtlCommandBuffer) -> Result<(), MtlError> {
        for cmd in &cmd_buf.commands {
            match cmd {
                MtlCommand::RenderPass { descriptor, ops } => self.exec_render_pass(descriptor, ops)?,
                MtlCommand::Blit(ops) => {
                    for op in ops {
                        self.exec_blit_op(op)?;
                    }
                }
                MtlCommand::PresentDrawable(did) => {
                    let Some(drawable) = self.drawables.get_mut(did) else {
                        return Err(MtlError::InvalidDrawable);
                    };
                    drawable.presented = true;
                    self.presented_log.push(*did);
                }
            }
        }
        Ok(())
    }

    fn exec_render_pass(&mut self, desc: &MtlRenderPassDescriptor, ops: &[MtlRenderOp]) -> Result<(), MtlError> {
        // Metal loadAction = Clear clears each color attachment before encoded commands.
        for att in &desc.color_attachments {
            if att.load_action == MtlLoadAction::Clear
                && let Some(tid) = att.texture
            {
                let tex = self.textures.get_mut(&tid).ok_or(MtlError::InvalidTexture)?;
                if !tex.pixel_format().is_color_renderable() {
                    return Err(MtlError::UnsupportedPixelFormat);
                }
                if !tex.clear(att.clear_color) {
                    return Err(MtlError::UnsupportedPixelFormat);
                }
            }
        }

        let mut active_scissor: Option<MtlScissorRect> = None;
        for op in ops {
            match *op {
                MtlRenderOp::SetViewport(vp) => {
                    self.last_viewport = Some(vp);
                }
                MtlRenderOp::SetScissorRect(sc) => {
                    active_scissor = Some(sc);
                    self.last_scissor = Some(sc);
                }
                MtlRenderOp::FillScissor { attachment_index, color } => {
                    let Some(att) = desc.color_attachments.get(attachment_index) else {
                        return Err(MtlError::OutOfBounds);
                    };
                    let Some(tid) = att.texture else {
                        return Err(MtlError::InvalidTexture);
                    };
                    let tex = self.textures.get_mut(&tid).ok_or(MtlError::InvalidTexture)?;
                    let rect = active_scissor.unwrap_or_else(|| MtlScissorRect::new(0, 0, tex.width(), tex.height()));
                    if !tex.clear_rect(color, rect) {
                        return Err(MtlError::UnsupportedPixelFormat);
                    }
                }
            }
        }
        Ok(())
    }

    fn exec_blit_op(&mut self, op: &MtlBlitOp) -> Result<(), MtlError> {
        match *op {
            MtlBlitOp::CopyTextureToTexture { src, src_origin, size, dst, dst_origin } => {
                if size.depth != 1 || src_origin.z != 0 || dst_origin.z != 0 {
                    return Err(MtlError::OutOfBounds);
                }
                let src_tex = self.textures.get(&src).ok_or(MtlError::InvalidTexture)?;
                let src_fmt = src_tex.pixel_format();
                let src_bpp = src_fmt.bytes_per_pixel();
                let dst_fmt = self.textures.get(&dst).ok_or(MtlError::InvalidTexture)?.pixel_format();
                if src_bpp == 0 || dst_fmt.bytes_per_pixel() == 0 {
                    return Err(MtlError::UnsupportedPixelFormat);
                }
                let row_bytes = size.width.checked_mul(src_bpp).ok_or(MtlError::OutOfBounds)?;
                let mut staging = vec![0u8; row_bytes.checked_mul(size.height).ok_or(MtlError::OutOfBounds)?];
                if !src_tex.get_bytes(&mut staging, row_bytes, MtlRegion { origin: src_origin, size }, 0) {
                    return Err(MtlError::OutOfBounds);
                }
                // Swizzle R/B channels cleanly when copying between BGRA8 and RGBA8.
                let needs_rb_swap = matches!(
                    (src_fmt, dst_fmt),
                    (MtlPixelFormat::Bgra8Unorm, MtlPixelFormat::Rgba8Unorm)
                        | (MtlPixelFormat::Rgba8Unorm, MtlPixelFormat::Bgra8Unorm)
                );
                if src_fmt != dst_fmt && !needs_rb_swap {
                    return Err(MtlError::UnsupportedPixelFormat);
                }
                if needs_rb_swap {
                    for px in staging.chunks_exact_mut(4) {
                        px.swap(0, 2);
                    }
                }
                let dst_tex = self.textures.get_mut(&dst).ok_or(MtlError::InvalidTexture)?;
                if !dst_tex.replace_region(MtlRegion { origin: dst_origin, size }, 0, &staging, row_bytes) {
                    return Err(MtlError::OutOfBounds);
                }
                Ok(())
            }
            MtlBlitOp::CopyBufferToTexture {
                src_buffer,
                src_offset,
                src_bytes_per_row,
                dst_texture,
                dst_origin,
                size,
            } => {
                let buf = self.buffers.get(&src_buffer).ok_or(MtlError::InvalidBuffer)?;
                if src_offset > buf.data.len() {
                    return Err(MtlError::OutOfBounds);
                }
                let slice = buf.data[src_offset..].to_vec();
                let tex = self.textures.get_mut(&dst_texture).ok_or(MtlError::InvalidTexture)?;
                if !tex.replace_region(MtlRegion { origin: dst_origin, size }, 0, &slice, src_bytes_per_row) {
                    return Err(MtlError::OutOfBounds);
                }
                Ok(())
            }
            MtlBlitOp::CopyTextureToBuffer {
                src_texture,
                src_origin,
                size,
                dst_buffer,
                dst_offset,
                dst_bytes_per_row,
            } => {
                let tex = self.textures.get(&src_texture).ok_or(MtlError::InvalidTexture)?;
                let bpp = tex.bytes_per_pixel();
                let row_bytes = size.width.checked_mul(bpp).ok_or(MtlError::OutOfBounds)?;
                let needed = if size.height == 0 {
                    0
                } else {
                    (size.height - 1)
                        .checked_mul(dst_bytes_per_row)
                        .and_then(|n| n.checked_add(row_bytes))
                        .ok_or(MtlError::OutOfBounds)?
                };
                let mut staging = vec![0u8; needed];
                if !tex.get_bytes(&mut staging, dst_bytes_per_row, MtlRegion { origin: src_origin, size }, 0) {
                    return Err(MtlError::OutOfBounds);
                }
                let buf = self.buffers.get_mut(&dst_buffer).ok_or(MtlError::InvalidBuffer)?;
                if !buf.write_bytes(dst_offset, &staging) {
                    return Err(MtlError::OutOfBounds);
                }
                Ok(())
            }
            MtlBlitOp::CopyBufferToBuffer { src_buffer, src_offset, dst_buffer, dst_offset, size } => {
                let src = self.buffers.get(&src_buffer).ok_or(MtlError::InvalidBuffer)?;
                let mut staging = vec![0u8; size];
                if !src.read_bytes(src_offset, &mut staging) {
                    return Err(MtlError::OutOfBounds);
                }
                let dst = self.buffers.get_mut(&dst_buffer).ok_or(MtlError::InvalidBuffer)?;
                if !dst.write_bytes(dst_offset, &staging) {
                    return Err(MtlError::OutOfBounds);
                }
                Ok(())
            }
            MtlBlitOp::FillBuffer { buffer, offset, length, value } => {
                let buf = self.buffers.get_mut(&buffer).ok_or(MtlError::InvalidBuffer)?;
                let end = offset.checked_add(length).ok_or(MtlError::OutOfBounds)?;
                if end > buf.data.len() {
                    return Err(MtlError::OutOfBounds);
                }
                buf.data[offset..end].fill(value);
                Ok(())
            }
        }
    }
}

#[inline]
fn to_u8(v: f64) -> u8 {
    let c = if v < 0.0 || v.is_nan() {
        0.0
    } else if v > 1.0 {
        1.0
    } else {
        v
    };
    let scaled = c * 255.0 + 0.5;
    (scaled as i64).clamp(0, 255) as u8
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn texture_upload_clear_blit_copy_swizzle_and_present_pipeline() {
        let mut device = MtlDevice::default();
        let queue = device.new_command_queue();

        let src_desc = TextureDescriptor::texture_2d(MtlPixelFormat::Bgra8Unorm as u64, 4, 4, false);
        let dst_desc = TextureDescriptor::texture_2d(MtlPixelFormat::Rgba8Unorm as u64, 4, 4, false);
        let src_tex = device.new_texture(src_desc).unwrap();
        let dst_tex = device.new_texture(dst_desc).unwrap();
        let drawable = device.new_drawable(dst_tex).unwrap();

        // 1. Direct CPU upload via replace_region on BGRA8 texture (bright orange pixel at (1, 1)).
        let orange_bgra = [0u8, 128u8, 255u8, 255u8];
        assert!(device.texture_mut(src_tex).unwrap().replace_region(
            MtlRegion::make_2d(1, 1, 1, 1),
            0,
            &orange_bgra,
            4
        ));

        // Read back with get_bytes.
        let mut readback = [0u8; 4];
        assert!(device.texture(src_tex).unwrap().get_bytes(&mut readback, 4, MtlRegion::make_2d(1, 1, 1, 1), 0));
        assert_eq!(readback, orange_bgra);

        // 2. Command buffer: clear dst_tex via RenderPassDescriptor (loadAction = Clear),
        //    set viewport + scissor and fill a scissor rect, blit src->dst (swizzling BGRA->RGBA),
        //    copy dst->buffer, and present drawable.
        let readback_buf = device.new_buffer(4 * 4 * 4);
        let mut cmd = queue.command_buffer();
        {
            let rp = MtlRenderPassDescriptor::color_attachment_0(
                dst_tex,
                MtlLoadAction::Clear,
                MtlClearColor::new(0.0, 0.0, 1.0, 1.0),
            );
            let mut enc = cmd.render_command_encoder(rp);
            enc.set_viewport(MtlViewport::new(0.0, 0.0, 4.0, 4.0, 0.0, 1.0));
            enc.set_scissor_rect(MtlScissorRect::new(2, 2, 2, 2));
            enc.fill_scissor(0, MtlClearColor::new(0.0, 1.0, 0.0, 1.0));
            enc.end_encoding();
        }
        {
            let mut blit = cmd.blit_command_encoder();
            blit.copy_from_texture(
                src_tex,
                MtlOrigin::new(1, 1, 0),
                MtlSize::size_2d(1, 1),
                dst_tex,
                MtlOrigin::new(0, 0, 0),
            );
            blit.copy_from_texture_to_buffer(dst_tex, MtlOrigin::ZERO, MtlSize::size_2d(4, 4), readback_buf, 0, 16);
            blit.end_encoding();
        }
        cmd.present_drawable(drawable);
        cmd.commit(&mut device).unwrap();
        assert_eq!(cmd.status(), MtlCommandBufferStatus::Completed);

        // Verify cleared background (blue), scissor fill (green), swizzled blit (orange RGBA), and present.
        let dst = device.texture(dst_tex).unwrap();
        assert_eq!(dst.read_pixel_rgba8(0, 0), Some([255, 128, 0, 255])); // swizzled from BGRA
        assert_eq!(dst.read_pixel_rgba8(1, 0), Some([0, 0, 255, 255])); // render-pass clear blue
        assert_eq!(dst.read_pixel_rgba8(3, 3), Some([0, 255, 0, 255])); // scissor rect green

        let mut buf_px = [0u8; 4];
        assert!(device.buffer(readback_buf).unwrap().read_bytes(0, &mut buf_px));
        assert_eq!(buf_px, [255, 128, 0, 255]);
        assert!(device.drawable(drawable).unwrap().presented);
        assert_eq!(device.presented_drawables(), &[drawable]);
        assert_eq!(device.last_viewport, Some(MtlViewport::new(0.0, 0.0, 4.0, 4.0, 0.0, 1.0)));
        assert_eq!(device.last_scissor, Some(MtlScissorRect::new(2, 2, 2, 2)));
    }

    #[test]
    fn blit_buffer_to_texture_and_buffer_to_buffer_roundtrip() {
        let mut device = MtlDevice::default();
        let queue = device.new_command_queue();

        let src_buf = device.new_buffer_with_bytes(&[10, 20, 30, 255, 40, 50, 60, 255]);
        let dst_buf = device.new_buffer(8);
        let tex =
            device.new_texture(TextureDescriptor::texture_2d(MtlPixelFormat::Rgba8Unorm as u64, 2, 1, false)).unwrap();

        let mut cmd = queue.command_buffer();
        {
            let mut blit = cmd.blit_command_encoder();
            blit.copy_from_buffer_to_texture(src_buf, 0, 8, MtlSize::size_2d(2, 1), tex, MtlOrigin::ZERO);
            blit.copy_from_buffer(src_buf, 4, dst_buf, 0, 4);
            blit.fill_buffer(dst_buf, 4, 4, 0xAA);
            blit.end_encoding();
        }
        cmd.commit(&mut device).unwrap();

        assert_eq!(device.texture(tex).unwrap().read_pixel_rgba8(0, 0), Some([10, 20, 30, 255]));
        assert_eq!(device.texture(tex).unwrap().read_pixel_rgba8(1, 0), Some([40, 50, 60, 255]));
        assert_eq!(device.buffer(dst_buf).unwrap().contents(), &[40, 50, 60, 255, 0xAA, 0xAA, 0xAA, 0xAA]);
    }
}
