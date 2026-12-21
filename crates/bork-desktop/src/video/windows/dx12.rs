//! Media Foundation 持有解码纹理并可复用数组中的切片。只在 GPU 上复制有效区域，
//! 让解码器能立即回收样本，界面也能一直保留最近一帧。
use crate::video::{
    Crop,
    gpu::{Surface, Target},
};
use eframe::wgpu::{self, hal::api::Dx12};
use std::sync::Arc;
use windows::Win32::{
    Foundation::{E_NOINTERFACE, GENERIC_ALL},
    Graphics::{
        Direct3D11::*,
        Direct3D11on12::*,
        Direct3D12::*,
        Dxgi::{
            Common::{DXGI_FORMAT_NV12, DXGI_SAMPLE_DESC},
            CreateDXGIFactory1, IDXGIAdapter, IDXGIFactory4,
        },
    },
    Media::MediaFoundation::{IMFDXGIBuffer, IMFSample, MF_E_INVALIDMEDIATYPE},
};
use windows::core::{Interface, Owned, Result};

pub(super) fn adapter(target: &Target) -> Result<IDXGIAdapter> {
    unsafe {
        let device = target.device.as_hal::<Dx12>().ok_or(E_NOINTERFACE)?;
        CreateDXGIFactory1::<IDXGIFactory4>()?
            .EnumAdapterByLuid(device.raw_device().GetAdapterLuid())
    }
}

pub(super) struct Output {
    target: Target,
    bridge: Bridge,
    slots: Vec<Slot>,
}

enum Bridge {
    Wrapped(ID3D11On12Device, ID3D11DeviceContext),
    Native(Native),
}

struct Native {
    device: ID3D11Device5,
    context: ID3D11DeviceContext4,
    queue: ID3D12CommandQueue,
    fence11: ID3D11Fence,
    fence12: ID3D12Fence,
    value: u64,
}

impl Bridge {
    // Arc 只能保证界面已经提交命令。原生 D3D11 使用另一条队列，复用前还要等 GPU 读完。
    fn acquire(&mut self, destination: &ID3D11Resource) -> Result<&ID3D11DeviceContext> {
        unsafe {
            match self {
                Self::Wrapped(device, context) => {
                    device.AcquireWrappedResources(&[Some(destination.clone())]);
                    Ok(context)
                }
                Self::Native(n) => {
                    n.value += 1;
                    n.queue.Signal(&n.fence12, n.value)?;
                    n.context.Wait(&n.fence11, n.value)?;
                    Ok(&n.context)
                }
            }
        }
    }

    fn release(&mut self, destination: &ID3D11Resource) -> Result<()> {
        unsafe {
            match self {
                Self::Wrapped(device, context) => {
                    device.ReleaseWrappedResources(&[Some(destination.clone())]);
                    context.Flush();
                    Ok(())
                }
                Self::Native(n) => {
                    // 同一条共享 fence 交替标记读完和写完。先提交信号，再让渲染队列等待。
                    n.value += 1;
                    n.context.Signal(&n.fence11, n.value)?;
                    n.context.Flush();
                    n.queue.Wait(&n.fence12, n.value)
                }
            }
        }
    }
}

struct Slot {
    destination: ID3D11Resource,
    surface: Arc<Surface>,
}

impl Output {
    pub fn open(target: &Target) -> Result<(ID3D11Device, Self)> {
        unsafe {
            let device = target.device.as_hal::<Dx12>().ok_or(E_NOINTERFACE)?;
            let mut decoder = None;
            let mut context = None;
            D3D11On12CreateDevice(
                device.raw_device(),
                (D3D11_CREATE_DEVICE_VIDEO_SUPPORT | D3D11_CREATE_DEVICE_BGRA_SUPPORT).0,
                None,
                Some(&[Some(device.raw_queue().cast()?)]),
                0,
                Some(&mut decoder),
                Some(&mut context),
                None,
            )?;
            let decoder = decoder.ok_or(E_NOINTERFACE)?;
            let output = Self {
                target: target.clone(),
                bridge: Bridge::Wrapped(decoder.cast()?, context.ok_or(E_NOINTERFACE)?),
                slots: Vec::new(),
            };
            Ok((decoder, output))
        }
    }

    pub fn native(target: &Target, decoder: &ID3D11Device) -> Result<Self> {
        let device = decoder.cast::<ID3D11Device5>()?;
        unsafe {
            let render = target.device.as_hal::<Dx12>().ok_or(E_NOINTERFACE)?;
            let d12 = render.raw_device();
            let fence12: ID3D12Fence = d12.CreateFence(0, D3D12_FENCE_FLAG_SHARED)?;
            let handle = Owned::new(d12.CreateSharedHandle(&fence12, None, GENERIC_ALL.0, None)?);
            let mut fence11 = None;
            device.OpenSharedFence(*handle, &mut fence11)?;
            let bridge = Bridge::Native(Native {
                context: device.GetImmediateContext()?.cast()?,
                device,
                queue: render.raw_queue().clone(),
                fence11: fence11.ok_or(E_NOINTERFACE)?,
                fence12,
                value: 0,
            });
            Ok(Self {
                target: target.clone(),
                bridge,
                slots: Vec::new(),
            })
        }
    }

    pub fn copy(&mut self, sample: &IMFSample, crop: &Crop) -> Result<Arc<Surface>> {
        let mut source = std::ptr::null_mut();
        let mut desc = D3D11_TEXTURE2D_DESC::default();
        unsafe {
            let buffer: IMFDXGIBuffer = sample.GetBufferByIndex(0)?.cast()?;
            buffer.GetResource(&ID3D11Texture2D::IID, &mut source)?;
            // GetResource 成功后将一个拥有引用的 ID3D11Texture2D 交给调用方。
            let source = ID3D11Texture2D::from_raw(source);
            source.GetDesc(&mut desc);
            let region = D3D11_BOX {
                left: crop.left as u32,
                top: crop.top as u32,
                right: (crop.left + crop.width) as u32,
                bottom: (crop.top + crop.height) as u32,
                front: 0,
                back: 1,
            };
            if desc.Format != DXGI_FORMAT_NV12
                || region.right > desc.Width
                || region.bottom > desc.Height
            {
                return Err(MF_E_INVALIDMEDIATYPE.into());
            }
            let index = buffer.GetSubresourceIndex()?;
            let i = self.slot(crop.width as u32, crop.height as u32)?;
            let slot = &self.slots[i];
            // CopySubresourceRegion 不返回错误。解码器若改用自己的设备，交给像素上传路径。
            if source.GetDevice()? != slot.destination.GetDevice()? {
                return Err(MF_E_INVALIDMEDIATYPE.into());
            }
            let context = self.bridge.acquire(&slot.destination)?;
            context.CopySubresourceRegion(
                &slot.destination,
                0,
                0,
                0,
                0,
                &source,
                index,
                Some(&region),
            );
            self.bridge.release(&slot.destination)?;
            Ok(slot.surface.clone())
        }
    }

    fn slot(&mut self, w: u32, h: u32) -> Result<usize> {
        self.slots.retain(|slot| slot.surface.size() == (w, h));
        // 每次只保留界面正在显示的画面、待领取的最新画面和正在写入的画面。
        if let Some(index) = self
            .slots
            .iter()
            .position(|slot| Arc::strong_count(&slot.surface) == 1)
        {
            return Ok(index);
        }
        let slot = Slot::new(&self.target, &self.bridge, w, h)?;
        self.slots.push(slot);
        Ok(self.slots.len() - 1)
    }
}

impl Slot {
    fn new(target: &Target, bridge: &Bridge, w: u32, h: u32) -> Result<Self> {
        let device = unsafe {
            target
                .device
                .as_hal::<Dx12>()
                .ok_or(E_NOINTERFACE)?
                .raw_device()
                .clone()
        };
        let resource = Self::texture(&device, bridge, w, h)?;
        unsafe {
            let (destination, initial) = match bridge {
                Bridge::Wrapped(bridge, _) => {
                    let mut destination = None::<ID3D11Resource>;
                    bridge.CreateWrappedResource(
                        &resource,
                        &D3D11_RESOURCE_FLAGS::default(),
                        D3D12_RESOURCE_STATE_ALL_SHADER_RESOURCE,
                        D3D12_RESOURCE_STATE_ALL_SHADER_RESOURCE,
                        &mut destination,
                    )?;
                    let destination = destination.ok_or(E_NOINTERFACE)?;
                    // 新包装的资源已归 D3D11 持有。首次复制前先归还。
                    bridge.ReleaseWrappedResources(&[Some(destination.clone())]);
                    (destination, wgpu::TextureUses::RESOURCE)
                }
                Bridge::Native(n) => {
                    // 共享纹理从 COMMON 开始。队列执行结束后自动回到 COMMON，再次采样时自动提升。
                    let handle = Owned::new(device.CreateSharedHandle(
                        &resource,
                        None,
                        GENERIC_ALL.0,
                        None,
                    )?);
                    let destination: ID3D11Resource = n.device.OpenSharedResource1(*handle)?;
                    (destination, wgpu::TextureUses::UNINITIALIZED)
                }
            };
            let texture = import(&target.device, resource, w, h, initial);
            let surface = Surface::bind(target, texture, None);
            Ok(Self {
                destination,
                surface: Arc::new(surface),
            })
        }
    }

    fn texture(device: &ID3D12Device, bridge: &Bridge, w: u32, h: u32) -> Result<ID3D12Resource> {
        let (heap_flags, flags, state) = match bridge {
            Bridge::Wrapped(..) => (
                D3D12_HEAP_FLAG_NONE,
                D3D12_RESOURCE_FLAG_NONE,
                D3D12_RESOURCE_STATE_ALL_SHADER_RESOURCE,
            ),
            // 即使仅复制和采样，部分 D3D11 驱动也要求共享 NV12 纹理可作为渲染目标。
            Bridge::Native(_) => (
                D3D12_HEAP_FLAG_SHARED,
                D3D12_RESOURCE_FLAG_ALLOW_SIMULTANEOUS_ACCESS
                    | D3D12_RESOURCE_FLAG_ALLOW_RENDER_TARGET,
                D3D12_RESOURCE_STATE_COMMON,
            ),
        };
        let desc = D3D12_RESOURCE_DESC {
            Dimension: D3D12_RESOURCE_DIMENSION_TEXTURE2D,
            Width: w.into(),
            Height: h,
            DepthOrArraySize: 1,
            MipLevels: 1,
            Format: DXGI_FORMAT_NV12,
            Flags: flags,
            SampleDesc: DXGI_SAMPLE_DESC {
                Count: 1,
                Quality: 0,
            },
            ..Default::default()
        };
        let heap = D3D12_HEAP_PROPERTIES {
            Type: D3D12_HEAP_TYPE_DEFAULT,
            ..Default::default()
        };
        let mut resource = None;
        unsafe {
            device.CreateCommittedResource(&heap, heap_flags, &desc, state, None, &mut resource)?;
        }
        resource.ok_or_else(|| E_NOINTERFACE.into())
    }
}

// 资源由渲染设备创建。D3D11 写完有效区域，并安排好队列同步后才允许 wgpu 采样。
unsafe fn import(
    device: &wgpu::Device,
    resource: ID3D12Resource,
    width: u32,
    height: u32,
    initial: wgpu::TextureUses,
) -> wgpu::Texture {
    let size = wgpu::Extent3d {
        width,
        height,
        depth_or_array_layers: 1,
    };
    let format = wgpu::TextureFormat::NV12;
    let dimension = wgpu::TextureDimension::D2;
    let desc = wgpu::TextureDescriptor {
        label: Some("Bork NV12"),
        size,
        format,
        dimension,
        mip_level_count: 1,
        sample_count: 1,
        usage: wgpu::TextureUsages::TEXTURE_BINDING,
        view_formats: &[],
    };
    unsafe {
        let raw =
            wgpu::hal::dx12::Device::texture_from_raw(resource, format, dimension, size, 1, 1);
        device.create_texture_from_hal::<Dx12>(raw, &desc, initial)
    }
}
