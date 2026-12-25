use std::{ffi::c_void, mem, ptr::null_mut};
use windows_sys::{core::GUID, Win32::{Media::Multimedia::{mciGetErrorStringW, mciSendStringW}, System::Com::*}};

pub fn wide(s: &str) -> Vec<u16> { s.encode_utf16().chain([0]).collect() }

fn mci(cmd: &str) -> String {
    let mut out = [0u16; 128];
    unsafe { mciSendStringW(wide(cmd).as_ptr(), out.as_mut_ptr(), 128, null_mut()); }
    String::from_utf16_lossy(&out).trim_end_matches('\0').to_string()
}

#[derive(Default)]
pub struct Player { list: Vec<String>, i: usize, pub playing: bool, len: u32, lyrics: Vec<(u32, String)>, error: String }

impl Player {
    pub fn loaded(&self) -> bool { !self.list.is_empty() }
    pub fn load(&mut self, list: Vec<String>) { self.list = list; self.start(0); }

    fn start(&mut self, i: usize) {
        self.i = i;
        mci("close m");
        let path = self.list[i].clone();
        // MCI sering menolak MP3 bertag sampul besar: coba lagi tanpa tag ID3.
        let result = open(&path).or_else(|e| match strip_id3(&path) { Some(p) => open(&p), None => Err(e) });
        let result = result.and_then(|_| mci_try("set m time format milliseconds"))
            .and_then(|_| mci_try("play m"));
        self.error = result.err().unwrap_or_default();
        self.len = mci("status m length").parse().unwrap_or(0);
        self.playing = self.error.is_empty();
        self.lyrics = find_lrc(&path).map(|p| {
            let bytes = std::fs::read(p).unwrap_or_default();
            String::from_utf8_lossy(&bytes).lines().filter_map(|l| {
                let (time, text) = l.trim_start_matches('\u{feff}').strip_prefix('[')?.split_once(']')?;
                let (m, s) = time.split_once(':')?;
                let ms = m.parse::<u32>().ok()? * 60_000 + (s.parse::<f32>().ok()? * 1000.0) as u32;
                Some((ms, text.trim().to_string()))
            }).collect::<Vec<(u32, String)>>()
        }).unwrap_or_default();
    }

    pub fn toggle(&mut self) {
        if !self.loaded() { return; }
        let pos: u32 = mci("status m position").parse().unwrap_or(0);
        if self.playing { mci("pause m"); }
        else if pos + 300 >= self.len { mci("play m from 0"); }
        else { mci("resume m"); }
        self.playing = !self.playing;
    }

    pub fn skip(&mut self, step: isize) {
        if self.loaded() {
            let n = self.list.len() as isize;
            self.start((self.i as isize + step).rem_euclid(n) as usize);
        }
    }

    /// Lanjut otomatis; kembalikan (posisi, durasi) dalam milidetik.
    pub fn update(&mut self) -> (u32, u32) {
        if !self.loaded() { return (0, 0); }
        let pos: u32 = mci("status m position").parse().unwrap_or(0);
        if self.playing && self.len > 0 && pos + 300 >= self.len {
            if self.i + 1 < self.list.len() { self.skip(1) } else { self.playing = false }
        }
        (pos, self.len)
    }

    pub fn seek(&mut self, f: f32) {
        if !self.loaded() { return; }
        let ms = (self.len as f32 * f.clamp(0.0, 0.99)) as u32;
        mci(&format!("play m from {ms}"));
        self.playing = true;
    }

    /// (artis, judul) dari nama file "Artis - Judul.mp3".
    pub fn meta(&self) -> (String, String) {
        let name = self.list.get(self.i).and_then(|p| std::path::Path::new(p).file_stem())
            .map(|s| s.to_string_lossy().into_owned()).unwrap_or_default();
        if !self.error.is_empty() { return ("Gagal memutar".into(), self.error.clone()); }
        match name.split_once(" - ") {
            Some((a, t)) => (a.into(), t.into()),
            None => ("MP3".into(), name),
        }
    }

    /// Baris lirik sebelumnya, sekarang, berikutnya.
    pub fn lines(&self, pos: u32) -> [String; 3] {
        let next = self.lyrics.iter().position(|l| l.0 > pos).unwrap_or(self.lyrics.len());
        let get = |back: usize| next.checked_sub(back).and_then(|i| self.lyrics.get(i))
            .map(|l| l.1.clone()).unwrap_or_default();
        [get(2), get(1), get(0)]
    }
}

fn mci_try(cmd: &str) -> Result<(), String> {
    unsafe {
        let code = mciSendStringW(wide(cmd).as_ptr(), null_mut(), 0, null_mut());
        if code == 0 { return Ok(()); }
        let mut text = [0u16; 128];
        mciGetErrorStringW(code, text.as_mut_ptr(), 128);
        Err(format!("{code}: {}", String::from_utf16_lossy(&text).trim_end_matches('\0')))
    }
}

fn open(path: &str) -> Result<(), String> {
    mci_try(&format!("open \"{path}\" type mpegvideo alias m"))
}

fn strip_id3(path: &str) -> Option<String> {
    let data = std::fs::read(path).ok()?;
    if data.len() < 10 || &data[..3] != b"ID3" { return None; }
    let size = data[6..10].iter().fold(0usize, |n, &b| (n << 7) | (b & 0x7F) as usize) + 10;
    let out = std::env::temp_dir().join("island-play.mp3");
    std::fs::write(&out, data.get(size..)?).ok()?;
    Some(out.to_string_lossy().into_owned())
}

/// Nama sama persis, atau judulnya sama (bagian setelah "Artis - ").
fn find_lrc(mp3: &str) -> Option<std::path::PathBuf> {
    let path = std::path::Path::new(mp3);
    let exact = path.with_extension("lrc");
    if exact.exists() { return Some(exact); }
    let title = |p: &std::path::Path| p.file_stem().map(|s| {
        let s = s.to_string_lossy().to_lowercase();
        s.split_once(" - ").map(|x| x.1.to_string()).unwrap_or(s)
    });
    let wanted = title(path);
    std::fs::read_dir(path.parent()?).ok()?.flatten().map(|e| e.path())
        .find(|p| p.extension().is_some_and(|x| x.eq_ignore_ascii_case("lrc")) && title(p) == wanted)
}

unsafe fn method<F>(obj: *mut c_void, i: usize) -> F {
    mem::transmute_copy(&*(*(obj as *const *const usize)).add(i))
}

/// Level suara sistem yang sebenarnya (WASAPI IAudioMeterInformation).
pub struct Meter(*mut c_void);

impl Meter {
    pub unsafe fn new() -> Self {
        CoInitializeEx(std::ptr::null(), COINIT_APARTMENTTHREADED as u32);
        let class = GUID::from_u128(0xBCDE0395_E52F_467C_8E3D_C4579291692E);
        let iid_enum = GUID::from_u128(0xA95664D2_9614_4F35_A746_DE8DB63617E6);
        let iid_meter = GUID::from_u128(0xC02216F6_8C67_4B5B_9D00_D008E73E0064);
        let (mut en, mut dev, mut meter) = (null_mut(), null_mut(), null_mut());
        if CoCreateInstance(&class, null_mut(), CLSCTX_ALL, &iid_enum, &mut en) >= 0 {
            let get: unsafe extern "system" fn(*mut c_void, i32, i32, *mut *mut c_void) -> i32 = method(en, 4);
            if get(en, 0, 0, &mut dev) >= 0 {
                let activate: unsafe extern "system" fn(*mut c_void, *const GUID, u32, *const c_void, *mut *mut c_void) -> i32 = method(dev, 3);
                activate(dev, &iid_meter, CLSCTX_ALL, std::ptr::null(), &mut meter);
            }
        }
        Meter(meter)
    }

    pub unsafe fn peak(&self) -> f32 {
        let mut v = 0.0;
        if !self.0.is_null() {
            let get: unsafe extern "system" fn(*mut c_void, *mut f32) -> i32 = method(self.0, 3);
            get(self.0, &mut v);
        }
        v
    }
}
