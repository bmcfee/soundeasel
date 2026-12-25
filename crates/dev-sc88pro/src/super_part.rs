//! Pure math helpers for SC-88Pro "Super-Part" 2–4 part layer / unison spreads.

/// Maximum number of parts linked in a single Super-Part unison stack.
pub const MAX_SUPER_PART_LAYERS: usize = 4;

/// Computes `count` linearly spaced symmetric offsets across `-spread..=+spread`.
pub fn symmetric_offsets(count: usize, spread: f32) -> Vec<f32> {
    if count <= 1 {
        return vec![0.0; count];
    }
    let denom = (count - 1) as f32;
    (0..count)
        .map(|i| -spread + (2.0 * spread * (i as f32)) / denom)
        .collect()
}

/// Computes per-layer linear Hz detune values in tenths of a Hz (`-120..=+120`, center `0`).
pub fn super_part_hz_tenths(count: usize, spread_hz: f32) -> Vec<i16> {
    let clamped_spread = spread_hz.clamp(0.0, 12.0);
    symmetric_offsets(count, clamped_spread)
        .into_iter()
        .map(|hz| (hz * 10.0).round().clamp(-120.0, 120.0) as i16)
        .collect()
}

/// Computes per-layer Pitch Fine Tune raw bytes (`0..=127`, center `64` = 0 cents)
/// across a symmetric `±spread_cents` (`0.0..=100.0`).
pub fn super_part_fine_tune(count: usize, spread_cents: f32) -> Vec<u8> {
    let clamped_spread = spread_cents.clamp(0.0, 100.0);
    symmetric_offsets(count, clamped_spread)
        .into_iter()
        .map(|cents| {
            let delta = (cents * (64.0 / 100.0)).round() as i32;
            (64 + delta).clamp(0, 127) as u8
        })
        .collect()
}

/// Computes symmetric stereo pan positions around center `64`, strictly clamped to `1..=127`
/// (never emitting `0` / Random Pan).
pub fn super_part_pans(count: usize, width: u8) -> Vec<u8> {
    let w = f32::from(width.min(63));
    symmetric_offsets(count, w)
        .into_iter()
        .map(|offset| (64 + offset.round() as i32).clamp(1, 127) as u8)
        .collect()
}

/// Computes per-layer Part Levels (`0..=127`) given `base_level` and tilt `balance` (`-1.0..=+1.0`).
///
/// Negative balance emphasizes lower-indexed layers; positive balance emphasizes higher-indexed layers.
pub fn super_part_levels(count: usize, base_level: u8, balance: f32) -> Vec<u8> {
    if count <= 1 {
        return vec![base_level.min(127); count];
    }
    let bal = balance.clamp(-1.0, 1.0);
    let base = f32::from(base_level.min(127));
    let denom = (count - 1) as f32;
    (0..count)
        .map(|i| {
            let pos = (i as f32) / denom; // 0.0 (low) .. 1.0 (high)
            let scale = if bal >= 0.0 {
                (1.0 - bal) + bal * pos
            } else {
                1.0 + bal * pos
            };
            (base * scale).round().clamp(0.0, 127.0) as u8
        })
        .collect()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn super_part_spread_helpers_are_symmetric_and_clamped() {
        // 3 layers, 1.5 Hz spread -> -15, 0, +15 tenths (-1.5, 0.0, +1.5 Hz)
        assert_eq!(super_part_hz_tenths(3, 1.5), vec![-15, 0, 15]);
        // 4 layers, 3.0 Hz spread -> -30, -10, +10, +30 tenths
        assert_eq!(super_part_hz_tenths(4, 3.0), vec![-30, -10, 10, 30]);
        // Saturation clamp at ±12.0 Hz
        assert_eq!(super_part_hz_tenths(2, 20.0), vec![-120, 120]);

        // Pan width clamps strictly to 1..=127 (never 0 / Random Pan)
        assert_eq!(super_part_pans(2, 63), vec![1, 127]);
        assert_eq!(super_part_pans(3, 40), vec![24, 64, 104]);
        assert_eq!(super_part_pans(1, 63), vec![64]);

        // Cent detune spread around center 64
        let ft = super_part_fine_tune(3, 25.0);
        assert_eq!(ft[1], 64);
        assert_eq!(ft[0] + ft[2], 128);

        // Balance tilt
        assert_eq!(super_part_levels(3, 100, 0.0), vec![100, 100, 100]);
        assert_eq!(super_part_levels(3, 100, 1.0), vec![0, 50, 100]);
        assert_eq!(super_part_levels(3, 100, -1.0), vec![100, 50, 0]);
    }
}
