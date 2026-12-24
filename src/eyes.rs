//! Logika mata, murni Rust tanpa Win32 supaya bisa dites.
#[derive(Clone, Copy, PartialEq, Debug)]
pub enum Mode { Asleep, Waking, Awake, Looking }

#[derive(Clone, Copy, PartialEq)]
pub struct Frame {
    pub open: [f32; 2],
    pub look: (f32, f32),
    pub tear: Option<f32>,
}

pub struct Eyes { pub mode: Mode, t: f32, idle: f32, hover: f32, clock: f32, look: (f32, f32) }

impl Eyes {
    pub fn new() -> Self {
        Self { mode: Mode::Asleep, t: 0.0, idle: 0.0, hover: 0.0, clock: 0.0, look: (0.0, 0.0) }
    }

    fn set(&mut self, mode: Mode) {
        self.mode = mode;
        self.t = 0.0;
        self.idle = 0.0;
        self.hover = 0.0;
    }

    /// dx, dy: posisi kursor relatif ke tengah kapsul (piksel logis).
    pub fn step(&mut self, dt: f32, dx: f32, dy: f32) -> Frame {
        self.t += dt;
        self.clock += dt;
        let near = dx.abs() < 180.0 && dy.abs() < 110.0;
        match self.mode {
            Mode::Asleep if near => self.set(Mode::Waking),
            Mode::Waking if self.t >= 1.4 => self.set(Mode::Awake),
            Mode::Awake => {
                self.idle = if near { 0.0 } else { self.idle + dt };
                if self.idle >= 4.0 { self.set(Mode::Looking) }
            }
            Mode::Looking if near => self.set(Mode::Awake),
            Mode::Looking if self.t >= 3.2 => self.set(Mode::Asleep),
            _ => {}
        }

        let follow = ((dx / 25.0).clamp(-7.0, 7.0), (dy / 25.0).clamp(-6.0, 6.0));
        let blink = if self.clock % 3.5 > 3.36 { 0.0 } else { 1.0 };
        let ramp = |from: f32| ((self.t - from) / 0.35).clamp(0.0, 1.0);
        let (open, target) = match self.mode {
            Mode::Asleep => ([0.0; 2], (0.0, 0.0)),
            // Bangun bertahap: mata kiri mengintip dulu, baru kanan.
            Mode::Waking => ([ramp(0.0), ramp(0.9)], follow),
            Mode::Awake => ([blink; 2], follow),
            Mode::Looking => {
                let x = if self.t < 1.2 { -7.0 } else if self.t < 2.4 { 7.0 } else { 0.0 };
                ([blink; 2], (x, 0.0))
            }
        };

        let k = (dt * 12.0).min(1.0);
        let ease = |a: f32, b: f32| if (b - a).abs() < 0.05 { b } else { a + (b - a) * k };
        self.look = (ease(self.look.0, target.0), ease(self.look.1, target.1));

        let over = self.mode == Mode::Awake && dx.abs() < 50.0 && dy.abs() < 24.0;
        self.hover = if over { self.hover + dt } else { 0.0 };
        let tear = (self.hover >= 2.0).then(|| ((self.hover - 2.0) / 0.8).fract());

        Frame { open, look: self.look, tear }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn run(e: &mut Eyes, secs: f32, dx: f32) -> Frame {
        let mut f = e.step(0.0, dx, 0.0);
        for _ in 0..(secs * 20.0) as u32 { f = e.step(0.05, dx, 0.0); }
        f
    }

    #[test]
    fn wakes_one_eye_first() {
        let f = run(&mut Eyes::new(), 0.5, 0.0);
        assert!(f.open[0] > 0.9 && f.open[1] == 0.0);
    }

    #[test]
    fn looks_around_then_sleeps() {
        let mut e = Eyes::new();
        run(&mut e, 2.0, 0.0);
        run(&mut e, 4.5, 999.0);
        assert_eq!(e.mode, Mode::Looking);
        run(&mut e, 4.0, 999.0);
        assert_eq!(e.mode, Mode::Asleep);
    }

    #[test]
    fn cries_when_cursor_stays() {
        let mut e = Eyes::new();
        assert!(run(&mut e, 2.0, 0.0).tear.is_none());
        assert!(run(&mut e, 2.5, 0.0).tear.is_some());
    }
}
