// SPDX-FileCopyrightText: 2026 Aeolionics, LLC
//
// SPDX-License-Identifier: MIT OR Apache-2.0

//! CAN0 as the bench programs run it on a bus, classic or FD.

use pic32c_hal::can::{Error, Mode};
use pic32c_hal::{Peri, peripherals};
use pic32ck_curiosity_ultra::can0::{Channel, open, open_fd};

/// Whether the bus programs (`can_ping`, `can_echo`) run an FD channel: built
/// with `CAN_FD=1`, at [`FD_RATES`]; otherwise classic at 250 kbit/s.
pub const FD: bool = match option_env!("CAN_FD") {
    Some(value) => matches!(value.as_bytes(), b"1"),
    None => false,
};
/// The bus programs' FD rates: 500 kbit/s nominal, and the data rate from
/// `CAN_FD_DATA` at build time (bit/s), 2 Mbit/s if unset.
pub const FD_RATES: (u32, u32) = (
    500_000,
    match option_env!("CAN_FD_DATA") {
        Some(value) => parse(value.as_bytes()),
        None => 2_000_000,
    },
);

/// A decimal number, at compile time; a build error if it isn't one.
const fn parse(digits: &[u8]) -> u32 {
    assert!(!digits.is_empty(), "CAN_FD_DATA is empty");
    let mut value = 0u32;
    let mut i = 0;
    while i < digits.len() {
        assert!(digits[i].is_ascii_digit(), "CAN_FD_DATA isn't a number");
        value = value * 10 + (digits[i] - b'0') as u32;
        i += 1;
    }
    value
}
/// The bus programs' classic rate.
pub const CLASSIC_RATE: u32 = 250_000;

/// CAN0 for the bus programs: FD at [`FD_RATES`] when built with
/// `CAN_FD=1`, else classic at [`CLASSIC_RATE`].
///
/// # Errors
///
/// As [`open`].
pub fn open_bus(can: Peri<'static, peripherals::CAN0>, mode: Mode, tx: Peri<'static, peripherals::PB16>, rx: Peri<'static, peripherals::PB17>) -> Result<Channel, Error> {
    if FD { open_fd(can, FD_RATES.0, FD_RATES.1, mode, tx, rx) } else { open(can, CLASSIC_RATE, mode, tx, rx) }
}
