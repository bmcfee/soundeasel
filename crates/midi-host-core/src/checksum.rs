//! Manufacturer SysEx checksum algorithms.

/// Computes the Roland 7-bit checksum over address and data bytes:
/// `(128 - (sum % 128)) % 128`.
///
/// When `sum % 128 == 0`, returns `0x00` (not `0x80`).
#[inline]
pub fn roland_7bit(addr_and_data: &[u8]) -> u8 {
    let sum: u32 = addr_and_data.iter().map(|&b| u32::from(b)).sum();
    ((128 - (sum % 128)) % 128) as u8
}

/// Computes the Yamaha 7-bit checksum over data bytes:
/// `(128 - (sum % 128)) % 128`.
///
/// When `sum % 128 == 0`, returns `0x00` (not `0x80`).
#[inline]
pub fn yamaha_7bit(data: &[u8]) -> u8 {
    let sum: u32 = data.iter().map(|&b| u32::from(b)).sum();
    ((128 - (sum % 128)) % 128) as u8
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn roland_gs_reset_checksum() {
        // Roland SC-88Pro GS Reset: addr = 40 00 7F, data = 00 -> checksum = 41H
        assert_eq!(roland_7bit(&[0x40, 0x00, 0x7F, 0x00]), 0x41);
    }

    #[test]
    fn roland_manual_example_reverb_macro() {
        // SC-88Pro manual p.206 example: 40 01 30 02 -> sum = 0x73 (115), 128 - 115 = 13 (0x0D)
        assert_eq!(roland_7bit(&[0x40, 0x01, 0x30, 0x02]), 0x0D);
    }

    #[test]
    fn roland_and_yamaha_zero_remainder_edge_cases() {
        // Empty slice: sum = 0 -> 0
        assert_eq!(roland_7bit(&[]), 0x00);
        assert_eq!(yamaha_7bit(&[]), 0x00);

        // Exact multiple of 128: sum = 128 -> must return 0x00, NOT 0x80
        assert_eq!(roland_7bit(&[0x40, 0x40]), 0x00);
        assert_eq!(yamaha_7bit(&[0x40, 0x40]), 0x00);

        // Multiple 256: sum = 256 -> 0x00
        assert_eq!(roland_7bit(&[0x7F, 0x7F, 0x02]), 0x00);
        assert_eq!(yamaha_7bit(&[0x7F, 0x7F, 0x02]), 0x00);

        // sum % 128 == 1 -> 127 (0x7F)
        assert_eq!(roland_7bit(&[0x01]), 0x7F);
        assert_eq!(yamaha_7bit(&[0x40, 0x41]), 0x7F);

        // sum % 128 == 127 -> 1 (0x01)
        assert_eq!(roland_7bit(&[0x7F]), 0x01);
        assert_eq!(yamaha_7bit(&[0x7F]), 0x01);
    }
}
