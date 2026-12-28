//! Direct3D 11 device, swap chains and the shader pass for pictures and colour controls.

use anyhow::{Context, Result, bail};
use lu_core::{Rect, color::ColorMatrix, fit::Placement};
use std::cell::OnceCell;
use windows::{
    Win32::{
        Foundation::{HMODULE, HWND},
        Graphics::{
            Direct3D::{
                D3D_DRIVER_TYPE, D3D_DRIVER_TYPE_HARDWARE, D3D_DRIVER_TYPE_WARP,
                D3D_FEATURE_LEVEL_10_0, D3D_FEATURE_LEVEL_10_1, D3D_FEATURE_LEVEL_11_0,
                D3D_PRIMITIVE_TOPOLOGY_TRIANGLELIST,
                Fxc::{D3DCOMPILE_OPTIMIZATION_LEVEL3, D3DCompile},
                ID3DBlob,
            },
            Direct3D11::*,
            DirectComposition::{
                DCompositionCreateDevice, IDCompositionDevice, IDCompositionTarget,
                IDCompositionVisual,
            },
            Dxgi::{
                Common::{
                    DXGI_ALPHA_MODE_IGNORE, DXGI_FORMAT, DXGI_FORMAT_B8G8R8A8_UNORM,
                    DXGI_FORMAT_R8G8B8A8_UNORM, DXGI_SAMPLE_DESC,
                },
                DXGI_ERROR_DEVICE_HUNG, DXGI_ERROR_DEVICE_REMOVED, DXGI_ERROR_DEVICE_RESET,
                DXGI_MWA_NO_ALT_ENTER, DXGI_PRESENT, DXGI_SCALING_STRETCH, DXGI_SWAP_CHAIN_DESC1,
                DXGI_SWAP_EFFECT_FLIP_DISCARD, DXGI_USAGE_RENDER_TARGET_OUTPUT, IDXGIDevice,
                IDXGIDevice1, IDXGIDevice3, IDXGIFactory2, IDXGISwapChain1,
            },
        },
        UI::WindowsAndMessaging::{GWL_EXSTYLE, GetWindowLongPtrW, WS_EX_NOREDIRECTIONBITMAP},
    },
    core::{Interface, PCSTR, s},
};

pub struct Gpu {
    pub device: ID3D11Device,
    pub context: ID3D11DeviceContext,
    factory: IDXGIFactory2,
    pipeline: OnceCell<Pipeline>,
}

/// Created on first use: videos without colour changes never need it.
struct Pipeline {
    vertex: ID3D11VertexShader,
    pixel: ID3D11PixelShader,
    constants: ID3D11Buffer,
    linear: ID3D11SamplerState,
    nearest: ID3D11SamplerState,
}

#[repr(C, align(16))]
struct Constants {
    rows: [[f32; 4]; 3],
    area: [f32; 4],
    params: [f32; 4],
}

/// The graphics card was reset, updated or unplugged. Everything has to be created again.
pub fn is_device_lost(error: &anyhow::Error) -> bool {
    error
        .chain()
        .filter_map(|e| e.downcast_ref::<windows::core::Error>())
        .any(|e| {
            [
                DXGI_ERROR_DEVICE_REMOVED,
                DXGI_ERROR_DEVICE_RESET,
                DXGI_ERROR_DEVICE_HUNG,
            ]
            .contains(&e.code())
        })
}

impl Gpu {
    /// Without `video` the driver cannot decode and Media Foundation uses the CPU.
    pub fn new(video: bool) -> Result<Self> {
        let hardware = if video {
            Self::create(D3D_DRIVER_TYPE_HARDWARE, D3D11_CREATE_DEVICE_VIDEO_SUPPORT)
        } else {
            Self::create(D3D_DRIVER_TYPE_HARDWARE, D3D11_CREATE_DEVICE_FLAG(0))
        };
        let (device, context) = hardware
            .or_else(|_| Self::create(D3D_DRIVER_TYPE_HARDWARE, D3D11_CREATE_DEVICE_FLAG(0)))
            .or_else(|_| {
                log::warn!("no usable graphics card, rendering in software");
                Self::create(D3D_DRIVER_TYPE_WARP, D3D11_CREATE_DEVICE_FLAG(0))
            })
            .context("Direct3D 11")?;
        unsafe {
            // Media Foundation uses the device from its own threads.
            let _ = device
                .cast::<ID3D11Multithread>()?
                .SetMultithreadProtected(true);
            let dxgi: IDXGIDevice1 = device.cast()?;
            dxgi.SetMaximumFrameLatency(1)?;
            let factory = dxgi.GetAdapter()?.GetParent()?;
            Ok(Self {
                device,
                context,
                factory,
                pipeline: OnceCell::new(),
            })
        }
    }

    fn create(
        kind: D3D_DRIVER_TYPE,
        extra: D3D11_CREATE_DEVICE_FLAG,
    ) -> windows::core::Result<(ID3D11Device, ID3D11DeviceContext)> {
        let (mut device, mut context) = (None, None);
        let levels = [
            D3D_FEATURE_LEVEL_11_0,
            D3D_FEATURE_LEVEL_10_1,
            D3D_FEATURE_LEVEL_10_0,
        ];
        unsafe {
            D3D11CreateDevice(
                None,
                kind,
                HMODULE::default(),
                D3D11_CREATE_DEVICE_BGRA_SUPPORT | extra,
                Some(&levels),
                D3D11_SDK_VERSION,
                Some(&mut device),
                None,
                Some(&mut context),
            )?;
        }
        device.zip(context).ok_or_else(windows::core::Error::empty)
    }

    /// Gives memory back while nobody is watching.
    pub fn trim(&self) {
        unsafe {
            self.context.ClearState();
            self.context.Flush();
            if let Ok(device) = self.device.cast::<IDXGIDevice3>() {
                device.Trim();
            }
        }
    }

    fn pipeline(&self) -> Result<&Pipeline> {
        if self.pipeline.get().is_none() {
            let _ = self
                .pipeline
                .set(Pipeline::new(&self.device).context("shader")?);
        }
        self.pipeline.get().context("shader")
    }

    pub fn texture(&self, size: (u32, u32), use_: TextureUse) -> Result<ID3D11Texture2D> {
        let (format, bind, usage, cpu) = match use_ {
            TextureUse::Target => (
                DXGI_FORMAT_B8G8R8A8_UNORM,
                D3D11_BIND_RENDER_TARGET | D3D11_BIND_SHADER_RESOURCE,
                D3D11_USAGE_DEFAULT,
                0,
            ),
            TextureUse::Picture => (
                DXGI_FORMAT_R8G8B8A8_UNORM,
                D3D11_BIND_SHADER_RESOURCE,
                D3D11_USAGE_DEFAULT,
                0,
            ),
            TextureUse::Readback => (
                DXGI_FORMAT_B8G8R8A8_UNORM,
                D3D11_BIND_FLAG(0),
                D3D11_USAGE_STAGING,
                D3D11_CPU_ACCESS_READ.0,
            ),
        };
        let desc = D3D11_TEXTURE2D_DESC {
            Width: size.0,
            Height: size.1,
            MipLevels: 1,
            ArraySize: 1,
            Format: format,
            SampleDesc: DXGI_SAMPLE_DESC {
                Count: 1,
                Quality: 0,
            },
            Usage: usage,
            BindFlags: bind.0 as u32,
            CPUAccessFlags: cpu as u32,
            MiscFlags: 0,
        };
        let mut texture = None;
        unsafe { self.device.CreateTexture2D(&desc, None, Some(&mut texture)) }
            .with_context(|| format!("texture {}x{}", size.0, size.1))?;
        texture.context("texture")
    }

    /// Replaces the content of a `Picture` texture with RGBA pixels.
    pub fn upload(&self, texture: &ID3D11Texture2D, rgba: &[u8], size: (u32, u32)) {
        debug_assert_eq!(rgba.len(), size.0 as usize * size.1 as usize * 4);
        unsafe {
            self.context
                .UpdateSubresource(texture, 0, None, rgba.as_ptr().cast(), size.0 * 4, 0);
        }
    }

    pub fn view(&self, texture: &ID3D11Texture2D) -> Result<ID3D11ShaderResourceView> {
        let mut view = None;
        unsafe {
            self.device
                .CreateShaderResourceView(texture, None, Some(&mut view))
        }?;
        view.context("shader view")
    }

    /// Draws `source` onto `target`.
    pub fn draw(
        &self,
        source: &ID3D11ShaderResourceView,
        target: &ID3D11Texture2D,
        placement: &Placement,
        color: &ColorMatrix,
        nearest: bool,
    ) -> Result<()> {
        let p = self.pipeline()?;
        let constants = Constants {
            rows: color.rows,
            area: [
                placement.left,
                placement.top,
                placement.right,
                placement.bottom,
            ],
            params: [color.inv_gamma, 0.0, 0.0, 0.0],
        };
        let Rect { x, y, w, h } = placement.dst;
        let viewport = D3D11_VIEWPORT {
            TopLeftX: x as f32,
            TopLeftY: y as f32,
            Width: w as f32,
            Height: h as f32,
            MinDepth: 0.0,
            MaxDepth: 1.0,
        };
        let c = &self.context;
        unsafe {
            let mut view = None;
            self.device
                .CreateRenderTargetView(target, None, Some(&mut view))?;
            let view = view.context("target view")?;
            c.UpdateSubresource(&p.constants, 0, None, (&raw const constants).cast(), 0, 0);
            c.ClearRenderTargetView(&view, &[0.0, 0.0, 0.0, 1.0]);
            c.OMSetRenderTargets(Some(&[Some(view)]), None);
            c.RSSetViewports(Some(&[viewport]));
            c.IASetPrimitiveTopology(D3D_PRIMITIVE_TOPOLOGY_TRIANGLELIST);
            c.VSSetShader(&p.vertex, None);
            c.PSSetShader(&p.pixel, None);
            let buffers = [Some(p.constants.clone())];
            c.VSSetConstantBuffers(0, Some(&buffers));
            c.PSSetConstantBuffers(0, Some(&buffers));
            c.PSSetShaderResources(0, Some(&[Some(source.clone())]));
            let sampler = if nearest { &p.nearest } else { &p.linear };
            c.PSSetSamplers(0, Some(&[Some(sampler.clone())]));
            c.Draw(3, 0);
            // The source may be the target of the next pass.
            c.PSSetShaderResources(0, Some(&[None]));
            c.OMSetRenderTargets(None, None);
        }
        Ok(())
    }

    /// Reads a `Target` texture back and saves it, format by file extension.
    pub fn save(
        &self,
        texture: &ID3D11Texture2D,
        size: (u32, u32),
        path: &std::path::Path,
    ) -> Result<()> {
        let staging = self.texture(size, TextureUse::Readback)?;
        let mut pixels = Vec::with_capacity(size.0 as usize * size.1 as usize * 3);
        unsafe {
            self.context.CopyResource(&staging, texture);
            let mut map = D3D11_MAPPED_SUBRESOURCE::default();
            self.context
                .Map(&staging, 0, D3D11_MAP_READ, 0, Some(&mut map))?;
            for y in 0..size.1 as usize {
                let row = std::slice::from_raw_parts(
                    map.pData.cast::<u8>().add(y * map.RowPitch as usize),
                    size.0 as usize * 4,
                );
                pixels.extend(
                    row.as_chunks::<4>()
                        .0
                        .iter()
                        .flat_map(|p| [p[2], p[1], p[0]]),
                );
            }
            self.context.Unmap(&staging, 0);
        }
        let image = image::RgbImage::from_raw(size.0, size.1, pixels).context("screenshot")?;
        image.save(path).with_context(|| path.display().to_string())
    }
}

#[derive(Copy, Clone)]
pub enum TextureUse {
    Target,
    Picture,
    Readback,
}

fn compile(entry: PCSTR, target: PCSTR) -> Result<Vec<u8>> {
    const SOURCE: &str = include_str!("shader.hlsl");
    let (mut code, mut errors): (Option<ID3DBlob>, Option<ID3DBlob>) = (None, None);
    let bytes = |blob: &ID3DBlob| unsafe {
        std::slice::from_raw_parts(blob.GetBufferPointer().cast::<u8>(), blob.GetBufferSize())
            .to_vec()
    };
    let result = unsafe {
        D3DCompile(
            SOURCE.as_ptr().cast(),
            SOURCE.len(),
            None,
            None,
            None,
            entry,
            target,
            D3DCOMPILE_OPTIMIZATION_LEVEL3,
            0,
            &mut code,
            Some(&mut errors),
        )
    };
    match (result, code) {
        (Ok(()), Some(code)) => Ok(bytes(&code)),
        (e, _) => {
            let text = errors.as_ref().map(bytes).unwrap_or_default();
            bail!("{e:?}: {}", String::from_utf8_lossy(&text))
        }
    }
}

impl Pipeline {
    fn new(device: &ID3D11Device) -> Result<Self> {
        let vs = compile(s!("vs"), s!("vs_4_0"))?;
        let ps = compile(s!("ps"), s!("ps_4_0"))?;
        let sampler = |filter| -> Result<ID3D11SamplerState> {
            let desc = D3D11_SAMPLER_DESC {
                Filter: filter,
                AddressU: D3D11_TEXTURE_ADDRESS_CLAMP,
                AddressV: D3D11_TEXTURE_ADDRESS_CLAMP,
                AddressW: D3D11_TEXTURE_ADDRESS_CLAMP,
                MaxLOD: f32::MAX,
                ..Default::default()
            };
            let mut state = None;
            unsafe { device.CreateSamplerState(&desc, Some(&mut state)) }?;
            state.context("sampler")
        };
        let desc = D3D11_BUFFER_DESC {
            ByteWidth: size_of::<Constants>() as u32,
            Usage: D3D11_USAGE_DEFAULT,
            BindFlags: D3D11_BIND_CONSTANT_BUFFER.0 as u32,
            ..Default::default()
        };
        let (mut vertex, mut pixel, mut constants) = (None, None, None);
        unsafe {
            device.CreateVertexShader(&vs, None, Some(&mut vertex))?;
            device.CreatePixelShader(&ps, None, Some(&mut pixel))?;
            device.CreateBuffer(&desc, None, Some(&mut constants))?;
        }
        Ok(Self {
            vertex: vertex.context("vertex shader")?,
            pixel: pixel.context("pixel shader")?,
            constants: constants.context("constants")?,
            linear: sampler(D3D11_FILTER_MIN_MAG_MIP_LINEAR)?,
            nearest: sampler(D3D11_FILTER_MIN_MAG_MIP_POINT)?,
        })
    }
}

/// Swap chain of one window.
pub struct Output {
    pub size: (u32, u32),
    chain: IDXGISwapChain1,
    /// Keeps the connection between swap chain and window.
    _composition: Option<(
        IDCompositionDevice,
        IDCompositionTarget,
        IDCompositionVisual,
    )>,
}

/// Hands the swap chain straight to the window manager, the window itself has no surface.
fn compose(
    gpu: &Gpu,
    hwnd: HWND,
    chain: &IDXGISwapChain1,
) -> windows::core::Result<(
    IDCompositionDevice,
    IDCompositionTarget,
    IDCompositionVisual,
)> {
    unsafe {
        let device: IDCompositionDevice =
            DCompositionCreateDevice(&gpu.device.cast::<IDXGIDevice>()?)?;
        let target = device.CreateTargetForHwnd(hwnd, true)?;
        let visual = device.CreateVisual()?;
        visual.SetContent(chain)?;
        target.SetRoot(&visual)?;
        device.Commit()?;
        Ok((device, target, visual))
    }
}

const FORMAT: DXGI_FORMAT = DXGI_FORMAT_B8G8R8A8_UNORM;

impl Output {
    pub fn new(gpu: &Gpu, hwnd: HWND, size: (u32, u32)) -> Result<Self> {
        let desc = DXGI_SWAP_CHAIN_DESC1 {
            Width: size.0.max(1),
            Height: size.1.max(1),
            Format: FORMAT,
            SampleDesc: DXGI_SAMPLE_DESC {
                Count: 1,
                Quality: 0,
            },
            BufferUsage: DXGI_USAGE_RENDER_TARGET_OUTPUT,
            BufferCount: 2,
            Scaling: DXGI_SCALING_STRETCH,
            SwapEffect: DXGI_SWAP_EFFECT_FLIP_DISCARD,
            AlphaMode: DXGI_ALPHA_MODE_IGNORE,
            ..Default::default()
        };
        let style = unsafe { GetWindowLongPtrW(hwnd, GWL_EXSTYLE) } as u32;
        if style & WS_EX_NOREDIRECTIONBITMAP.0 != 0 {
            let chain = unsafe {
                gpu.factory
                    .CreateSwapChainForComposition(&gpu.device, &desc, None)
            }
            .context("swap chain")?;
            return Ok(Self {
                size: (desc.Width, desc.Height),
                _composition: Some(compose(gpu, hwnd, &chain).context("DirectComposition")?),
                chain,
            });
        }
        let chain = unsafe {
            let _ = gpu
                .factory
                .MakeWindowAssociation(hwnd, DXGI_MWA_NO_ALT_ENTER);
            gpu.factory
                .CreateSwapChainForHwnd(&gpu.device, hwnd, &desc, None, None)
        }
        .context("swap chain")?;
        Ok(Self {
            size: (desc.Width, desc.Height),
            chain,
            _composition: None,
        })
    }

    pub fn resize(&mut self, gpu: &Gpu, size: (u32, u32)) -> Result<()> {
        let size = (size.0.max(1), size.1.max(1));
        if size != self.size {
            unsafe {
                gpu.context.ClearState();
                self.chain
                    .ResizeBuffers(0, size.0, size.1, FORMAT, Default::default())?;
            }
            self.size = size;
        }
        Ok(())
    }

    pub fn buffer(&self) -> Result<ID3D11Texture2D> {
        Ok(unsafe { self.chain.GetBuffer(0) }?)
    }

    pub fn present(&self) -> Result<()> {
        // Success codes like "occluded" are fine.
        Ok(unsafe { self.chain.Present(1, DXGI_PRESENT(0)) }.ok()?)
    }
}
