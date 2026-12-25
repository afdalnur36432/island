#![windows_subsystem = "windows"]
mod audio;
mod eyes;

use audio::wide;
use std::{cell::RefCell, mem, ptr::{null, null_mut}};
use windows_sys::{w, Win32::{Foundation::*, Graphics::Gdi::*, System::LibraryLoader::GetModuleHandleW,
    UI::{Controls::Dialogs::*, HiDpi::GetDpiForSystem, Shell::*, WindowsAndMessaging::*}}};

#[link(name = "kernel32")]
extern "system" { fn GetLocalTime(t: *mut [u16; 8]); }

#[repr(C)]
struct Browse { owner: HWND, root: *const u8, name: *mut u16, title: *const u16, flags: u32,
    callback: *const u8, param: isize, image: i32 }

#[link(name = "shell32")]
extern "system" {
    fn SHBrowseForFolderW(b: *const Browse) -> *mut std::ffi::c_void;
    fn SHGetPathFromIDListW(id: *const std::ffi::c_void, path: *mut u16) -> i32;
}

/// Pilih folder, ambil semua MP3 di dalamnya (urut nama).
unsafe fn pick_folder() -> Vec<String> {
    let (mut name, mut path) = ([0u16; 260], [0u16; 260]);
    let title = wide("Pilih folder musik");
    let b = Browse { owner: null_mut(), root: null(), name: name.as_mut_ptr(), title: title.as_ptr(),
        flags: 0x41, callback: null(), param: 0, image: 0 };
    let id = SHBrowseForFolderW(&b);
    if id.is_null() { return Vec::new(); }
    let ok = SHGetPathFromIDListW(id, path.as_mut_ptr()) != 0;
    windows_sys::Win32::System::Com::CoTaskMemFree(id);
    if !ok { return Vec::new(); }
    let end = path.iter().position(|&c| c == 0).unwrap_or(0);
    let Ok(dir) = std::fs::read_dir(String::from_utf16_lossy(&path[..end])) else { return Vec::new() };
    let mut list: Vec<String> = dir.flatten().map(|e| e.path())
        .filter(|p| p.extension().is_some_and(|x| x.eq_ignore_ascii_case("mp3")))
        .map(|p| p.to_string_lossy().into_owned()).collect();
    list.sort();
    list
}

const W: f32 = 740.0;
const H: f32 = 390.0;
type Rc = [f32; 4]; // x, y, lebar, tinggi (piksel logis)

struct App { eyes: eyes::Eyes, scale: f32, x: i32, y: i32, dc: HDC, px: *mut u32, fonts: [HFONT; 4],
    size: (f32, f32), away: f32, open: bool, mute_hover: bool, tab: u8, show_lyrics: bool,
    ticks: u32, hidden: bool, player: audio::Player, meter: audio::Meter, bars: [f32; 9],
    notes: HWND, saved: String, hits: Vec<(Rc, u32)>, last: Option<eyes::Frame> }

thread_local!(static APP: RefCell<Option<App>> = RefCell::new(None));

struct Ui<'a> { buf: &'a mut [u32], s: f32, texts: Vec<(String, Rc, u32, usize, u32)> }

impl Ui<'_> {
    /// Persegi membulat anti-alias, gradasi mendatar c1 ke c2.
    fn fill(&mut self, r: Rc, rad: f32, c1: u32, c2: u32, op: f32) {
        let s = self.s;
        let (w, h) = ((W * s) as i32, (H * s) as i32);
        let (hw, hh) = (r[2] * s / 2.0, r[3] * s / 2.0);
        let (cx, cy) = (r[0] * s + hw, r[1] * s + hh);
        let rad = (rad * s).min(hw).min(hh);
        for y in ((cy - hh) as i32).max(0)..((cy + hh) as i32 + 1).min(h) {
            for x in ((cx - hw) as i32).max(0)..((cx + hw) as i32 + 1).min(w) {
                let qx = (x as f32 + 0.5 - cx).abs() - (hw - rad);
                let qy = (y as f32 + 0.5 - cy).abs() - (hh - rad);
                let d = qx.max(0.0).hypot(qy.max(0.0)) + qx.max(qy).min(0.0) - rad;
                let a = (0.5 - d).clamp(0.0, 1.0) * op;
                if a <= 0.0 { continue; }
                let t = ((x as f32 - cx + hw) / (2.0 * hw)).clamp(0.0, 1.0);
                let p = &mut self.buf[(y * w + x) as usize];
                let mut out = 0;
                for sh in [0, 8, 16, 24] {
                    let src = if sh == 24 { 255.0 } else {
                        ((c1 >> sh) & 255) as f32 * (1.0 - t) + ((c2 >> sh) & 255) as f32 * t };
                    out |= ((src * a + ((*p >> sh) & 255) as f32 * (1.0 - a)).round() as u32) << sh;
                }
                *p = out;
            }
        }
    }
    fn rect(&mut self, r: Rc, rad: f32, c: u32) { self.fill(r, rad, c, c, 1.0) }
    fn text(&mut self, s: impl Into<String>, r: Rc, color: u32, font: usize) {
        self.texts.push((s.into(), r, color, font, DT_LEFT | DT_VCENTER | DT_SINGLELINE | DT_END_ELLIPSIS));
    }
    fn icon(&mut self, glyph: &str, r: Rc, color: u32) {
        self.texts.push((glyph.into(), r, color, 3, DT_CENTER | DT_VCENTER | DT_SINGLELINE));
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

unsafe fn make_font(s: f32, size: f32, weight: i32, face: *const u16) -> HFONT {
    CreateFontW((-size * s) as i32, 0, 0, 0, weight, 0, 0, 0, DEFAULT_CHARSET as _, 0, 0,
        ANTIALIASED_QUALITY as _, 0, face)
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

unsafe fn command(hwnd: HWND, id: u32) {
    // Dialog dibuka tanpa meminjam state supaya timer tetap jalan.
    let files = match id { 1 => pick_files(), 11 => pick_folder(), _ => Vec::new() };
    APP.with(|a| if let Some(app) = a.borrow_mut().as_mut() {
        match id {
            1 | 11 => if !files.is_empty() { app.player.load(files); app.tab = 0; },
            2 => { app.tab = 1; app.open = true; }
            3 => { save_notes(app); DestroyWindow(hwnd); }
            4 => app.tab = 0,
            5 => app.player.skip(-1),
            6 => app.player.toggle(),
            7 => app.player.skip(1),
            8 => app.show_lyrics = !app.show_lyrics,
            9 => { app.open = false; app.tab = 0; app.mute_hover = true; }
            _ => {}
        }
    });
}

unsafe fn menu(hwnd: HWND) {
    let m = CreatePopupMenu();
    for (id, name) in [(11, "Buka folder..."), (1, "Buka MP3..."), (2, "Catatan"), (3, "Keluar")] {
        AppendMenuW(m, MF_STRING, id, wide(name).as_ptr());
    }
    let mut c = POINT { x: 0, y: 0 };
    GetCursorPos(&mut c);
    SetForegroundWindow(hwnd);
    let id = TrackPopupMenu(m, TPM_RETURNCMD, c.x, c.y, 0, hwnd, null());
    DestroyMenu(m);
    command(hwnd, id as u32);
}

unsafe fn tick(hwnd: HWND, app: &mut App) {
    app.ticks += 1;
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
    let (pos, len) = app.player.update();
    if app.hidden { ShowWindow(app.notes, SW_HIDE); return; }

    let mut r: RECT = mem::zeroed();
    GetWindowRect(hwnd, &mut r);
    (app.x, app.y) = (r.left, r.top);
    let s = app.scale;
    let mut c = POINT { x: 0, y: 0 };
    GetCursorPos(&mut c);
    let (mx, my) = ((c.x - app.x) as f32 / s, (c.y - app.y) as f32 / s);

    // Lebar saat di-hover, mengecil setelah kursor pergi.
    let (cw, ch) = app.size;
    let over = (mx - W / 2.0).abs() < cw / 2.0 && my > 8.0 && my < 8.0 + ch;
    app.away = if over { 0.0 } else { app.away + 0.033 };
    if !over { app.mute_hover = false; }
    let music = app.player.loaded();
    if over && music && !app.mute_hover { app.open = true; }
    if app.away > 0.7 && app.tab == 0 { app.open = false; }
    let lyrics = app.player.lines(pos);
    let has_lyrics = app.show_lyrics && lyrics.iter().any(|l| !l.is_empty());
    let target = if !app.open { if music { (390.0, 64.0) } else { (248.0, 64.0) } }
        else if app.tab == 1 { (460.0, 360.0) }
        else if has_lyrics { (720.0, 340.0) } else { (460.0, 330.0) };
    let ease = |a: f32, b: f32| if (b - a).abs() < 1.0 { b } else { a + (b - a) * 0.3 };
    let size = (ease(cw, target.0), ease(ch, target.1));
    let settled = size == target;
    let moved = size != app.size;
    app.size = size;

    let (cw, ch) = size;
    let (l, t) = ((W - cw) / 2.0, 8.0);
    let idle = !app.open && !music;
    let f = app.eyes.step(0.033, mx - W / 2.0, my - 40.0);
    if idle && !moved && app.last == Some(f) { ShowWindow(app.notes, SW_HIDE); return; }
    app.last = idle.then_some(f);

    app.bars.rotate_left(1);
    app.bars[8] = if app.player.playing { app.meter.peak() } else { 0.0 };
    let buf = std::slice::from_raw_parts_mut(app.px, (W * s) as usize * (H * s) as usize);
    buf.fill(0);
    let mut ui = Ui { buf, s, texts: Vec::new() };
    let mut hits = Vec::new();
    let rad = (ch / 2.0).min(34.0);
    for (grow, op) in [(7.0, 0.04), (5.0, 0.07), (3.0, 0.13), (1.5, 0.8)] {
        ui.fill([l - grow, t - grow, cw + grow * 2.0, ch + grow * 2.0], rad + grow, 0xF2F6F4, 0xF2F6F4, op);
    }
    ui.fill([l, t, cw, ch], rad, if music { 0x0D3321 } else { 0x07080A }, 0x020303, 1.0);

    if idle {
        for (i, side) in [-1.0f32, 1.0].into_iter().enumerate() {
            let x = W / 2.0 + side * 24.0 + f.look.0;
            let hh = 2.0 + f.open[i] * 11.0;
            ui.rect([x - 9.0, 40.0 + f.look.1 - hh, 18.0, hh * 2.0], 9.0, 0xF5F6F8);
            if let Some(k) = f.tear {
                ui.rect([x - 3.0 + side * 6.0, 52.0 + k * 10.0, 6.0, 8.0], 3.0, 0x62C6FF);
            }
        }
    } else {
        let (artist, title) = app.player.meta();
        let bx = if app.open { l + cw - 108.0 } else { l + cw - 68.0 };
        let by = if app.open { t + 26.0 } else { t + 32.0 };
        for (i, v) in app.bars.iter().enumerate() {
            let h = 3.0 + v.sqrt() * 16.0;
            ui.rect([bx + i as f32 * 5.0, by - h / 2.0, 3.0, h], 1.5, 0x4FD08A);
        }
        if !app.open {
            ui.rect([l + 16.0, t + 14.0, 36.0, 36.0], 18.0, 0x1F5A3C);
            ui.icon("\u{E8D6}", [l + 16.0, t + 14.0, 36.0, 36.0], 0xFFFFFF);
            ui.text(artist, [l + 66.0, t + 11.0, cw - 146.0, 20.0], 0x9AA5A0, 0);
            ui.text(title, [l + 66.0, t + 31.0, cw - 146.0, 22.0], 0xFFFFFF, 1);
        } else if settled {
            let mut now = [0u16; 8];
            GetLocalTime(&mut now);
            ui.text(format!("{:02}:{:02}", now[4], now[5]), [l + 28.0, t + 16.0, 80.0, 20.0], 0xFFFFFF, 1);
            let close = [l + cw - 48.0, t + 12.0, 32.0, 30.0];
            ui.rect(close, 10.0, 0x1C1F1E);
            ui.icon("\u{E921}", close, 0xFFFFFF);
            hits.push((close, 9));

            if app.tab == 1 {
                ui.text("Catatan cepat", [l + 26.0, t + 50.0, 300.0, 34.0], 0xFFFFFF, 2);
                ui.rect([l + 24.0, t + 92.0, cw - 48.0, ch - 168.0], 18.0, 0x171717);
            } else if !music {
                ui.text("Belum ada lagu. Klik ikon folder di bawah.", [l + 60.0, t + 130.0, 360.0, 30.0], 0xC0C8C4, 1);
            } else {
                ui.fill([l + 28.0, t + 62.0, 80.0, 80.0], 16.0, 0x6F9A80, 0x3A3F3D, 1.0);
                ui.icon("\u{E8D6}", [l + 28.0, t + 62.0, 80.0, 80.0], 0xFFFFFF);
                ui.text(title, [l + 124.0, t + 70.0, 310.0, 30.0], 0xFFFFFF, 2);
                ui.text(artist, [l + 124.0, t + 104.0, 310.0, 22.0], 0x9AA5A0, 0);
                let done = if len > 0 { (pos as f32 / len as f32).min(1.0) } else { 0.0 };
                ui.rect([l + 28.0, t + 170.0, 404.0, 5.0], 2.5, 0x3A403D);
                ui.rect([l + 28.0, t + 170.0, 404.0 * done, 5.0], 2.5, 0xD8E0DC);
                ui.rect([l + 22.0 + 404.0 * done, t + 166.0, 13.0, 13.0], 6.5, 0xFFFFFF);
                hits.push(([l + 28.0, t + 160.0, 404.0, 24.0], 10));
                let clock = |ms: u32| format!("{:02}:{:02}", ms / 60000, ms / 1000 % 60);
                ui.text(clock(pos), [l + 28.0, t + 182.0, 60.0, 20.0], 0x9AA5A0, 0);
                ui.text(format!("-{}", clock(len.saturating_sub(pos))), [l + 386.0, t + 182.0, 60.0, 20.0], 0x9AA5A0, 0);
                let play = if app.player.playing { "\u{E769}" } else { "\u{E768}" };
                for (i, (g, id)) in [("\u{E8BD}", 8), ("\u{E892}", 5), (play, 6), ("\u{E893}", 7)].into_iter().enumerate() {
                    let b = [l + 124.0 + i as f32 * 56.0, t + 208.0, 42.0, 40.0];
                    if id == 8 && app.show_lyrics { ui.rect(b, 14.0, 0xE8ECEA); }
                    ui.icon(g, b, if id == 8 && app.show_lyrics { 0x111111 } else { 0xFFFFFF });
                    hits.push((b, id));
                }
                if has_lyrics {
                    let x = l + 492.0;
                    let wide_w = cw - 512.0;
                    ui.rect([l + 466.0, t + 62.0, 1.0, 188.0], 0.0, 0x2C3A33);
                    ui.text(lyrics[0].clone(), [x, t + 70.0, wide_w, 24.0], 0x7F8A85, 0);
                    ui.texts.push((lyrics[1].clone(), [x, t + 112.0, wide_w, 90.0], 0xFFFFFF, 2, DT_WORDBREAK));
                    ui.text(lyrics[2].clone(), [x, t + 218.0, wide_w, 24.0], 0x9AA5A0, 0);
                }
            }
            let dx = W / 2.0 - 143.0;
            let dy = t + ch - 62.0;
            ui.rect([dx, dy, 286.0, 48.0], 18.0, 0x171A19);
            for (i, (g, id)) in [("\u{E8D6}", 4), ("\u{E70F}", 2), ("\u{E8B7}", 11), ("\u{E8E5}", 1), ("\u{E711}", 3)].into_iter().enumerate() {
                let b = [dx + 8.0 + i as f32 * 55.0, dy + 5.0, 50.0, 38.0];
                let active = (id == 4 && app.tab == 0) || (id == 2 && app.tab == 1);
                if active { ui.rect(b, 13.0, 0xE8ECEA); }
                ui.icon(g, b, if active { 0x111111 } else { 0xFFFFFF });
                hits.push((b, id));
            }
        }
    }
    app.hits = hits;

    // Teks digambar GDI setelah semua bentuk, lalu alpha dipulihkan.
    let alpha: Vec<u32> = ui.buf.iter().map(|p| *p & 0xFF00_0000).collect();
    for (text, r, color, font, flags) in ui.texts.drain(..) {
        if text.is_empty() { continue; }
        let mut rc = RECT { left: (r[0] * s) as i32, top: (r[1] * s) as i32,
            right: ((r[0] + r[2]) * s) as i32, bottom: ((r[1] + r[3]) * s) as i32 };
        let v: Vec<u16> = text.encode_utf16().collect();
        SelectObject(app.dc, app.fonts[font]);
        SetTextColor(app.dc, ((color & 255) << 16) | (color & 0xFF00) | (color >> 16)); // RGB ke BGR
        DrawTextW(app.dc, v.as_ptr(), v.len() as i32, &mut rc, flags | DT_NOPREFIX);
    }
    GdiFlush();
    for (p, a) in ui.buf.iter_mut().zip(alpha) { *p = (*p & 0x00FF_FFFF) | a; }

    let size = SIZE { cx: (W * s) as i32, cy: (H * s) as i32 };
    let origin = POINT { x: 0, y: 0 };
    let blend = BLENDFUNCTION { BlendOp: AC_SRC_OVER as u8, BlendFlags: 0,
        SourceConstantAlpha: 255, AlphaFormat: AC_SRC_ALPHA as u8 };
    UpdateLayeredWindow(hwnd, null_mut(), null(), &size, app.dc, &origin, 0, &blend, ULW_ALPHA);

    // Kotak catatan menempel di atas panel.
    if app.open && app.tab == 1 && settled {
        if IsWindow(app.notes) == 0 {
            app.saved = std::fs::read_to_string(notes_path()).unwrap_or_default();
            app.notes = CreateWindowExW(WS_EX_TOPMOST | WS_EX_TOOLWINDOW, w!("EDIT"), w!(""),
                WS_POPUP | (ES_MULTILINE | ES_AUTOVSCROLL) as u32, 0, 0, 10, 10,
                hwnd, null_mut(), GetModuleHandleW(null()), null());
            SendMessageW(app.notes, 0xC5, 0x100000, 0); // EM_SETLIMITTEXT
            SendMessageW(app.notes, WM_SETFONT, app.fonts[1] as usize, 1);
            SetWindowTextW(app.notes, wide(&app.saved).as_ptr());
        }
        if IsWindowVisible(app.notes) == 0 || moved {
            SetWindowPos(app.notes, HWND_TOPMOST, app.x + ((l + 38.0) * s) as i32,
                app.y + ((t + 104.0) * s) as i32, ((cw - 76.0) * s) as i32, ((ch - 192.0) * s) as i32,
                SWP_SHOWWINDOW);
        }
    } else {
        ShowWindow(app.notes, SW_HIDE);
    }
}

unsafe extern "system" fn wndproc(hwnd: HWND, msg: u32, wp: WPARAM, lp: LPARAM) -> LRESULT {
    match msg {
        WM_TIMER => APP.with(|a| {
            if let Ok(mut a) = a.try_borrow_mut() {
                if let Some(app) = a.as_mut() { tick(hwnd, app) }
            }
        }),
        WM_CTLCOLOREDIT => {
            let dc = wp as HDC;
            SetTextColor(dc, 0x00F0F0F0);
            SetBkColor(dc, 0x00171717);
            SetDCBrushColor(dc, 0x00171717);
            return GetStockObject(DC_BRUSH) as LRESULT;
        }
        WM_RBUTTONUP => menu(hwnd),
        WM_LBUTTONDOWN => {
            let x = (lp & 0xFFFF) as i16 as f32;
            let y = ((lp >> 16) & 0xFFFF) as i16 as f32;
            let id = APP.with(|a| {
                let mut a = a.borrow_mut();
                let Some(app) = a.as_mut() else { return 0 };
                let (x, y) = (x / app.scale, y / app.scale);
                let hit = app.hits.iter()
                    .find(|(r, _)| x >= r[0] && x < r[0] + r[2] && y >= r[1] && y < r[1] + r[3]).copied();
                match hit {
                    Some((r, 10)) => { app.player.seek((x - r[0]) / r[2]); 10 }
                    Some((_, id)) => id,
                    None if !app.open && !app.player.loaded() => { app.open = true; app.away = 0.0; 4 }
                    None => 0,
                }
            });
            if id == 0 { SendMessageW(hwnd, WM_NCLBUTTONDOWN, HTCAPTION as usize, 0); }
            else { command(hwnd, id); }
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
        let (w, h) = ((W * scale) as i32, (H * scale) as i32);
        let (x, y) = ((GetSystemMetrics(SM_CXSCREEN) - w) / 2, 0);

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
        SetBkMode(dc, TRANSPARENT as _);

        let ui = w!("Segoe UI");
        let fonts = [make_font(scale, 14.0, 400, ui), make_font(scale, 16.0, 600, ui),
            make_font(scale, 22.0, 700, ui), make_font(scale, 17.0, 400, w!("Segoe MDL2 Assets"))];
        APP.with(|a| *a.borrow_mut() = Some(App { eyes: eyes::Eyes::new(), scale, x, y, dc,
            px: bits.cast(), fonts, size: (248.0, 64.0), away: 0.0, open: false, mute_hover: false,
            tab: 0, show_lyrics: true, ticks: 0, hidden: false, player: Default::default(),
            meter: audio::Meter::new(), bars: [0.0; 9], notes: null_mut(), saved: String::new(),
            hits: Vec::new(), last: None }));
        ShowWindow(hwnd, SW_SHOWNOACTIVATE);
        SetTimer(hwnd, 1, 33, None);

        let mut msg: MSG = mem::zeroed();
        while GetMessageW(&mut msg, null_mut(), 0, 0) > 0 {
            TranslateMessage(&msg);
            DispatchMessageW(&msg);
        }
    }
}
