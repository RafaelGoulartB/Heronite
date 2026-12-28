//! Achievement screenshots are scoped to a verified HWND. A window DC can
//! miss GPU-presented frames, and a monitor crop can include other windows.
use std::num::NonZeroIsize;
use std::time::{Duration, Instant};

use windows::core::{factory, Interface};
use windows::Graphics::Capture::{Direct3D11CaptureFramePool, GraphicsCaptureItem, GraphicsCaptureSession};
use windows::Graphics::DirectX::{Direct3D11::IDirect3DDevice, DirectXPixelFormat};
use windows::Win32::Foundation::HWND;
use windows::Win32::Graphics::Dxgi::{Common::DXGI_FORMAT_B8G8R8A8_UNORM, IDXGIDevice, IDXGIResource};
use windows::Win32::Graphics::Gdi::{MonitorFromWindow, MONITOR_DEFAULTTONULL};
use windows::Win32::System::WinRT::Direct3D11::{CreateDirect3D11DeviceFromDXGIDevice, IDirect3DDxgiInterfaceAccess};
use windows::Win32::System::WinRT::Graphics::Capture::IGraphicsCaptureItemInterop;
use windows::Win32::System::WinRT::{RoInitialize, RoUninitialize, RO_INIT_MULTITHREADED};
use windows::Win32::UI::WindowsAndMessaging::GetForegroundWindow;

use super::{copy_frame, create_device, find_output, is_candidate, is_shell, pixels, read_staging, Format, PerMonitorDpi, Rgb};

pub fn game_png(window: NonZeroIsize) -> Result<Vec<u8>, String> {
    let _dpi = PerMonitorDpi::enter();
    let hwnd = HWND(window.get() as *mut _);
    // SAFETY: the worker balances each successful initialization on this thread,
    // after all the WinRT objects used by capture have gone out of scope.
    unsafe { RoInitialize(RO_INIT_MULTITHREADED) }.map_err(|e| e.to_string())?;
    let image = capture(hwnd).map_err(|e| e.to_string());
    // SAFETY: paired with the successful RoInitialize above.
    unsafe { RoUninitialize() };
    pixels::encode_png(&image?)
}

fn capture(hwnd: HWND) -> Result<Rgb, Box<dyn std::error::Error>> {
    // SAFETY: the window queries tolerate a destroyed handle.
    let focused = || unsafe { GetForegroundWindow() == hwnd && is_candidate(hwnd) && !is_shell(hwnd) };
    if !focused() || !GraphicsCaptureSession::IsSupported()? {
        return Err("the game window cannot be captured".into());
    }
    let interop = factory::<GraphicsCaptureItem, IGraphicsCaptureItemInterop>()?;
    // SAFETY: the game supplied a top-level window. Both calls validate the handle.
    let item: GraphicsCaptureItem = unsafe { interop.CreateForWindow(hwnd)? };
    let monitor = unsafe { MonitorFromWindow(hwnd, MONITOR_DEFAULTTONULL) };
    let (adapter, _, _) = find_output(monitor)?;
    let (device, context) = create_device(&adapter)?;
    // SAFETY: a live DXGI device with BGRA support.
    let direct3d: IDirect3DDevice = unsafe { CreateDirect3D11DeviceFromDXGIDevice(&device.cast::<IDXGIDevice>()?)? }.cast()?;
    let size = item.Size()?;
    let pool = Direct3D11CaptureFramePool::CreateFreeThreaded(&direct3d, DirectXPixelFormat::B8G8R8A8UIntNormalized, 1, size)?;
    let session = pool.CreateCaptureSession(&item)?;
    let result = (|| -> Result<Rgb, Box<dyn std::error::Error>> {
        let _ = session.SetIsCursorCaptureEnabled(false);
        session.StartCapture()?;
        let deadline = Instant::now() + Duration::from_millis(1500);
        let frame = loop {
            if let Ok(frame) = pool.TryGetNextFrame() {
                break frame;
            }
            if Instant::now() >= deadline || !focused() {
                return Err("no game frame in time".into());
            }
            std::thread::sleep(Duration::from_millis(10));
        };
        if frame.ContentSize()? != size || !focused() {
            return Err("the game window changed during capture".into());
        }
        let surface = frame.Surface()?.cast::<IDirect3DDxgiInterfaceAccess>()?;
        // SAFETY: the surface comes from this Direct3D capture pool.
        let resource: IDXGIResource = unsafe { surface.GetInterface()? };
        let mut copy = None;
        copy_frame(&resource, &device, &context, &mut copy)?;
        frame.Close()?;
        let (staging, desc) = copy.ok_or("missing game texture")?;
        if desc.Format != DXGI_FORMAT_B8G8R8A8_UNORM || desc.Width != size.Width as u32 || desc.Height != size.Height as u32 {
            return Err("unexpected game texture".into());
        }
        let rgb = read_staging(&context, &staging, desc, Format::Bgra8, 1.)?;
        if uniform(&rgb.pixels) {
            return Err("blank game frame".into());
        }
        Ok(rgb)
    })();
    let _ = session.Close();
    let _ = pool.Close();
    result
}

fn uniform(pixels: &[u8]) -> bool {
    let (rgb, _) = pixels.as_chunks::<3>();
    rgb.iter().all(|p| p == &rgb[0])
}

#[cfg(test)]
mod tests {
    #[test]
    fn refuses_solid_frames_including_protected_content() {
        assert!(super::uniform(&[0; 12]));
        assert!(super::uniform(&[1, 2, 3, 1, 2, 3]));
        assert!(!super::uniform(&[1, 2, 3, 1, 2, 4]));
    }
}
