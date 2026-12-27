//! The Drakonyx logo in particles: a dragon's eye over the name, on new tabs. It zooms in from a point, a band of
//! light sweeps across, dots spring away from the mouse, the eye glances about, and now and then it swirls into a turning globe and back.
//! Drawn without the web engine. It runs only while it can be seen and Drakonyx is in use, and keeps nothing in memory otherwise.

use crate::ui::bg;
use std::{cell::RefCell, f32::consts::{PI, TAU}, time::Instant};
use windows::core::w;
use windows::Win32::{
    Foundation::*,
    Graphics::Gdi::*,
    System::{SystemInformation::GetTickCount, Threading::GetCurrentProcessId},
    UI::{Input::KeyboardAndMouse::{GetLastInputInfo, LASTINPUTINFO}, WindowsAndMessaging::*},
};

pub const TIMER: usize = 2;
/// The logo's own units, and the room around it for dots to scatter and sparks to drift.
const W: f32 = 640.0;
const H: f32 = 372.0;
const SIDE: f32 = 110.0;
const ABOVE: f32 = 130.0;
const BELOW: f32 = 40.0;
const NAME: f32 = 604.0; // how wide the name is
const EYE: f32 = 0.98; // the eye is drawn on 440 units
/// The iris and the slit in it: the middle, how far the iris reaches, and half the slit's height and width.
const IRIS: ([f32; 2], f32, [f32; 2]) = ([216., 222.], 70.0, [72.0, 15.0]);
const GLOBE: f32 = 165.0;
/// Seconds of each part.
const ZOOM: f32 = 0.9;
const HOLD: f32 = 10.0;
const FLY: f32 = 1.5;
const SPIN: f32 = 3.5;
const LOOP: f32 = HOLD + FLY + SPIN + FLY;
/// Nobody is looking after this many milliseconds without a key or the mouse.
const AWAY: u32 = 30_000;

/// The eye with its brow, and the opening in it. A start, then curves of two points each.
const LIDS: &[[f32; 2]] = &[[34., 226.], [120., 112.], [246., 112.], [340., 112.], [414., 60.], [396., 150.], [388., 214.], [318., 330.], [206., 330.], [100., 330.], [34., 226.]];
const OPENING: &[[f32; 2]] = &[[74., 226.], [140., 146.], [226., 146.], [306., 146.], [356., 214.], [300., 298.], [206., 298.], [124., 298.], [74., 226.]];
/// The top of the brow, where the sparks come from.
const BROW: [[f32; 2]; 3] = [[246., 112.], [340., 112.], [414., 60.]];

type Rgb = [f32; 3];
/// The eye's colours go from the middle of the iris to the tip of the brow.
struct Colours { letters: Rgb, eye: [Rgb; 4], flight: [Rgb; 2], sweep: Rgb }
const PUBLIC: Colours = Colours { letters: [226., 236., 240.], eye: [[240., 255., 200.], [84., 255., 164.], [20., 196., 200.], [124., 80., 255.]],
    flight: [[170., 255., 214.], [40., 214., 190.]], sweep: [244., 255., 238.] };
const PRIVATE: Colours = Colours { letters: [228., 226., 246.], eye: [[255., 232., 255.], [206., 150., 255.], [138., 92., 255.], [96., 60., 232.]],
    flight: [[200., 184., 255.], [150., 110., 255.]], sweep: [250., 246., 255.] };

struct Dot {
    x: f32, y: f32, globe: Rgb, size: f32, speed: f32, phase: f32, wait: f32, swirl: f32, rnd: f32, colour: Rgb, flight: Rgb,
    /// Whether it is on the iris, which looks about, and how far it moves aside when the slit gets as wide again.
    iris: bool, aside: f32,
}
struct Spark { from: (f32, f32), life: f32, phase: f32, size: f32, sway: f32 }

/// Pixels that Windows can copy to a window.
struct Picture { dc: HDC, bmp: HBITMAP, old: HGDIOBJ, bits: *mut u32, width: i32, height: i32 }
impl Picture {
    fn new(width: i32, height: i32) -> Option<Self> {
        unsafe {
            let info = BITMAPINFO { bmiHeader: BITMAPINFOHEADER { biSize: size_of::<BITMAPINFOHEADER>() as u32, biWidth: width, biHeight: -height, biPlanes: 1, biBitCount: 32, ..Default::default() }, ..Default::default() };
            let mut bits = std::ptr::null_mut();
            let dc = CreateCompatibleDC(None);
            match CreateDIBSection(None, &info, DIB_RGB_COLORS, &mut bits, None, 0) {
                Ok(bmp) if !bits.is_null() => Some(Picture { dc, bmp, old: SelectObject(dc, bmp.into()), bits: bits as _, width, height }),
                _ => { let _ = DeleteDC(dc); None }
            }
        }
    }
    fn pixels(&mut self) -> &mut [u32] {
        unsafe {
            let _ = GdiFlush();
            std::slice::from_raw_parts_mut(self.bits, (self.width * self.height) as usize)
        }
    }
}
impl Drop for Picture {
    fn drop(&mut self) {
        unsafe {
            SelectObject(self.dc, self.old);
            let _ = DeleteObject(self.bmp.into());
            let _ = DeleteDC(self.dc);
        }
    }
}

struct Dust {
    dots: Vec<Dot>, sparks: Vec<Spark>, private: bool, tab: u32,
    at: RECT, scale: f32, picture: Option<Picture>,
    /// The background with the glow, for the strength of glow it was made for.
    base: Vec<u32>, lit: i32, ground: u32, glow: Vec<Rgb>,
    began: Instant, last: Instant, every: u32, still: bool,
    /// Stops on the finished logo, whatever the mouse does.
    calm: bool,
    mouse: Option<(f32, f32)>, held: (f32, f32), force: f32, knocks: Vec<(f32, f32, f32)>,
}
thread_local!(static DUST: RefCell<Option<Dust>> = const { RefCell::new(None) });

/// Shows the logo in this part of the window, or takes it away. It starts anew each time it appears. A calm one only does that.
pub fn show(hwnd: HWND, place: Option<(RECT, bool, u32)>, calm: bool) {
    DUST.with_borrow_mut(|d| {
        let Some((at, private, tab)) = place else {
            if d.take().is_some() {
                unsafe { let _ = KillTimer(Some(hwnd), TIMER); }
            }
            return;
        };
        if d.as_ref().is_none_or(|d| d.private != private) {
            *d = Some(Dust::new(private, 0)); // no tab has this number, so it starts below
        }
        let Some(d) = d else { return };
        d.calm = calm;
        let fresh = std::mem::replace(&mut d.tab, tab) != tab;
        if fresh {
            (d.began, d.last) = (Instant::now(), Instant::now());
            d.knocks.clear();
        }
        if d.at != at {
            d.place(at);
        }
        if fresh || d.lit < 0 || d.ground != bg() {
            d.draw();
        }
        if fresh && !d.still {
            d.set_pace(hwnd, 15); // always comes to the finished logo, even if nobody is there
        }
        d.wake(hwnd);
    })
}

/// Carries on after Drakonyx or the user was away.
pub fn wake(hwnd: HWND) {
    DUST.with_borrow_mut(|d| if let Some(d) = d { d.wake(hwnd) })
}

pub fn mouse(hwnd: HWND, at: Option<(i32, i32)>) {
    DUST.with_borrow_mut(|d| if let Some(d) = d {
        d.mouse = at.filter(|p| !d.calm && p.0 >= d.at.left && p.0 < d.at.right && p.1 >= d.at.top && p.1 < d.at.bottom).map(|p| d.units(p));
        d.wake(hwnd);
    })
}

pub fn knock(at: (i32, i32)) {
    DUST.with_borrow_mut(|d| if let Some(d) = d.as_mut().filter(|d| !d.calm) {
        let ((x, y), t) = (d.units(at), d.seconds());
        if d.knocks.len() > 7 {
            d.knocks.remove(0);
        }
        d.knocks.push((x, y, t));
    })
}

/// The logo at one moment, for tests.
#[cfg(test)]
pub fn hold(at: RECT, private: bool, t: f32) {
    let mut d = Dust::new(private, 1);
    d.place(at);
    d.draw_at(t);
    DUST.set(Some(d));
}

/// Draws the logo as it last was, as part of the whole window.
pub fn paint(target: HDC) {
    DUST.with_borrow(|d| if let Some(d) = d { d.copy(target) })
}

/// The next picture of the animation.
pub fn frame(hwnd: HWND) {
    DUST.with_borrow_mut(|d| if let Some(d) = d {
        d.tick();
        d.draw();
        unsafe {
            let dc = GetDC(Some(hwnd));
            d.copy(dc);
            ReleaseDC(Some(hwnd), dc);
            // It never stops halfway, but on the finished logo.
            let t = d.seconds();
            if !watched(hwnd) {
                d.mouse = None; // left lying on the logo, it would keep the eye awake for ever
            }
            if d.resting(t) && d.gaze(t).1 == 0.0 && (d.calm || !watched(hwnd)) {
                let _ = KillTimer(Some(hwnd), TIMER);
                d.every = 0;
            } else {
                d.set_pace(hwnd, if d.resting(t) { 31 } else { 15 });
            }
        }
    })
}

/// Whether Drakonyx is the program in use, and somebody is there.
fn watched(hwnd: HWND) -> bool {
    unsafe {
        let (mut front, mut input) = (0, LASTINPUTINFO { cbSize: size_of::<LASTINPUTINFO>() as u32, dwTime: 0 });
        GetWindowThreadProcessId(GetForegroundWindow(), Some(&mut front));
        let idle = if GetLastInputInfo(&mut input).as_bool() { GetTickCount().wrapping_sub(input.dwTime) } else { 0 };
        front == GetCurrentProcessId() && idle < AWAY && !IsIconic(hwnd).as_bool()
    }
}

/// Windows' own setting "Animation effects".
fn animations_off() -> bool {
    let mut on = windows::core::BOOL(1);
    unsafe { SystemParametersInfoW(SPI_GETCLIENTAREAANIMATION, 0, Some(&mut on as *mut _ as _), Default::default()).is_ok() && !on.as_bool() }
}

struct Random(u64);
impl Random {
    fn next(&mut self) -> f32 {
        self.0 ^= self.0 << 13;
        self.0 ^= self.0 >> 7;
        self.0 ^= self.0 << 17;
        (self.0 >> 40) as f32 / (1u64 << 24) as f32
    }
    fn between(&mut self, a: f32, b: f32) -> f32 {
        a + (b - a) * self.next()
    }
}

fn curve([a, b, c]: [[f32; 2]; 3], t: f32) -> [f32; 2] {
    let u = 1.0 - t;
    [0, 1].map(|k| u * u * a[k] + 2.0 * u * t * b[k] + t * t * c[k])
}

/// A closed outline as short straight lines.
fn outline(curves: &[[f32; 2]]) -> Vec<[f32; 2]> {
    let mut line = vec![curves[0]];
    for c in curves[1..].chunks_exact(2) {
        let a = *line.last().unwrap();
        line.extend((1..=16).map(|i| curve([a, c[0], c[1]], i as f32 / 16.0)));
    }
    line
}

fn inside(line: &[[f32; 2]], x: f32, y: f32) -> bool {
    line.windows(2).filter(|l| (l[0][1] > y) != (l[1][1] > y) && x < (l[1][0] - l[0][0]) * (y - l[0][1]) / (l[1][1] - l[0][1]) + l[0][0]).count() % 2 == 1
}

/// Every spot of the name DRAKONYX, in the logo's units.
fn letters() -> Vec<(f32, f32)> {
    const FINE: f32 = 2.0;
    let (w, h) = ((W * FINE) as i32, (150.0 * FINE) as i32);
    let Some(mut p) = Picture::new(w, h) else { return vec![] };
    let mut spots: Vec<(i32, i32)> = vec![];
    unsafe {
        let font = CreateFontW(-(110.0 * FINE) as i32, 0, 0, 0, 700, 0, 0, 0, DEFAULT_CHARSET, OUT_DEFAULT_PRECIS, CLIP_DEFAULT_PRECIS, ANTIALIASED_QUALITY, 0, w!("Bahnschrift"));
        let old = SelectObject(p.dc, font.into());
        SetBkMode(p.dc, TRANSPARENT);
        SetTextColor(p.dc, COLORREF(0xffffff));
        let text: Vec<u16> = "DRAKONYX".encode_utf16().collect();
        let mut size = SIZE::default();
        let _ = GetTextExtentPoint32W(p.dc, &text, &mut size);
        // Spread so that the name has the same width with any font.
        let gap = ((NAME * FINE) as i32 - size.cx) / (text.len() as i32 - 1);
        SetTextCharacterExtra(p.dc, gap);
        let _ = TextOutW(p.dc, (w - (NAME * FINE) as i32) / 2, 0, &text);
        SelectObject(p.dc, old);
        let _ = DeleteObject(font.into());
    }
    let px = p.pixels();
    for y in 0..h {
        spots.extend((0..w).filter(|x| px[(y * w + x) as usize] & 0xff > 120).map(|x| (x, y)));
    }
    // The feet of the letters stand on the logo's bottom edge.
    let bottom = spots.last().map_or(0, |s| s.1);
    spots.into_iter().map(|(x, y)| (x as f32 / FINE, H + (y - bottom) as f32 / FINE)).collect()
}

fn clamp(v: f32) -> f32 {
    v.clamp(0.0, 1.0)
}
/// From 0 to 1, slow at both ends.
fn ease(v: f32) -> f32 {
    let v = clamp(v);
    v * v * (3.0 - 2.0 * v)
}
fn mix(a: Rgb, b: Rgb, t: f32) -> Rgb {
    [0, 1, 2].map(|i| a[i] + (b[i] - a[i]) * t)
}
fn background() -> Rgb {
    [16, 8, 0].map(|s| (bg() >> s & 0xff) as f32)
}

/// A square of light with soft edges, added to what is there.
fn add(px: &mut [u32], (w, h): (i32, i32), x: f32, y: f32, size: f32, c: Rgb, alpha: f32) {
    let (x1, y1) = (x + size, y + size);
    if x < 0.0 || y < 0.0 || x1 >= w as f32 || y1 >= h as f32 || alpha <= 0.0 {
        return;
    }
    for iy in y as i32..=y1 as i32 {
        let across = (y1.min(iy as f32 + 1.0) - y.max(iy as f32)) * alpha;
        for ix in x as i32..=x1 as i32 {
            let a = (x1.min(ix as f32 + 1.0) - x.max(ix as f32)) * across;
            let p = &mut px[(iy * w + ix) as usize];
            let one = |shift: u32, v: f32| ((*p >> shift & 0xff) + (v * a) as u32).min(255) << shift;
            *p = one(16, c[0]) | one(8, c[1]) | one(0, c[2]);
        }
    }
}

impl Dust {
    fn new(private: bool, tab: u32) -> Self {
        let seed = std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).map_or(1, |d| d.as_nanos() as u64) | 1;
        let mut r = Random(seed);
        let c = if private { &PRIVATE } else { &PUBLIC };
        let mut dots = Vec::with_capacity(9400);
        let mut dot = |r: &mut Random, x: f32, y: f32, colour: Rgb, flight: Rgb, iris: bool, aside: f32| {
            let (u, a) = (r.between(-1.0, 1.0), r.next() * TAU);
            let ring = (1.0 - u * u).sqrt();
            dots.push(Dot { x: x - W / 2.0, y: y - H / 2.0, globe: [a.cos() * ring * GLOBE, u * GLOBE, a.sin() * ring * GLOBE],
                size: if r.next() < 0.14 { 2.1 } else { r.between(0.9, 1.6) }, speed: r.between(0.6, 2.8), phase: r.next() * TAU, wait: r.next() * 0.4,
                swirl: if r.next() < 0.5 { -1.0 } else { 1.0 } * r.between(0.7, 1.5), rnd: r.next(), colour, flight, iris, aside });
        };
        let spots = letters();
        for _ in 0..if spots.is_empty() { 0 } else { 4300 } {
            let (x, y) = spots[(r.next() * spots.len() as f32) as usize % spots.len()];
            let (dx, dy) = (r.next() * 0.5, r.next() * 0.5);
            dot(&mut r, x + dx, y + dy, c.letters, c.flight[0], false, 0.0);
        }
        let (lids, opening) = (outline(LIDS), outline(OPENING));
        let (left, top) = (W / 2.0 - 224.0 * EYE, -58.0 * EYE);
        let ([cx, cy], reach, [high, wide]) = IRIS;
        for (count, iris) in [(3300, false), (2000, true)] {
            let mut n = 0;
            while n < count {
                let (x, y) = if iris { (r.between(cx - reach, cx + reach), r.between(cy - reach, cy + reach)) } else { (r.between(34.0, 414.0), r.between(60.0, 330.0)) };
                let (dx, dy) = (x - cx, y - cy);
                // Half the slit and half the iris at this height.
                let (slit, half) = (wide * (1.0 - (dy / high).powi(2)), (reach * reach - dy * dy).max(0.0).sqrt());
                if if iris { dx.abs() < half && dx.abs() > slit } else { inside(&lids, x, y) && !inside(&opening, x, y) } {
                    // The iris is brightest along the slit.
                    let far = if iris { 0.62 * (dx.abs() - slit) / (reach - wide) + 0.18 * dy.abs() / reach } else { dx.hypot(dy) / 63.0 };
                    let far = (far + r.between(-0.1, 0.2)).clamp(0.0, 2.999);
                    let colour = mix(c.eye[far as usize], c.eye[far as usize + 1], far.fract());
                    let aside = if iris { dx.signum() * slit * (half - dx.abs()) / (half - slit).max(1.0) } else { 0.0 };
                    dot(&mut r, left + x * EYE, top + y * EYE, colour, c.flight[1], iris, aside * EYE);
                    n += 1;
                }
            }
        }
        let sparks = (0..130).map(|_| {
            let [x, y] = curve(BROW, r.next().sqrt()); // more of them towards the tip
            Spark { from: (left + x * EYE - W / 2.0, top + (y + r.between(0.0, 14.0)) * EYE - H / 2.0), life: r.between(2.6, 5.2), phase: r.next() * 10.0, size: r.between(1.1, 2.5), sway: r.between(4.0, 14.0) }
        }).collect();
        let now = Instant::now();
        Dust { dots, sparks, private, tab, at: RECT::default(), scale: 1.0, picture: None, base: vec![], lit: -1, ground: 0, glow: vec![], began: now, last: now, every: 0,
            still: animations_off(), calm: false, mouse: None, held: (0.0, 0.0), force: 0.0, knocks: vec![] }
    }

    fn colours(&self) -> &'static Colours {
        if self.private { &PRIVATE } else { &PUBLIC }
    }

    fn place(&mut self, at: RECT) {
        let (w, h) = (at.right - at.left, at.bottom - at.top);
        self.at = at;
        self.scale = w as f32 / (W + 2.0 * SIDE);
        self.picture = None; // before the new one, so there are never two
        self.picture = Picture::new(w, h);
        self.lit = -1;
        self.make_glow();
    }

    /// A soft light behind the logo: the dots themselves, blurred. Kept small, as it has no detail.
    fn make_glow(&mut self) {
        let (w, h) = self.glow_size();
        let mut g = vec![[0f32; 3]; w * h];
        for d in &self.dots {
            let (x, y) = (((d.x + W / 2.0 + SIDE) / 4.0) as usize, ((d.y + H / 2.0 + ABOVE) / 4.0) as usize);
            if x < w && y < h {
                // Little from the iris: its light would stay behind when it looks aside, and fill the slit.
                let part = if d.iris { 0.35 } else { 1.0 };
                let old = g[y * w + x];
                g[y * w + x] = [0, 1, 2].map(|i| old[i] + d.colour[i] * part);
            }
        }
        for _ in 0..3 {
            for (count, length, step, next) in [(h, w, 1, w), (w, h, w, 1)] {
                let mut line = vec![[0f32; 3]; length];
                for n in 0..count {
                    for (i, l) in line.iter_mut().enumerate() {
                        *l = g[n * next + i * step];
                    }
                    for i in 0..length {
                        let mut sum = [0f32; 3];
                        for l in &line[i.saturating_sub(3)..(i + 4).min(length)] {
                            sum = [0, 1, 2].map(|k| sum[k] + l[k]);
                        }
                        g[n * next + i * step] = sum.map(|v| v / 7.0);
                    }
                }
            }
        }
        self.glow = g;
    }

    fn glow_size(&self) -> (usize, usize) {
        (((W + 2.0 * SIDE) / 4.0) as usize + 1, ((H + ABOVE + BELOW) / 4.0) as usize + 1)
    }

    /// Background and glow. Only done again when the strength of the glow changes.
    fn make_base(&mut self, lit: i32) {
        let Some((w, h)) = self.picture.as_ref().map(|p| (p.width as usize, p.height as usize)) else { return };
        let (gw, gh) = self.glow_size();
        let (back, strength, step) = (background(), lit as f32 / 32.0 * 0.075, 1.0 / (self.scale * 4.0));
        let mut noise = Random(0x9e37_79b9_7f4a_7c15);
        self.base.resize(w * h, bg());
        for y in 0..h {
            let fy = (y as f32 * step).min(gh as f32 - 1.001);
            let (y0, ty) = (fy as usize, fy.fract());
            for x in 0..w {
                let fx = (x as f32 * step).min(gw as f32 - 1.001);
                let (x0, tx) = (fx as usize, fx.fract());
                let g = mix(mix(self.glow[y0 * gw + x0], self.glow[y0 * gw + x0 + 1], tx), mix(self.glow[(y0 + 1) * gw + x0], self.glow[(y0 + 1) * gw + x0 + 1], tx), ty);
                // Without a little noise, such a dark gradient shows as rings.
                let light = g[0].max(g[1]).max(g[2]) * strength;
                let n = if light > 0.05 { noise.next() } else { 0.0 };
                let c = [0, 1, 2].map(|i| (back[i] + g[i] * strength + n).min(255.0) as u32);
                self.base[y * w + x] = c[0] << 16 | c[1] << 8 | c[2];
            }
        }
        (self.lit, self.ground) = (lit, bg());
    }

    fn units(&self, p: (i32, i32)) -> (f32, f32) {
        ((p.0 - self.at.left) as f32 / self.scale - SIDE - W / 2.0, (p.1 - self.at.top) as f32 / self.scale - ABOVE - H / 2.0)
    }

    fn seconds(&self) -> f32 {
        if self.still { ZOOM + 3.0 } else { self.last.duration_since(self.began).as_secs_f32() }
    }

    fn wake(&mut self, hwnd: HWND) {
        if self.every == 0 && !self.still && !self.calm && watched(hwnd) {
            self.set_pace(hwnd, 15);
        }
    }

    fn set_pace(&mut self, hwnd: HWND, every: u32) {
        if self.every != every {
            self.every = every;
            unsafe { SetTimer(Some(hwnd), TIMER, every, None); }
        }
    }

    fn tick(&mut self) {
        let now = Instant::now();
        let gap = now - self.last;
        if gap.as_millis() > 200 {
            self.began += gap - std::time::Duration::from_millis(16); // carries on where it left off
        }
        self.last = now;
        if let Some(m) = self.mouse {
            self.held = m;
        }
        let pull = 1.0 - 0.0005f32.powf(gap.as_secs_f32().min(0.1));
        self.force += (if self.mouse.is_some() { 1.0 } else { 0.0 } - self.force) * pull;
    }

    /// Only glittering: no need for every picture, and a good moment to stop.
    fn resting(&self, t: f32) -> bool {
        let at = (t - ZOOM) % LOOP;
        t > ZOOM && at < HOLD - 0.1 && at % 5.0 > 1.0 && self.force < 0.02 && self.knocks.is_empty()
    }

    /// How far the eye looks aside, and how much wider than usual its slit is.
    fn gaze(&self, t: f32) -> (f32, f32) {
        let (at, round) = ((t - ZOOM).max(0.0) % LOOP, ((t - ZOOM).max(0.0) / LOOP) as i32);
        let during = |from: f32, to: f32, change: f32| ease((at - from).min(to - at) / change);
        let glance = during(3.2, 4.7, 0.28) * if round % 2 == 0 { -13.0 } else { 13.0 };
        // It opens wide in the dark it comes from, then gets used to the light.
        let wide = 1.5 * (1.0 - ease((t - ZOOM * 0.7) / 0.9)) + 0.9 * during(6.6, 9.4, 0.8) - 0.45 * during(3.2, 4.7, 0.28);
        // It follows the mouse while that is there.
        (glance + (clamp(self.held.0 / 480.0 + 0.5) * 26.0 - 13.0 - glance) * self.force, wide)
    }

    fn draw(&mut self) {
        self.draw_at(self.seconds())
    }

    /// `t` is in seconds since the logo appeared.
    fn draw_at(&mut self, t: f32) {
        let grown = clamp(t / ZOOM);
        let smooth = grown.powi(3) * (grown * (grown * 6.0 - 15.0) + 10.0);
        let zoom = (0.01f32.ln() * (1.0 - smooth)).exp();
        let at = if t < ZOOM { 0.0 } else { (t - ZOOM) % LOOP };
        let back = at > HOLD + FLY + SPIN; // on the way back to the logo
        let flight = if at < HOLD { -1.0 } else if back { (at - HOLD - FLY - SPIN) / FLY } else { ((at - HOLD) / FLY).min(1.0) };
        let sweep = (at % 5.0) / 0.9; // the light crosses twice while the logo holds
        let sweep = (flight < 0.0 && t > ZOOM * 0.95 && sweep < 1.0).then_some((sweep * 1.5 - 0.75) * W);
        let (sin_turn, cos_turn) = (t * 0.9).sin_cos();
        self.knocks.retain(|k| t - k.2 < 1.8);
        let here = if flight < 0.0 { smooth } else if back { clamp(flight * 3.0 - 2.0) } else { clamp(1.0 - flight * 3.0) };
        let lit = (here.powi(16) * 32.0).round() as i32;
        if self.lit != lit || self.ground != bg() {
            self.make_base(lit);
        }
        let (colours, (glance, wide)) = (self.colours(), self.gaze(t));
        let (scale, force, (mx, my)) = (self.scale, self.force, self.held);
        let Some(p) = &mut self.picture else { return };
        let area = (p.width, p.height);
        let px = p.pixels();
        px.copy_from_slice(&self.base);
        let centre = ((SIDE + W / 2.0) * scale, (ABOVE + H / 2.0) * scale);
        for d in &self.dots {
            let (mut x, mut y, mut size, mut colour) = (d.x, d.y, d.size, d.colour);
            let mut alpha = 0.7 + 0.3 * (t * d.speed + d.phase).sin();
            let mut on_globe = 0.0;
            if d.iris {
                x += glance + d.aside * wide;
            }
            if flight >= 0.0 {
                let part = clamp((flight - d.wait) / 0.6);
                let eased = 1.0 - (1.0 - part).powi(3);
                on_globe = if back { 1.0 - eased } else { eased };
                let (gx, gz) = (d.globe[0] * cos_turn + d.globe[2] * sin_turn, d.globe[2] * cos_turn - d.globe[0] * sin_turn);
                let (nx, nz) = (x + (gx - x) * on_globe, gz * on_globe);
                let (s, c) = ((on_globe * PI).sin() * d.swirl).sin_cos();
                x = nx * c + nz * s;
                y += (d.globe[1] - y) * on_globe;
                alpha *= 1.0 - on_globe * (0.32 - 0.32 * gz / GLOBE); // the far side of the globe is dimmer
                if part > 0.0 && part < 1.0 {
                    colour = d.flight;
                    size *= 1.0 + 0.9 * (1.0 - eased);
                    alpha = alpha.max(0.8);
                }
            } else if let Some(near) = sweep.map(|s| (-((x - s) / 32.0).powi(2)).exp()).filter(|n| *n > 0.25) {
                colour = mix(colour, colours.sweep, near.sqrt());
                alpha = 1.0;
                size *= 1.0 + 0.7 * near;
            }
            x *= zoom;
            y *= zoom;
            let loose = 1.0 - on_globe;
            if loose > 0.01 {
                if force > 0.01 {
                    let (dx, dy) = (x - mx, y - my);
                    let far = dx.hypot(dy);
                    if far < 95.0 && far > 0.01 {
                        let f = (1.0 - far / 95.0).powi(2) * 42.0 * (0.75 + 0.5 * d.rnd) * force * loose / far;
                        x += dx * f;
                        y += dy * f;
                    }
                }
                for k in &self.knocks {
                    let (dx, dy, age) = (x - k.0, y - k.1, t - k.2);
                    let far = dx.hypot(dy);
                    if far < 150.0 && far > 0.01 {
                        let f = (1.0 - far / 150.0).powi(2) * 80.0 * (0.6 + 0.8 * d.rnd) * (-age * 3.0).exp() * (age * 7.0).cos() * clamp(age / 0.07) * loose / far;
                        x += dx * f;
                        y += dy * f;
                    }
                }
            }
            add(px, area, centre.0 + x * scale, centre.1 + y * scale, size * scale, colour, clamp(alpha));
        }
        // Sparks drift off the brow while there is one.
        let shown = if t < ZOOM { 0.0 } else { here * clamp((t - ZOOM) * 1.5) };
        if shown > 0.0 {
            for s in &self.sparks {
                let age = ((t + s.phase) / s.life).fract();
                let x = s.from.0 + age * (30.0 + s.sway * 4.0) + (t * 1.1 + s.phase * 4.0).sin() * s.sway * age;
                let y = s.from.1 - age * (50.0 + 60.0 * age);
                let glow = clamp(age * 6.0) * (1.0 - age) * shown;
                add(px, area, centre.0 + x * scale, centre.1 + y * scale, s.size * scale, mix(colours.eye[1], colours.eye[3], clamp(age * 1.6)), glow);
            }
        }
        // Now and then a dot is pushed as far as the edge. It would leave a mark when the next picture is elsewhere.
        let (w, h, ground) = (area.0 as usize, area.1 as usize, bg());
        px[..w].fill(ground);
        px[(h - 1) * w..].fill(ground);
        px.chunks_mut(w).for_each(|row| (row[0], row[w - 1]) = (ground, ground));
    }

    fn copy(&self, target: HDC) {
        if let Some(p) = &self.picture {
            unsafe { let _ = BitBlt(target, self.at.left, self.at.top, p.width, p.height, Some(p.dc), 0, 0, SRCCOPY); }
        }
    }
}

/// The size of the logo with the room around it, if it fits into this space.
pub fn fit(width: i32, height: i32, dpi: u32) -> Option<(i32, i32)> {
    let k = dpi as f32 / 96.0;
    let (w, h) = (W + 2.0 * SIDE, H + ABOVE + BELOW);
    let scale = (width as f32 / w).min(height as f32 * 0.8 / h).min(1.5 * k);
    (scale >= 0.4 * k).then_some(((w * scale) as i32, (h * scale) as i32))
}

#[cfg(test)]
mod tests {
    use super::*;

    fn at(width: i32, height: i32, private: bool) -> Dust {
        let mut d = Dust::new(private, 1);
        let (w, h) = fit(width, height, 96).unwrap();
        d.place(RECT { left: 7, top: 9, right: 7 + w, bottom: 9 + h });
        d
    }

    #[test]
    fn every_moment_can_be_drawn_and_has_no_visible_edge() {
        assert!(fit(300, 200, 96).is_none());
        for (w, h) in [(3440, 1300), (700, 500), (401, 900)] {
            let _theme = crate::ui::theme_lock();
            let mut d = at(w, h, w == 700);
            d.force = 1.0;
            for i in 0..60 {
                d.knocks = vec![(0.0, 0.0, i as f32 * 0.31 - 0.1)];
                d.draw_at(i as f32 * 0.31);
                let p = d.picture.as_mut().unwrap();
                let (w, h) = (p.width as usize, p.height as usize);
                let px = p.pixels();
                let edge = (0..w).flat_map(|x| [x, (h - 1) * w + x]).chain((0..h).flat_map(|y| [y * w, y * w + w - 1]));
                assert!(edge.map(|i| px[i]).all(|c| c == bg()), "{i}");
            }
        }
    }

    #[test]
    fn the_name_and_the_eye_are_there() {
        let d = at(1600, 900, false);
        assert!(d.dots.len() > 9000);
        assert!(d.dots.iter().all(|d| d.x.abs() <= W / 2.0 && d.y.abs() <= H / 2.0 + 2.0));
        // The name is under the eye, with a gap, and as wide as it should be.
        let split = d.dots.iter().take(4300).map(|d| d.y).fold(f32::MAX, f32::min);
        assert!(d.dots[4300..].iter().all(|d| d.y < split - 10.0));
        let (left, right) = d.dots[..4300].iter().fold((0f32, 0f32), |s, d| (s.0.min(d.x), s.1.max(d.x)));
        assert!(right - left > NAME - 30.0 && right - left < NAME + 6.0 && (left + right).abs() < 12.0, "{left} {right}");
    }

    #[test]
    fn the_eye_moves_but_stops_looking_ahead() {
        let mut d = at(1600, 900, false);
        let quiet = d.gaze(ZOOM + 3.0); // where it stays without animations
        assert_eq!(quiet, (0.0, 0.0));
        let all: Vec<_> = (0..(LOOP * 20.0) as i32).map(|i| ZOOM + i as f32 / 10.0).map(|t| (t, d.gaze(t))).collect();
        assert!(all.iter().any(|g| g.1.0 < -12.0) && all.iter().any(|g| g.1.0 > 12.0) && all.iter().any(|g| g.1.1 > 0.8));
        // Wherever it may stop, a glance is over too.
        assert!(all.iter().filter(|(t, g)| d.resting(*t) && g.1 == 0.0).all(|g| g.1.0 == 0.0));
        // The iris stays round and in the eye's opening, and the slit never closes.
        let opening = outline(OPENING);
        for (_, (glance, wide)) in all.into_iter().chain([(0.0, (13.0, 1.5)), (0.0, (-13.0, 1.5))]) {
            assert!(wide > -0.6);
            for dot in d.dots.iter().filter(|d| d.iris).step_by(9) {
                let x = dot.x + glance + dot.aside * wide;
                let (ox, oy) = (x / EYE + 224.0, (dot.y + H / 2.0) / EYE + 58.0);
                assert!((x - glance - (IRIS.0[0] - 224.0) * EYE).abs() <= IRIS.1 * EYE + 0.1);
                assert!(inside(&opening, ox, oy), "{ox} {oy}");
            }
        }
        (d.force, d.held) = (1.0, (320.0, 0.0));
        assert!(d.gaze(ZOOM + 3.0).0 > 12.0);
    }

    /// Pictures to look at: `cargo test look_at_it -- --ignored`
    #[test]
    #[ignore]
    fn look_at_it() {
        let dir = std::path::PathBuf::from(std::env::var_os("EMBER_PICTURES").unwrap());
        let save = |d: &mut Dust, name: &str| {
            let p = d.picture.as_mut().unwrap();
            let (w, h) = (p.width, p.height);
            let mut out = format!("P6 {w} {h} 255\n").into_bytes();
            out.extend(p.pixels().iter().flat_map(|c| [(c >> 16) as u8, (c >> 8) as u8, *c as u8]));
            std::fs::write(dir.join(format!("{name}.ppm")), out).unwrap();
        };
        for (name, t, private) in [("a", 0.6, false), ("b", 3.2, false), ("c", 1.4, false), ("d", 11.7, false), ("e", 13.5, false), ("f", 3.2, true), ("g", 4.9, false), ("h", 8.9, false), ("i", 5.95, true)] {
            let mut d = at(1600, 900, private);
            if name == "b" { (d.force, d.held) = (1.0, (150.0, 130.0)); }
            d.draw_at(t);
            save(&mut d, name);
        }
        for (name, w, dpi) in [("n1", 360, 96), ("n2", 520, 96), ("n3", 760, 144), ("n4", 1000, 192), ("n5", 3000, 192)] {
            let mut d = Dust::new(false, 1);
            let (w, h) = fit(w, 2000, dpi).unwrap();
            d.place(RECT { left: 0, top: 0, right: w, bottom: h });
            d.draw_at(3.2);
            save(&mut d, name);
        }
        let mut d = at(3440, 1300, false);
        let s = Instant::now();
        for i in 0..200 { d.draw_at(2.5 + i as f32 * 0.01); }
        println!("size {:?} each picture {:?}", d.at, s.elapsed() / 200);
        let s = Instant::now();
        drop(at(3440, 1300, false));
        println!("starting {:?}", s.elapsed());
    }
}
