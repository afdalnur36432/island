#![windows_subsystem = "windows"]
mod audio;
mod eyes;

use audio::wide;

use std::{cell::RefCell, mem, ptr::{null, null_mut}};
use windows_sys::{w, Win32::{Foundation::*, Graphics::Gdi::*, System::LibraryLoader::GetModuleHandleW,
    UI::Controls::Dialogs::*,
    UI::{HiDpi::GetDpiForSystem, Shell::*, WindowsAndMessaging::*}}};

struct App { eyes: eyes::Eyes, last: Option<eyes::Frame>, scale: f32, w: i32, h: i32,
    x: i32, y: i32, dc: HDC, px: *mut u32, ticks: u32, hidden: bool,
    player: audio::Player, meter: audio::Meter, bars: [f32; 12], notes: HWND, saved: String }

thread_local!(static APP: RefCell<Option<App>> = RefCell::new(None));

/// Persegi membulat anti-alias ke buffer ARGB premultiplied.
fn fill(buf: &mut [u32], w: i32, s: f32, (cx, cy, hw, hh, r): (f32, f32, f32, f32, f32), rgb: u32) {
    let (cx, cy, hw, hh) = (cx * s, cy * s, hw * s, hh * s);
    let r = (r * s).min(hw).min(hh);
    for (i, p) in buf.iter_mut().enumerate() {
        let x = (i as i32 % w) as f32 + 0.5;
        let y = (i as i32 / w) as f32 + 0.5;
        let qx = (x - cx).abs() - (hw - r);
        let qy = (y - cy).abs() - (hh - r);
        let d = qx.max(0.0).hypot(qy.max(0.0)) + qx.max(qy).min(0.0) - r;
        let a = (0.5 - d).clamp(0.0, 1.0);
        if a == 0.0 { continue; }
        let src = 0xFF00_0000 | rgb;
        let mut out = 0;
        for shift in [0, 8, 16, 24] {
            let c = ((src >> shift) & 255) as f32 * a + ((*p >> shift) & 255) as f32 * (1.0 - a);
            out |= (c.round() as u32) << shift;
        }
        *p = out;
    }
}

fn notes_path() -> std::path::PathBuf {
    std::path::PathBuf::from(std::env::var_os("LOCALAPPDATA").unwrap_or_default()).join("island-notes.txt")
}

unsafe fn save_notes(app: &mut App) {
    if IsWindow(app.notes) == 0 { return; }
    let mut b = vec![0u16; GetWindowTextLengthW(app.notes) as usize + 1];
    let n = GetWindowTextW(app.notes, b.as_mut_ptr(), b.len() as i32);
    let text = String::from_utf16_lossy(&b[..n as usize]);
    if text != app.saved && std::fs::write(notes_path(), &text).is_ok() { app.saved = text; }
}

unsafe fn open_notes(app: &mut App) {
    if IsWindow(app.notes) != 0 { SetForegroundWindow(app.notes); return; }
    app.saved = std::fs::read_to_string(notes_path()).unwrap_or_default();
    app.notes = CreateWindowExW(WS_EX_TOPMOST, w!("EDIT"), w!("Catatan"),
        WS_OVERLAPPEDWINDOW | WS_VISIBLE | WS_VSCROLL | (ES_MULTILINE | ES_AUTOVSCROLL) as u32,
        CW_USEDEFAULT, CW_USEDEFAULT, (420.0 * app.scale) as i32, (320.0 * app.scale) as i32,
        null_mut(), null_mut(), GetModuleHandleW(null()), null());
    SendMessageW(app.notes, 0xC5, 0x100000, 0); // EM_SETLIMITTEXT
    SendMessageW(app.notes, WM_SETFONT, font(app.scale) as usize, 1);
    SetWindowTextW(app.notes, wide(&app.saved).as_ptr());
    SetForegroundWindow(app.notes);
}

unsafe fn font(s: f32) -> HFONT {
    CreateFontW((-14.0 * s) as i32, 0, 0, 0, 400, 0, 0, 0, DEFAULT_CHARSET as _, 0, 0,
        ANTIALIASED_QUALITY as _, 0, w!("Segoe UI"))
}

unsafe fn text(app: &App, s: &str, (l, t, r, b): (f32, f32, f32, f32), color: u32) {
    let mut rc = RECT { left: (l * app.scale) as i32, top: (t * app.scale) as i32,
        right: (r * app.scale) as i32, bottom: (b * app.scale) as i32 };
        if s.is_empty() { return; } let v: Vec<u16> = s.encode_utf16().collect();
    SetTextColor(app.dc, color);
    DrawTextW(app.dc, v.as_ptr(), v.len() as i32, &mut rc,
        DT_CENTER | DT_VCENTER | DT_SINGLELINE | DT_END_ELLIPSIS | DT_NOPREFIX);
}

unsafe fn pick_files() -> Vec<String> {
    let mut buf = vec![0u16; 32768];
    let filter = wide("MP3\0*.mp3\0");
    let mut o: OPENFILENAMEW = mem::zeroed();
    o.lStructSize = mem::size_of::<OPENFILENAMEW>() as u32;
    o.lpstrFilter = filter.as_ptr();
    o.lpstrFile = buf.as_mut_ptr();
    o.nMaxFile = buf.len() as u32;
    o.Flags = OFN_ALLOWMULTISELECT | OFN_EXPLORER | OFN_FILEMUSTEXIST | OFN_NOCHANGEDIR;
    if GetOpenFileNameW(&mut o) == 0 { return Vec::new(); }
    let parts: Vec<String> = buf.split(|&c| c == 0).take_while(|p| !p.is_empty())
        .map(String::from_utf16_lossy).collect();
    if parts.len() < 2 { return parts; }
    parts[1..].iter().map(|f| format!("{}\\{}", parts[0], f)).collect()
}

unsafe fn menu(hwnd: HWND) {
    let m = CreatePopupMenu();
    for (id, name) in [(1, "Buka MP3..."), (2, "Catatan"), (3, "Keluar")] {
        AppendMenuW(m, MF_STRING, id, wide(name).as_ptr());
    }
    let mut c = POINT { x: 0, y: 0 };
    GetCursorPos(&mut c);
    SetForegroundWindow(hwnd);
    let id = TrackPopupMenu(m, TPM_RETURNCMD, c.x, c.y, 0, hwnd, null());
    DestroyMenu(m);
    // Dialog dibuka tanpa meminjam state supaya timer tetap jalan.
    let files = if id == 1 { pick_files() } else { Vec::new() };
    APP.with(|a| if let Some(app) = a.borrow_mut().as_mut() {
        if !files.is_empty() { app.player.load(files) }
        if id == 2 { open_notes(app) }
        if id == 3 { save_notes(app); DestroyWindow(hwnd); }
    });
}

unsafe fn tick(hwnd: HWND, app: &mut App) {
    app.ticks += 1;
    // Mode fokus: sembunyi saat fullscreen atau presentasi.
    if app.ticks % 15 == 0 {
        let mut q = 0;
        let full = SHQueryUserNotificationState(&mut q) == 0
            && [QUNS_BUSY, QUNS_RUNNING_D3D_FULL_SCREEN, QUNS_PRESENTATION_MODE].contains(&q);
        if full != app.hidden {
            app.hidden = full;
            app.eyes = eyes::Eyes::new();
            app.last = None;
            ShowWindow(hwnd, if full { SW_HIDE } else { SW_SHOWNOACTIVATE });
        }
    }
    if app.ticks % 10 == 0 { save_notes(app); }
    let (title, lyric) = app.player.update();
    if app.hidden { return; }
    let mut r: RECT = mem::zeroed();
    GetWindowRect(hwnd, &mut r);
    (app.x, app.y) = (r.left, r.top);
    let big = app.player.loaded();

    let mut c = POINT { x: 0, y: 0 };
    GetCursorPos(&mut c);
    let (ex, ey, k) = if big { (46.0, 24.0, 0.7) } else { (180.0, 32.0, 1.0) };
    let dx = (c.x - app.x) as f32 / app.scale - ex;
    let dy = (c.y - app.y) as f32 / app.scale - ey;
    let f = app.eyes.step(0.033, dx, dy);
    if !big && app.last == Some(f) { return; } // hemat CPU: gambar hanya saat berubah
    app.last = Some(f);

    let buf = std::slice::from_raw_parts_mut(app.px, (app.w * app.h) as usize);
    buf.fill(0);
    let (w, s) = (app.w, app.scale);
    let body = if big { (180.0, 48.0, 180.0, 48.0, 28.0) } else { (180.0, 32.0, 124.0, 32.0, 32.0) };
    fill(buf, w, s, body, 0x07080A);
    for (i, side) in [-1.0f32, 1.0].into_iter().enumerate() {
        let x = ex + side * 24.0 * k;
        let y = ey + f.look.1 * k;
        fill(buf, w, s, (x + f.look.0 * k, y, 9.0 * k, (2.0 + f.open[i] * 11.0) * k, 9.0 * k), 0xF5F6F8);
        if let Some(t) = f.tear {
            fill(buf, w, s, (x + side * 6.0 * k, ey + (14.0 + t * 10.0) * k, 3.0, 4.0, 3.0), 0x62C6FF);
        }
    }
    if big {
        app.bars.rotate_left(1);
        app.bars[11] = if app.player.playing { app.meter.peak() } else { 0.0 };
        for (i, v) in app.bars.iter().enumerate() {
            fill(buf, w, s, (278.0 + i as f32 * 5.5, 24.0, 1.8, 2.0 + v.sqrt() * 14.0, 1.8), 0x3FF0A0);
        }
        let alpha: Vec<u32> = buf.iter().map(|p| *p & 0xFF00_0000).collect();
        text(app, &title, (84.0, 8.0, 266.0, 40.0), 0xF8F6F5);
        text(app, &lyric, (16.0, 42.0, 344.0, 64.0), 0xA0F0FF);
        let play = if app.player.playing { "❚❚" } else { "▶" };
        for (i, label) in ["◀◀", play, "▶▶"].iter().enumerate() {
            let l = 108.0 + i as f32 * 48.0;
            text(app, label, (l, 66.0, l + 48.0, 92.0), 0xF8F6F5);
        }
        GdiFlush();
        for (p, a) in std::slice::from_raw_parts_mut(app.px, alpha.len()).iter_mut().zip(alpha) {
            *p = (*p & 0x00FF_FFFF) | a; // GDI menghapus alpha, pulihkan
        }
    }

    let size = SIZE { cx: app.w, cy: app.h };
    let origin = POINT { x: 0, y: 0 };
    let blend = BLENDFUNCTION { BlendOp: AC_SRC_OVER as u8, BlendFlags: 0,
        SourceConstantAlpha: 255, AlphaFormat: AC_SRC_ALPHA as u8 };
    UpdateLayeredWindow(hwnd, null_mut(), null(), &size, app.dc, &origin, 0, &blend, ULW_ALPHA);
}

unsafe extern "system" fn wndproc(hwnd: HWND, msg: u32, wp: WPARAM, lp: LPARAM) -> LRESULT {
    match msg {
        WM_TIMER => APP.with(|a| {
            if let Ok(mut a) = a.try_borrow_mut() {
                if let Some(app) = a.as_mut() { tick(hwnd, app) }
            }
        }),
        WM_RBUTTONUP => menu(hwnd),
        WM_LBUTTONDOWN => {
            let x = (lp & 0xFFFF) as i16 as f32;
            let y = ((lp >> 16) & 0xFFFF) as i16 as f32;
            let hit = APP.with(|a| {
                let mut a = a.borrow_mut();
                let Some(app) = a.as_mut() else { return false };
                let (x, y) = (x / app.scale, y / app.scale);
                if !app.player.loaded() || y < 66.0 || !(108.0..252.0).contains(&x) { return false; }
                match ((x - 108.0) / 48.0) as u32 {
                    0 => app.player.skip(-1),
                    1 => app.player.toggle(),
                    _ => app.player.skip(1),
                }
                true
            });
            // Di luar tombol: seret island.
            if !hit { SendMessageW(hwnd, WM_NCLBUTTONDOWN, HTCAPTION as usize, 0); }
        }
        WM_DESTROY => PostQuitMessage(0),
        _ => return DefWindowProcW(hwnd, msg, wp, lp),
    }
    0
}

fn main() {
    unsafe {
        SetProcessDPIAware();
        let scale = GetDpiForSystem() as f32 / 96.0;
        let (w, h) = ((360.0 * scale) as i32, (96.0 * scale) as i32);
        let (x, y) = ((GetSystemMetrics(SM_CXSCREEN) - w) / 2, (8.0 * scale) as i32);

        let inst = GetModuleHandleW(null());
        let mut wc: WNDCLASSW = mem::zeroed();
        wc.lpfnWndProc = Some(wndproc);
        wc.hInstance = inst;
        wc.hCursor = LoadCursorW(null_mut(), IDC_ARROW);
        wc.lpszClassName = w!("IslandCapsule");
        RegisterClassW(&wc);
        let hwnd = CreateWindowExW(
            WS_EX_LAYERED | WS_EX_TOPMOST | WS_EX_TOOLWINDOW | WS_EX_NOACTIVATE,
            wc.lpszClassName, w!("Island"), WS_POPUP, x, y, w, h,
            null_mut(), null_mut(), inst, null());
        if hwnd.is_null() { return; }

        let dc = CreateCompatibleDC(null_mut());
        let mut bi: BITMAPINFO = mem::zeroed();
        bi.bmiHeader = BITMAPINFOHEADER { biSize: mem::size_of::<BITMAPINFOHEADER>() as u32,
            biWidth: w, biHeight: -h, biPlanes: 1, biBitCount: 32, ..mem::zeroed() };
        let mut bits = null_mut();
        let bmp = CreateDIBSection(dc, &bi, DIB_RGB_COLORS, &mut bits, null_mut(), 0);
        if bmp.is_null() { return; }
        SelectObject(dc, bmp);
        SelectObject(dc, font(scale));
        SetBkMode(dc, TRANSPARENT as _);

        APP.with(|a| *a.borrow_mut() = Some(App { eyes: eyes::Eyes::new(), last: None, scale,
            w, h, x, y, dc, px: bits.cast(), ticks: 0, hidden: false,
            player: Default::default(), meter: audio::Meter::new(), bars: [0.0; 12],
            notes: null_mut(), saved: String::new() }));
        ShowWindow(hwnd, SW_SHOWNOACTIVATE);
        SetTimer(hwnd, 1, 33, None);

        let mut msg: MSG = mem::zeroed();
        while GetMessageW(&mut msg, null_mut(), 0, 0) > 0 { TranslateMessage(&msg); DispatchMessageW(&msg); }
    }
}
