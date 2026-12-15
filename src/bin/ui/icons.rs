//! Native process icons, lazily extracted for visible rows.
use gpui::{Context, RenderImage};
use image::{Frame, RgbaImage};
use std::{
    collections::{HashMap, VecDeque},
    ptr::null_mut,
    sync::{Arc, mpsc},
};
use windows_sys::Win32::{Graphics::Gdi::*, UI::WindowsAndMessaging::*};

const EDGE: i32 = 32;
const BYTES: usize = (EDGE * EDGE * 4) as usize;
const CAPACITY: usize = 512;

pub struct Icons {
    cache: HashMap<String, Option<Arc<RenderImage>>>,
    completed: VecDeque<String>,
    jobs: mpsc::SyncSender<String>,
}

impl Icons {
    pub fn new(cx: &mut Context<super::AppView>) -> Self {
        let (jobs, requests) = mpsc::sync_channel::<String>(128);
        let (tx, results) = async_channel::bounded(64);
        // Keep executable file I/O and GDI work off GPUI's foreground executor.
        std::thread::spawn(move || {
            for path in requests {
                let icon = load(&path);
                if tx.send_blocking((path, icon)).is_err() {
                    break;
                }
            }
        });
        cx.spawn(async move |view, cx| {
            while let Ok(first) = results.recv().await {
                let updated = view.update(cx, |view, cx| {
                    let icons = &mut view.icons;
                    // Drain ready results together so one redraw handles the batch.
                    for (path, icon) in
                        std::iter::once(first).chain(std::iter::from_fn(|| results.try_recv().ok()))
                    {
                        icons.completed.push_back(path.clone());
                        icons.cache.insert(path, icon);
                        if icons.completed.len() > CAPACITY
                            && let Some(old) = icons.completed.pop_front()
                            && let Some(Some(image)) = icons.cache.remove(&old)
                        {
                            cx.drop_image(image, None);
                        }
                    }
                    cx.notify();
                });
                if updated.is_err() {
                    break;
                }
            }
        })
        .detach();
        Self {
            cache: HashMap::new(),
            completed: VecDeque::new(),
            jobs,
        }
    }

    pub fn get(&mut self, path: &str) -> Option<Arc<RenderImage>> {
        if path.as_bytes().get(1..3) != Some(b":\\") || path.contains('\0') {
            return None;
        }
        // None caches both pending requests and executables without an icon.
        if let Some(icon) = self.cache.get(path) {
            return icon.clone();
        }
        if self.jobs.try_send(path.to_owned()).is_ok() {
            self.cache.insert(path.to_owned(), None);
        }
        None
    }
}

fn load(path: &str) -> Option<Arc<RenderImage>> {
    let path: Vec<_> = path.encode_utf16().chain([0]).collect();
    let mut icon = null_mut();
    let mut pixels = null_mut();
    let mut info = BITMAPINFO::default();
    info.bmiHeader.biSize = size_of::<BITMAPINFOHEADER>() as u32;
    info.bmiHeader.biWidth = EDGE;
    info.bmiHeader.biHeight = -EDGE;
    info.bmiHeader.biPlanes = 1;
    info.bmiHeader.biBitCount = 32;
    // The top-down 32-bit DIB owns BYTES bytes until DeleteObject. Restore the
    // selected object and release all native resources before constructing GPUI data.
    let mut data = vec![0u8; BYTES];
    unsafe {
        if PrivateExtractIconsW(path.as_ptr(), 0, EDGE, EDGE, &mut icon, null_mut(), 1, 0) != 1
            || icon.is_null()
        {
            return None;
        }
        let dc = CreateCompatibleDC(null_mut());
        if !dc.is_null() {
            let bmp = CreateDIBSection(dc, &info, DIB_RGB_COLORS, &mut pixels, null_mut(), 0);
            if !bmp.is_null() {
                let old = SelectObject(dc, bmp);
                if !old.is_null() && !pixels.is_null() {
                    std::ptr::write_bytes(pixels.cast::<u8>(), 0, BYTES);
                    if DrawIconEx(dc, 0, 0, icon, EDGE, EDGE, 0, null_mut(), DI_NORMAL) != 0
                        && GdiFlush() != 0
                    {
                        data.copy_from_slice(std::slice::from_raw_parts(
                            pixels.cast::<u8>(),
                            BYTES,
                        ));
                    }
                }
                if !old.is_null() {
                    SelectObject(dc, old);
                }
                DeleteObject(bmp);
            }
            DeleteDC(dc);
        }
        DestroyIcon(icon);
    }
    render_icon(data)
}

fn render_icon(mut data: Vec<u8>) -> Option<Arc<RenderImage>> {
    if !data.as_chunks::<4>().0.iter().any(|p| p[3] != 0) {
        return None;
    }
    // DrawIconEx on transparent black produces premultiplied BGRA. GPUI stores
    // straight BGRA in an image::Frame, despite the RgbaImage container name.
    for pixel in data.as_chunks_mut::<4>().0 {
        let alpha = u32::from(pixel[3]);
        if (1..255).contains(&alpha) {
            for channel in &mut pixel[..3] {
                *channel = ((u32::from(*channel) * 255 + alpha / 2) / alpha).min(255) as u8;
            }
        }
    }
    let frame = Frame::new(RgbaImage::from_raw(EDGE as u32, EDGE as u32, data)?);
    Some(Arc::new(RenderImage::new(vec![frame])))
}

#[test]
fn preserves_bgra_and_recovers_straight_alpha() {
    let mut bytes = vec![0; BYTES];
    assert!(render_icon(bytes.clone()).is_none());
    bytes[..8].copy_from_slice(&[21, 64, 128, 128, 3, 5, 7, 255]);
    let icon = render_icon(bytes).unwrap();
    assert_eq!(
        &icon.as_bytes(0).unwrap()[..8],
        &[42, 128, 255, 128, 3, 5, 7, 255]
    );
}
