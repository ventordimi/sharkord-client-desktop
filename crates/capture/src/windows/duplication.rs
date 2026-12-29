//! One monitor through DXGI desktop duplication: the composed picture right
//! from the graphics card, games included, without any border.

use super::canvas::Canvas;
use super::Area;
use windows::core::Interface;
use windows::Win32::Foundation::HMODULE;
use windows::Win32::Graphics::Direct3D::D3D_DRIVER_TYPE_UNKNOWN;
use windows::Win32::Graphics::Direct3D11::{
    D3D11CreateDevice, ID3D11Device, ID3D11DeviceContext, ID3D11Texture2D, D3D11_CPU_ACCESS_READ,
    D3D11_CREATE_DEVICE_BGRA_SUPPORT, D3D11_MAPPED_SUBRESOURCE, D3D11_MAP_READ, D3D11_SDK_VERSION,
    D3D11_TEXTURE2D_DESC, D3D11_USAGE_STAGING,
};
use windows::Win32::Graphics::Dxgi::Common::{
    DXGI_FORMAT_B8G8R8A8_UNORM, DXGI_MODE_ROTATION_IDENTITY, DXGI_MODE_ROTATION_UNSPECIFIED,
};
use windows::Win32::Graphics::Dxgi::{
    CreateDXGIFactory1, IDXGIAdapter1, IDXGIFactory1, IDXGIOutput1, IDXGIOutputDuplication, IDXGIResource,
    DXGI_ERROR_WAIT_TIMEOUT, DXGI_OUTDUPL_FRAME_INFO,
};
use windows::Win32::Graphics::Gdi::HMONITOR;

/// A fresh duplication delivers the whole desktop once, which can take a moment.
const FIRST_FRAME_WAIT_MS: u32 = 250;

pub struct Duplication {
    device: ID3D11Device,
    context: ID3D11DeviceContext,
    output: IDXGIOutputDuplication,
    /// The last desktop picture, readable by the processor.
    copy: Option<ID3D11Texture2D>,
    area: Area,
}

fn find_output(monitor: HMONITOR) -> windows::core::Result<Option<(IDXGIAdapter1, IDXGIOutput1, Area)>> {
    unsafe {
        let factory: IDXGIFactory1 = CreateDXGIFactory1()?;
        let mut adapter_index = 0;

        while let Ok(adapter) = factory.EnumAdapters1(adapter_index) {
            let mut output_index = 0;

            while let Ok(output) = adapter.EnumOutputs(output_index) {
                let description = output.GetDesc()?;

                if description.Monitor == monitor {
                    let is_upright = matches!(
                        description.Rotation,
                        DXGI_MODE_ROTATION_IDENTITY | DXGI_MODE_ROTATION_UNSPECIFIED
                    );

                    // a turned monitor is delivered lying on its side, GDI takes over there
                    if !is_upright {
                        return Ok(None);
                    }

                    return Ok(Some((
                        adapter,
                        output.cast()?,
                        description.DesktopCoordinates.into(),
                    )));
                }

                output_index += 1;
            }

            adapter_index += 1;
        }
    }

    Ok(None)
}

impl Duplication {
    pub fn open(monitor: HMONITOR) -> Result<Duplication, String> {
        let describe = |error: windows::core::Error| format!("desktop duplication: {error}");
        let (adapter, output, area) = find_output(monitor)
            .map_err(describe)?
            .ok_or("desktop duplication: not for this monitor")?;
        let mut device = None;
        let mut context = None;

        let output = unsafe {
            D3D11CreateDevice(
                &adapter,
                D3D_DRIVER_TYPE_UNKNOWN,
                HMODULE::default(),
                D3D11_CREATE_DEVICE_BGRA_SUPPORT,
                None,
                D3D11_SDK_VERSION,
                Some(&mut device),
                None,
                Some(&mut context),
            )
            .map_err(describe)?;

            output
                .DuplicateOutput(device.as_ref().ok_or("desktop duplication: no device")?)
                .map_err(describe)?
        };
        let (Some(device), Some(context)) = (device, context) else {
            return Err("desktop duplication: no device".into());
        };

        Ok(Duplication {
            device,
            context,
            output,
            copy: None,
            area,
        })
    }

    pub fn area(&self) -> Area {
        self.area
    }

    /// Takes over what changed on the desktop and says whether anything did.
    /// An error means it has to be opened again, after a resolution change
    /// for example.
    pub fn update(&mut self) -> Result<bool, String> {
        let wait = if self.copy.is_none() {
            FIRST_FRAME_WAIT_MS
        } else {
            0
        };
        let mut info = DXGI_OUTDUPL_FRAME_INFO::default();
        let mut resource: Option<IDXGIResource> = None;

        unsafe {
            if let Err(error) = self.output.AcquireNextFrame(wait, &mut info, &mut resource) {
                return if error.code() == DXGI_ERROR_WAIT_TIMEOUT {
                    Ok(false)
                } else {
                    Err(format!("desktop duplication: {error}"))
                };
            }

            // zero means only the pointer moved, the picture may be missing then
            let has_picture = info.LastPresentTime != 0;
            let result = match resource {
                Some(resource) if has_picture => self.keep(&resource).map(|()| true),
                _ => Ok(false),
            };
            let _ = self.output.ReleaseFrame();

            result.map_err(|error| format!("desktop duplication: {error}"))
        }
    }

    unsafe fn keep(&mut self, resource: &IDXGIResource) -> windows::core::Result<()> {
        let texture: ID3D11Texture2D = resource.cast()?;

        if self.copy.is_none() {
            let mut description = D3D11_TEXTURE2D_DESC::default();

            texture.GetDesc(&mut description);

            if description.Format != DXGI_FORMAT_B8G8R8A8_UNORM {
                return Err(windows::core::Error::from(windows::Win32::Foundation::E_NOTIMPL));
            }

            description.Usage = D3D11_USAGE_STAGING;
            description.BindFlags = 0;
            description.CPUAccessFlags = D3D11_CPU_ACCESS_READ.0 as u32;
            description.MiscFlags = 0;
            self.device
                .CreateTexture2D(&description, None, Some(&mut self.copy))?;
        }

        if let Some(copy) = &self.copy {
            self.context.CopyResource(copy, &texture);
        }

        Ok(())
    }

    /// Copies a part of the monitor. False while there is no picture yet.
    pub fn read(&self, area: &Area, canvas: &mut Canvas) -> Result<bool, String> {
        let Some(copy) = &self.copy else {
            return Ok(false);
        };

        if area.is_empty() || !self.area.contains(area) {
            return Err("desktop duplication: outside of the monitor".into());
        }

        canvas.resize(area.width, area.height)?;

        let left = (area.left - self.area.left) as usize * 4;
        let top = (area.top - self.area.top) as usize;
        let row_size = area.width as usize * 4;
        let mut mapped = D3D11_MAPPED_SUBRESOURCE::default();

        unsafe {
            self.context
                .Map(copy, 0, D3D11_MAP_READ, 0, Some(&mut mapped))
                .map_err(|error| format!("desktop duplication: {error}"))?;

            for (index, row) in canvas.pixels_mut().chunks_exact_mut(row_size).enumerate() {
                let start = mapped
                    .pData
                    .cast::<u8>()
                    .add((top + index) * mapped.RowPitch as usize + left);

                row.copy_from_slice(std::slice::from_raw_parts(start, row_size));
            }

            self.context.Unmap(copy, 0);
        }

        Ok(true)
    }
}
