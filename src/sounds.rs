//! Small interface sounds, made up in code so that nothing has to be shipped or loaded.

use std::{f32::consts::TAU, hash::{BuildHasher, RandomState}, sync::{Condvar, Mutex, Once}};

#[derive(Clone, Copy, PartialEq, Debug)]
pub enum Sound { Key, Enter, Open, Close, Switch, Error }

const RATE: u32 = 44_100;
/// Keys sound slightly different each time, as on a real keyboard.
const KEYS: usize = 4;
const KINDS: usize = KEYS + 5;

/// The one sound waiting to be played. A newer one takes its place, so they never pile up.
static NEXT: Mutex<Option<(Sound, u32)>> = Mutex::new(None);
static WAKE: Condvar = Condvar::new();

/// Plays a sound at a volume from 0 to 100. Opening the speakers can take a moment, so a thread
/// of its own does it and the caller never waits.
pub fn play(s: Sound, volume: u32) {
    if volume == 0 {
        return;
    }
    static START: Once = Once::new();
    START.call_once(|| {
        let _ = std::thread::Builder::new().name("sounds".into()).stack_size(128 << 10).spawn(player);
    });
    *NEXT.lock().unwrap_or_else(|e| e.into_inner()) = Some((s, volume.min(100)));
    WAKE.notify_one();
}

fn player() {
    // Windows reads the sound from here while it plays, so it may only go once that has stopped.
    let mut made: [Option<Vec<u8>>; KINDS] = Default::default();
    let (mut at, mut last) = (0, 0);
    let random = RandomState::new();
    for n in 0u64.. {
        let (sound, volume) = {
            let mut next = NEXT.lock().unwrap_or_else(|e| e.into_inner());
            loop {
                match next.take() {
                    Some(s) => break s,
                    None => next = WAKE.wait(next).unwrap_or_else(|e| e.into_inner()),
                }
            }
        };
        if volume != at {
            output(None);
            made = Default::default();
            at = volume;
        }
        // Never the same key twice in a row, which is what makes typing sound mechanical.
        if sound == Sound::Key {
            last = (last + 1 + random.hash_one(n) as usize % (KEYS - 1)) % KEYS;
        }
        let which = index(sound, last);
        output(Some(made[which].get_or_insert_with(|| wav(&samples(which), volume))));
    }
}

/// Starts a sound, which ends the one before it. Nothing only ends it.
#[cfg(not(test))]
fn output(wav: Option<&Vec<u8>>) {
    use windows::{core::PCWSTR, Win32::Media::Audio::*};
    let data = wav.map_or(std::ptr::null(), |w| w.as_ptr());
    unsafe {
        let _ = PlaySoundW(PCWSTR(data as _), None, SND_MEMORY | SND_ASYNC | SND_NODEFAULT);
    }
}

/// Tests stay silent and only take note.
#[cfg(test)]
static PLAYED: Mutex<Vec<usize>> = Mutex::new(Vec::new());
#[cfg(test)]
fn output(wav: Option<&Vec<u8>>) {
    if let Some(w) = wav {
        PLAYED.lock().unwrap().push(w.len());
    }
}

fn index(s: Sound, key: usize) -> usize {
    match s {
        Sound::Key => key % KEYS,
        Sound::Enter => KEYS,
        Sound::Open => KEYS + 1,
        Sound::Close => KEYS + 2,
        Sound::Switch => KEYS + 3,
        Sound::Error => KEYS + 4,
    }
}

/// One sound at full volume, from -1 to 1.
fn samples(which: usize) -> Vec<f32> {
    let (ms, peak) = match which {
        0..KEYS => (48, 0.42),
        4 => (95, 0.5),
        5 => (130, 0.34),
        6 => (110, 0.34),
        7 => (42, 0.3),
        _ => (180, 0.36),
    };
    let count = (RATE * ms / 1000) as usize;
    let mut out = vec![0.0; count];
    match which {
        // A soft tap, then the low knock of the key reaching the bottom.
        0..KEYS => {
            let v = which as f32;
            tap(&mut out, 0.0, 0.55, 2600.0 + 260.0 * v, 0.0028, which as u32);
            tone(&mut out, 0.002, 1.0, [212.0, 236.0, 198.0, 224.0][which], 0.86, 0.011);
            tone(&mut out, 0.002, 0.16, 1180.0 + 95.0 * v, 0.97, 0.006);
        }
        // A bigger key: deeper, with the rattle of its spring coming back up.
        4 => {
            tap(&mut out, 0.0, 0.6, 1900.0, 0.004, 11);
            tone(&mut out, 0.002, 1.0, 148.0, 0.84, 0.021);
            tone(&mut out, 0.002, 0.2, 760.0, 0.97, 0.01);
            tap(&mut out, 0.042, 0.2, 2900.0, 0.003, 12);
        }
        5 => {
            tone(&mut out, 0.0, 1.0, 392.0, 1.5, 0.04);
            tone(&mut out, 0.028, 0.7, 784.0, 1.12, 0.03);
        }
        6 => {
            tone(&mut out, 0.0, 1.0, 587.0, 0.6, 0.034);
            tap(&mut out, 0.0, 0.12, 1500.0, 0.004, 13);
        }
        7 => {
            tone(&mut out, 0.0, 1.0, 880.0, 1.08, 0.008);
            tap(&mut out, 0.0, 0.22, 3000.0, 0.002, 14);
        }
        _ => {
            tone(&mut out, 0.0, 1.0, 247.0, 0.97, 0.034);
            tone(&mut out, 0.075, 1.0, 185.0, 0.94, 0.036);
            tone(&mut out, 0.075, 0.25, 370.0, 0.94, 0.025);
        }
    }
    // Short ramps at both ends, because a sudden start or stop is heard as a click.
    let (rise, fall) = (RATE as usize / 1000, count / 4);
    for n in 0..count {
        let up = (n as f32 / rise as f32).min(1.0);
        let down = ((count - 1 - n) as f32 / fall as f32).min(1.0);
        for ramp in [up, down] {
            out[n] *= 0.5 - 0.5 * (ramp * TAU / 2.0).cos();
        }
    }
    let most = out.iter().fold(1e-6f32, |m, s| m.max(s.abs()));
    out.iter_mut().for_each(|s| *s *= peak / most);
    out
}

/// Adds a tone that dies away, gliding to `bend` times its pitch.
fn tone(out: &mut [f32], from: f32, level: f32, pitch: f32, bend: f32, decay: f32) {
    let start = (from * RATE as f32) as usize;
    let length = (out.len() - start) as f32;
    let mut angle = 0.0f32;
    for (n, s) in out[start..].iter_mut().enumerate() {
        let t = n as f32 / RATE as f32;
        angle = (angle + TAU * pitch * bend.powf(n as f32 / length) / RATE as f32) % TAU;
        *s += level * (t / 0.0015).min(1.0) * (-t / decay).exp() * angle.sin();
    }
}

/// Adds a short burst of noise with everything above `cut` hertz softened.
fn tap(out: &mut [f32], from: f32, level: f32, cut: f32, decay: f32, seed: u32) {
    let start = (from * RATE as f32) as usize;
    let keep = (-TAU * cut / RATE as f32).exp();
    let (mut x, mut a, mut b) = (seed.wrapping_mul(0x9e37_79b9) | 1, 0.0f32, 0.0f32);
    for (n, s) in out[start..].iter_mut().enumerate() {
        x ^= x << 13;
        x ^= x >> 17;
        x ^= x << 5;
        let t = n as f32 / RATE as f32;
        a += (1.0 - keep) * (x as f32 / u32::MAX as f32 * 2.0 - 1.0 - a);
        b += (1.0 - keep) * (a - b);
        *s += 2.5 * level * (-t / decay).exp() * b;
    }
}

/// A 16-bit mono WAV file. Loudness is heard on a curve, so half the volume is less than half the signal.
fn wav(samples: &[f32], volume: u32) -> Vec<u8> {
    let gain = (volume.min(100) as f32 / 100.0).powf(1.6) * i16::MAX as f32;
    let size = samples.len() as u32 * 2;
    let mut out = Vec::with_capacity(44 + size as usize);
    out.extend(b"RIFF");
    out.extend((36 + size).to_le_bytes());
    out.extend(b"WAVEfmt ");
    out.extend(16u32.to_le_bytes());
    for (value, wide) in [(1, false), (1, false), (RATE, true), (RATE * 2, true), (2, false), (16, false)] {
        out.extend(&value.to_le_bytes()[..if wide { 4 } else { 2 }]);
    }
    out.extend(b"data");
    out.extend(size.to_le_bytes());
    out.extend(samples.iter().flat_map(|s| ((s * gain) as i16).to_le_bytes()));
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn sounds_are_clean() {
        for which in 0..KINDS {
            let w = wav(&samples(which), 100);
            let n = |at: usize| u32::from_le_bytes(w[at..at + 4].try_into().unwrap());
            assert_eq!((&w[..4], &w[8..16], &w[36..40]), (&b"RIFF"[..], &b"WAVEfmt "[..], &b"data"[..]));
            assert_eq!((n(4) as usize, n(40) as usize, n(16)), (w.len() - 8, w.len() - 44, 16));
            assert_eq!((n(20), n(24), n(28), n(32)), (0x1_0001, 44_100, 88_200, 0x10_0002));
            let s: Vec<i32> = w[44..].chunks(2).map(|b| i16::from_le_bytes([b[0], b[1]]) as i32).collect();
            let ms = s.len() as u32 * 1000 / RATE;
            assert!((20..=180).contains(&ms), "{which}: {ms} ms");
            let peak = s.iter().map(|v| v.abs()).max().unwrap();
            assert!((6_000..20_000).contains(&peak), "{which}: {peak}");
            assert!(s[..4].iter().chain(&s[s.len() - 40..]).all(|v| v.abs() < 200), "{which} clicks at an end");
            // Not off-centre, which would click too.
            assert!((s.iter().sum::<i32>() / s.len() as i32).abs() < 250, "{which} is off centre");
            let quiet = wav(&samples(which), 20);
            assert!(quiet[44..].chunks(2).all(|b| i16::from_le_bytes([b[0], b[1]]).abs() < 2_000));
        }
        assert!((0..KEYS).all(|a| (0..a).all(|b| samples(a) != samples(b))));
        if let Some(dir) = std::env::var_os("EMBER_PICTURE") {
            for which in 0..KINDS {
                std::fs::write(std::path::Path::new(&dir).join(format!("sound{which}.wav")), wav(&samples(which), 100)).unwrap();
            }
        }
    }

    #[test]
    fn plays_without_waiting() {
        play(Sound::Key, 0);
        let start = std::time::Instant::now();
        for _ in 0..1000 {
            play(Sound::Key, 50);
        }
        play(Sound::Error, 50);
        assert!(start.elapsed().as_millis() < 500);
        let error = 44 + samples(index(Sound::Error, 0)).len() * 2;
        for _ in 0..200 {
            if PLAYED.lock().unwrap().last() == Some(&error) {
                break;
            }
            std::thread::sleep(std::time::Duration::from_millis(10));
        }
        assert_eq!(PLAYED.lock().unwrap().last(), Some(&error));
    }
}
