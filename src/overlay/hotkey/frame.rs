//! A single frame from the window bound to this overlay. Never sample the
//! desktop, even when the game refuses capture or runs in exclusive fullscreen.
use super::Surface;
use image::RgbaImage;
use std::time::{Duration, Instant};
use windows::{
    core::{factory, Interface, Result as WinResult},
    Graphics::{
        Capture::{Direct3D11CaptureFramePool, GraphicsCaptureItem, GraphicsCaptureSession},
        DirectX::{Direct3D11::IDirect3DDevice, DirectXPixelFormat},
        SizeInt32,
    },
    Win32::{
        Foundation::{BOOL, E_FAIL, HMODULE, HWND, S_OK},
        Graphics::{
            Direct3D::{D3D_DRIVER_TYPE_HARDWARE, D3D_DRIVER_TYPE_WARP},
            Direct3D11::*,
            Dxgi::{
                Common::DXGI_FORMAT_B8G8R8A8_UNORM, IDXGIAdapter, IDXGIDevice,
                DXGI_ERROR_WAS_STILL_DRAWING,
            },
        },
        System::WinRT::{
            Direct3D11::{CreateDirect3D11DeviceFromDXGIDevice, IDirect3DDxgiInterfaceAccess},
            Graphics::Capture::IGraphicsCaptureItemInterop,
            RoInitialize, RoUninitialize, RO_INIT_MULTITHREADED,
        },
    },
};
use windows_sys::Win32::{
    Foundation::RECT,
    Graphics::Dwm::{DwmGetWindowAttribute, DWMWA_EXTENDED_FRAME_BOUNDS},
    UI::WindowsAndMessaging::GetWindowRect,
};

const WINDOW: &str = "Окно игры изменилось или свёрнуто.";
const UNSUPPORTED: &str = "Windows не разрешила захват этого окна.";
const GPU: &str = "Не удалось получить кадр с видеокарты.";
const EMPTY: &str = "Игра вернула пустой кадр. Попробуйте оконный режим.";
const TIMEOUT: &str = "Игра не передала кадр вовремя. Повторите снимок.";
const LIMIT: &str = "Слишком большое разрешение для снимка.";

struct Apartment;
impl Drop for Apartment {
    fn drop(&mut self) {
        unsafe { RoUninitialize() };
    }
}

fn device() -> WinResult<(ID3D11Device, ID3D11DeviceContext, IDirect3DDevice)> {
    for driver in [D3D_DRIVER_TYPE_HARDWARE, D3D_DRIVER_TYPE_WARP] {
        let (mut device, mut context) = (None, None);
        unsafe {
            if D3D11CreateDevice(
                None::<&IDXGIAdapter>,
                driver,
                HMODULE::default(),
                D3D11_CREATE_DEVICE_BGRA_SUPPORT,
                None,
                D3D11_SDK_VERSION,
                Some(&mut device),
                None,
                Some(&mut context),
            )
            .is_ok()
            {
                let device = device.ok_or(E_FAIL)?;
                let context = context.ok_or(E_FAIL)?;
                // The free-threaded pool can submit work while this worker
                // queues the staging copy on the immediate context.
                let mt: ID3D11Multithread = context.cast()?;
                let _ = mt.SetMultithreadProtected(BOOL(1));
                let adapter: IDXGIDevice = device.cast()?;
                let winrt = CreateDirect3D11DeviceFromDXGIDevice(&adapter)?.cast()?;
                return Ok((device, context, winrt));
            }
        }
    }
    Err(E_FAIL.into())
}

fn check_size(size: SizeInt32) -> Result<(), &'static str> {
    if size.Width <= 0 || size.Height <= 0 {
        return Err(WINDOW);
    }
    if size.Width > 16384
        || size.Height > 16384
        || i64::from(size.Width) * i64::from(size.Height) > 24 * 1024 * 1024
    {
        return Err(LIMIT);
    }
    Ok(())
}

#[derive(Debug, Copy, Clone, PartialEq, Eq)]
struct Crop {
    x: usize,
    y: usize,
    width: usize,
    height: usize,
}

// WGC can return the visible DWM frame or the window rectangle including
// invisible resize margins. Only crop if the coordinate systems agree exactly.
fn client_crop(size: SizeInt32, client: RECT, frames: &[RECT]) -> Result<Crop, &'static str> {
    check_size(size)?;
    let width = client.right.checked_sub(client.left).ok_or(WINDOW)?;
    let height = client.bottom.checked_sub(client.top).ok_or(WINDOW)?;
    if width <= 0 || height <= 0 || width > size.Width || height > size.Height {
        return Err(WINDOW);
    }
    let (x, y) = if (width, height) == (size.Width, size.Height) {
        (0, 0)
    } else {
        let frame = frames
            .iter()
            .find(|r| {
                r.right.checked_sub(r.left) == Some(size.Width)
                    && r.bottom.checked_sub(r.top) == Some(size.Height)
                    && r.left <= client.left
                    && r.top <= client.top
                    && r.right >= client.right
                    && r.bottom >= client.bottom
            })
            .ok_or(WINDOW)?;
        (client.left - frame.left, client.top - frame.top)
    };
    Ok(Crop {
        x: x as usize,
        y: y as usize,
        width: width as usize,
        height: height as usize,
    })
}

fn game_crop(game: Surface, size: SizeInt32) -> Result<Crop, &'static str> {
    let hwnd = game.hwnd as windows_sys::Win32::Foundation::HWND;
    let client = game.client_rect().ok_or(WINDOW)?;
    let (mut outer, mut visible) = (RECT::default(), RECT::default());
    if unsafe { GetWindowRect(hwnd, &mut outer) } == 0 {
        return Err(WINDOW);
    }
    let status = unsafe {
        DwmGetWindowAttribute(
            hwnd,
            DWMWA_EXTENDED_FRAME_BOUNDS as u32,
            std::ptr::from_mut(&mut visible).cast(),
            std::mem::size_of::<RECT>() as u32,
        )
    };
    if status < 0 {
        visible = outer;
    }
    client_crop(size, client, &[visible, outer])
}

// SAFETY: mapped must describe an active read mapping for the checked BGRA8
// texture. The row padding is unspecified, so never read or export those bytes.
unsafe fn pack(
    size: SizeInt32,
    crop: Crop,
    mapped: &D3D11_MAPPED_SUBRESOURCE,
) -> Result<RgbaImage, &'static str> {
    check_size(size)?;
    let Crop {
        x,
        y,
        width,
        height,
    } = crop;
    if width == 0
        || height == 0
        || x.saturating_add(width) > size.Width as usize
        || y.saturating_add(height) > size.Height as usize
    {
        return Err(WINDOW);
    }
    let row = width * 4;
    let pitch = mapped.RowPitch as usize;
    if mapped.pData.is_null() || pitch < size.Width as usize * 4 || pitch > 128 * 1024 {
        return Err(GPU);
    }
    // DepthPitch may be zero for 2D textures. If supplied, check the last
    // row's payload (there is no requirement to expose padding after it).
    let required = pitch
        .checked_mul(y + height - 1)
        .and_then(|n| n.checked_add(x * 4 + row))
        .ok_or(GPU)?;
    if required > isize::MAX as usize
        || (mapped.DepthPitch != 0 && required > mapped.DepthPitch as usize)
    {
        return Err(GPU);
    }
    let mut bytes = Vec::new();
    bytes.try_reserve_exact(row * height).map_err(|_| LIMIT)?;
    for line in y..y + height {
        let start = unsafe { mapped.pData.cast::<u8>().add(pitch * line + x * 4) };
        bytes.extend_from_slice(unsafe { std::slice::from_raw_parts(start, row) });
    }
    let mut visible = false;
    for pixel in bytes.chunks_exact_mut(4) {
        if pixel[3] == 0 {
            pixel.fill(0);
        } else {
            visible |= pixel[0] | pixel[1] | pixel[2] != 0;
            pixel.swap(0, 2);
        }
    }
    if !visible {
        return Err(EMPTY);
    }
    RgbaImage::from_raw(width as u32, height as u32, bytes).ok_or(GPU)
}

fn read(
    device: &ID3D11Device,
    context: &ID3D11DeviceContext,
    texture: &ID3D11Texture2D,
    size: SizeInt32,
    crop: Crop,
    deadline: Instant,
) -> Result<RgbaImage, &'static str> {
    let mut desc = D3D11_TEXTURE2D_DESC::default();
    unsafe { texture.GetDesc(&mut desc) };
    if desc.Width != size.Width as u32
        || desc.Height != size.Height as u32
        || desc.Format != DXGI_FORMAT_B8G8R8A8_UNORM
        || desc.MipLevels != 1
        || desc.ArraySize != 1
        || desc.SampleDesc.Count != 1
    {
        return Err(GPU);
    }
    desc.Usage = D3D11_USAGE_STAGING;
    desc.BindFlags = 0;
    desc.MiscFlags = 0;
    desc.CPUAccessFlags = D3D11_CPU_ACCESS_READ.0 as u32;
    let mut staging = None;
    unsafe { device.CreateTexture2D(&desc, None, Some(&mut staging)) }.map_err(|_| GPU)?;
    let staging = staging.ok_or(GPU)?;
    unsafe {
        context.CopyResource(&staging, texture);
        context.Flush();
    }
    let mut mapped = D3D11_MAPPED_SUBRESOURCE::default();
    loop {
        if Instant::now() >= deadline {
            return Err(TIMEOUT);
        }
        match unsafe {
            context.Map(
                &staging,
                0,
                D3D11_MAP_READ,
                D3D11_MAP_FLAG_DO_NOT_WAIT.0 as u32,
                Some(&mut mapped),
            )
        } {
            Ok(()) => break,
            Err(e) if e.code() == DXGI_ERROR_WAS_STILL_DRAWING => {
                std::thread::sleep(Duration::from_millis(2))
            }
            Err(_) => return Err(GPU),
        }
    }
    let result = unsafe { pack(size, crop, &mapped) };
    unsafe { context.Unmap(&staging, 0) };
    result
}

// WGC can still run callbacks during teardown of the last MTA. If RoUninitialize
// unloads GraphicsCapture.dll first, Windows can jump into unmapped code.
// Pin only the module already activated by WinRT, never a capture or device.
fn retain_capture_runtime() -> Result<(), &'static str> {
    use windows_sys::Win32::System::LibraryLoader::{
        GetModuleHandleExW, GET_MODULE_HANDLE_EX_FLAG_PIN,
    };
    static PINNED: std::sync::OnceLock<bool> = std::sync::OnceLock::new();
    if *PINNED.get_or_init(|| unsafe {
        let mut handle = std::ptr::null_mut();
        GetModuleHandleExW(
            GET_MODULE_HANDLE_EX_FLAG_PIN,
            windows_sys::w!("GraphicsCapture.dll"),
            &mut handle,
        ) != 0
    }) {
        Ok(())
    } else {
        Err(UNSUPPORTED)
    }
}

/// Called once per explicit request, on a dedicated worker thread.
pub(in crate::overlay) fn capture(game: Surface) -> Result<RgbaImage, &'static str> {
    if !game.visible() {
        return Err(WINDOW);
    }
    let deadline = Instant::now() + Duration::from_secs(3);
    unsafe { RoInitialize(RO_INIT_MULTITHREADED) }.map_err(|_| UNSUPPORTED)?;
    let _apartment = Apartment;
    if !GraphicsCaptureSession::IsSupported().unwrap_or(false) {
        return Err(UNSUPPORTED);
    }
    let interop =
        factory::<GraphicsCaptureItem, IGraphicsCaptureItemInterop>().map_err(|_| UNSUPPORTED)?;
    retain_capture_runtime()?;
    if !game.visible() {
        return Err(WINDOW);
    }
    let item: GraphicsCaptureItem =
        unsafe { interop.CreateForWindow(HWND(game.hwnd)) }.map_err(|_| UNSUPPORTED)?;
    let size = item.Size().map_err(|_| WINDOW)?;
    check_size(size)?;
    let crop = game_crop(game, size)?;
    let (device, context, winrt) = device().map_err(|_| GPU)?;
    let pool = Direct3D11CaptureFramePool::CreateFreeThreaded(
        &winrt,
        DirectXPixelFormat::B8G8R8A8UIntNormalized,
        1,
        size,
    )
    .map_err(|_| UNSUPPORTED)?;
    let session = pool.CreateCaptureSession(&item).map_err(|_| UNSUPPORTED)?;
    // Earlier Windows versions lack the cursor toggle. Do not opt out of
    // the system capture indicator or request any extra permissions.
    let _ = session.SetIsCursorCaptureEnabled(false);
    let result = (|| {
        if !game.visible() {
            return Err(WINDOW);
        }
        if Instant::now() >= deadline {
            return Err(TIMEOUT);
        }
        session.StartCapture().map_err(|_| UNSUPPORTED)?;
        // A single owner polls and closes every frame, so no event callback
        // can outlive the session or race disposal of the COM apartment.
        let mut blanks = 0;
        loop {
            if !game.visible() {
                return Err(WINDOW);
            }
            if Instant::now() >= deadline {
                return Err(TIMEOUT);
            }
            let frame = match pool.TryGetNextFrame() {
                Ok(frame) => frame,
                // windows 0.57 maps a successful null interface to Error::empty.
                Err(e) if e.code() == S_OK => {
                    std::thread::sleep(Duration::from_millis(8));
                    continue;
                }
                Err(_) => return Err(GPU),
            };
            let pixels = (|| {
                if !game.visible() || frame.ContentSize().map_err(|_| WINDOW)? != size {
                    return Err(WINDOW);
                }
                let surface = frame.Surface().map_err(|_| GPU)?;
                let access: IDirect3DDxgiInterfaceAccess = surface.cast().map_err(|_| GPU)?;
                let texture: ID3D11Texture2D = unsafe { access.GetInterface() }.map_err(|_| GPU)?;
                read(&device, &context, &texture, size, crop, deadline)
            })();
            // Return the buffer only after dropping the D3D texture and WinRT surface.
            frame.Close().map_err(|_| GPU)?;
            drop(frame);
            if !matches!(pixels, Err(EMPTY)) || blanks >= 3 {
                return pixels;
            }
            blanks += 1;
            std::thread::sleep(Duration::from_millis(50));
        }
    })();
    let _ = session.Close();
    drop(session);
    let _ = pool.Close();
    drop(pool);
    let _ = winrt.Close();
    if !game.visible() || game_crop(game, size)? != crop {
        return Err(WINDOW);
    }
    if Instant::now() >= deadline {
        return Err(TIMEOUT);
    }
    result
}

#[cfg(test)]
mod tests {
    use super::*;

    fn mapping(data: &mut [u8], pitch: u32) -> D3D11_MAPPED_SUBRESOURCE {
        D3D11_MAPPED_SUBRESOURCE {
            pData: data.as_mut_ptr().cast(),
            RowPitch: pitch,
            DepthPitch: data.len() as u32,
        }
    }

    #[test]
    fn converts_bgra_and_excludes_padding_and_hidden_pixels() {
        let size = SizeInt32 {
            Width: 2,
            Height: 2,
        };
        let mut data = [
            4, 3, 2, 255, 31, 32, 33, 0, 99, 99, 99, 99, 1, 2, 3, 255, 8, 8, 9, 255, 99, 99, 99, 99,
        ];
        let crop = Crop {
            x: 0,
            y: 0,
            width: 2,
            height: 2,
        };
        let frame = unsafe { pack(size, crop, &mapping(&mut data, 12)) }.unwrap();
        assert_eq!(frame.dimensions(), (2, 2));
        assert_eq!(
            frame.as_raw(),
            &[2, 3, 4, 255, 0, 0, 0, 0, 3, 2, 1, 255, 9, 8, 8, 255]
        );
    }

    #[test]
    fn client_pixels_exclude_window_frame_and_preserve_resolution_and_row_pitch() {
        let size = SizeInt32 {
            Width: 4,
            Height: 3,
        };
        let client = RECT {
            left: -39,
            top: -19,
            right: -37,
            bottom: -18,
        };
        let visible = RECT {
            left: -40,
            top: -20,
            right: -36,
            bottom: -17,
        };
        let outer = RECT {
            left: -48,
            top: -20,
            right: -28,
            bottom: -9,
        };
        let crop = client_crop(size, client, &[visible, outer]).unwrap();
        assert_eq!(
            crop,
            Crop {
                x: 1,
                y: 1,
                width: 2,
                height: 1
            }
        );
        let mut bytes = [255; 60];
        bytes[24..32].copy_from_slice(&[4, 3, 2, 255, 7, 6, 5, 255]);
        let result = unsafe { pack(size, crop, &mapping(&mut bytes, 20)) }.unwrap();
        assert_eq!(result.dimensions(), (2, 1));
        assert_eq!(result.as_raw(), &[2, 3, 4, 255, 5, 6, 7, 255]);
        assert!(client_crop(size, client, &[outer]).is_err());
        assert!(client_crop(
            size,
            RECT {
                right: -34,
                ..client
            },
            &[visible]
        )
        .is_err());
        assert!(unsafe {
            pack(
                size,
                Crop {
                    x: usize::MAX,
                    ..crop
                },
                &mapping(&mut bytes, 20),
            )
        }
        .is_err());
        let full = SizeInt32 {
            Width: 1920,
            Height: 1080,
        };
        let borderless = RECT {
            left: -1920,
            top: 0,
            right: 0,
            bottom: 1080,
        };
        assert_eq!(
            client_crop(full, borderless, &[]).unwrap(),
            Crop {
                x: 0,
                y: 0,
                width: 1920,
                height: 1080
            }
        );
    }

    #[test]
    fn rejects_empty_frames_invalid_dimensions_and_dead_windows() {
        let size = SizeInt32 {
            Width: 2,
            Height: 1,
        };
        let crop = Crop {
            x: 0,
            y: 0,
            width: 2,
            height: 1,
        };
        let mut black = [0, 0, 0, 255, 0, 0, 0, 255];
        assert_eq!(
            unsafe { pack(size, crop, &mapping(&mut black, 8)) }.unwrap_err(),
            EMPTY
        );
        assert_eq!(
            unsafe { pack(size, crop, &mapping(&mut black, 4)) }.unwrap_err(),
            GPU
        );
        let mut truncated = mapping(&mut black, 8);
        truncated.DepthPitch = 7;
        assert_eq!(unsafe { pack(size, crop, &truncated) }.unwrap_err(), GPU);
        for (width, height) in [(0, 1), (100, -1), (8192, 8192), (i32::MAX, 1)] {
            assert!(check_size(SizeInt32 {
                Width: width,
                Height: height
            })
            .is_err());
        }
        assert_eq!(capture(Surface { hwnd: 0, pid: 0 }).unwrap_err(), WINDOW);
    }

    #[test]
    #[ignore = "Windows Graphics Capture with a dedicated nonactivating HWND and D3D11"]
    fn native_overlay_game_frame() {
        use std::ptr::{null, null_mut};
        use windows_sys::Win32::{
            Foundation::{HWND as RawWindow, RECT},
            Graphics::Gdi::{
                CreateSolidBrush, DeleteObject, FillRect, GdiFlush, GetDC, ReleaseDC, UpdateWindow,
            },
            System::LibraryLoader::GetModuleHandleW,
            UI::WindowsAndMessaging::*,
        };
        struct Fixture(RawWindow);
        impl Drop for Fixture {
            fn drop(&mut self) {
                unsafe {
                    DestroyWindow(self.0);
                }
            }
        }
        // DWM may never compose a fully off-screen window. Keep this small
        // nonactivating fixture behind all apps at the bottom of the Z order.
        let rect = RECT {
            left: 0,
            top: 0,
            right: 128,
            bottom: 64,
        };
        let x = unsafe { GetSystemMetrics(SM_CXSCREEN) } - rect.right;
        let y = unsafe { GetSystemMetrics(SM_CYSCREEN) } - rect.bottom;
        let hwnd = unsafe {
            CreateWindowExW(
                WS_EX_NOACTIVATE | WS_EX_TOOLWINDOW,
                windows_sys::w!("STATIC"),
                null(),
                WS_POPUP | WS_DISABLED,
                x,
                y,
                rect.right,
                rect.bottom,
                null_mut(),
                null_mut(),
                GetModuleHandleW(null()),
                null(),
            )
        };
        assert!(!hwnd.is_null());
        let _fixture = Fixture(hwnd);
        unsafe {
            assert_ne!(
                SetWindowPos(
                    hwnd,
                    HWND_BOTTOM,
                    x,
                    y,
                    rect.right,
                    rect.bottom,
                    SWP_NOACTIVATE | SWP_SHOWWINDOW
                ),
                0
            );
            UpdateWindow(hwnd);
        }
        let game = Surface::identify(hwnd).unwrap();
        assert!(game.visible() && !game.focused());
        assert_eq!(game.pid, std::process::id());
        let paint = || unsafe {
            let dc = GetDC(hwnd);
            assert!(!dc.is_null());
            let brush = CreateSolidBrush(0x00173dd4);
            let filled = FillRect(dc, &rect, brush);
            DeleteObject(brush);
            ReleaseDC(hwnd, dc);
            GdiFlush();
            assert_ne!(filled, 0);
        };
        // Exercise teardown and reactivation on separate MTA workers.
        for _ in 0..3 {
            paint();
            let worker = std::thread::spawn(move || capture(game));
            let until = Instant::now() + Duration::from_secs(5);
            while !worker.is_finished() && Instant::now() < until {
                let mut msg = MSG::default();
                unsafe {
                    while PeekMessageW(&mut msg, hwnd, 0, 0, PM_REMOVE) != 0 {
                        DispatchMessageW(&msg);
                    }
                }
                paint();
                std::thread::sleep(Duration::from_millis(25));
            }
            assert!(worker.is_finished());
            let frame = worker.join().unwrap().unwrap();
            let (w, h) = frame.dimensions();
            assert_eq!((w, h), (128, 64));
            let pixel = frame.get_pixel(w / 2, h / 2).0;
            assert!(
                pixel[0] > 170 && pixel[1] < 102 && pixel[2] < 74 && pixel[3] > 220,
                "{pixel:?}"
            );
            assert!(!game.focused());
            crate::captures::assert_native_roundtrip(frame);
            println!("Captured dedicated game fixture {w}×{h}, center {pixel:?}, PNG album roundtrip verified");
        }
    }
}
