// SPDX-FileCopyrightText: 2026 Aeolionics, LLC
//
// SPDX-License-Identifier: MIT OR Apache-2.0

//! A CAN port as the bench programs run it on a bus, classic or FD.

use pic32c_hal::can::{Error, Mode};
use pic32c_hal::{Peri, peripherals};
use pic32ck_curiosity_ultra::can0::{self, Channel};
use pic32ck_curiosity_ultra::can1;

/// Whether the bus programs (`can_ping`, `can_echo`, `can_listen`) run an FD channel: built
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

/// Whether the bus programs use CAN1 (J705): built with `CAN_PORT=1`; otherwise
/// CAN0 (J704).
const CAN1: bool = match option_env!("CAN_PORT") {
    Some(value) => match value.as_bytes() {
        b"0" => false,
        b"1" => true,
        _ => panic!("CAN_PORT is 0 or 1"),
    },
    None => false,
};
/// The port's name.
pub const PORT: &str = if CAN1 { "CAN1" } else { "CAN0" };

/// A port's controller and its TX and RX pins.
pub type Port<Can, Tx, Rx> = (Peri<'static, Can>, Peri<'static, Tx>, Peri<'static, Rx>);

/// The port the bus programs were built for, of the two given: FD at
/// [`FD_RATES`] when built with `CAN_FD=1`, else classic at [`CLASSIC_RATE`].
///
/// # Errors
///
/// As [`can0::open`].
pub fn open_bus((can0, tx0, rx0): Port<peripherals::CAN0, peripherals::PB16, peripherals::PB17>, (can1, tx1, rx1): Port<peripherals::CAN1, peripherals::PB23, peripherals::PB24>, mode: Mode) -> Result<Channel, Error> {
    match (CAN1, FD) {
        (false, false) => can0::open(can0, CLASSIC_RATE, mode, tx0, rx0),
        (false, true) => can0::open_fd(can0, FD_RATES.0, FD_RATES.1, mode, tx0, rx0),
        (true, false) => can1::open(can1, CLASSIC_RATE, mode, tx1, rx1),
        (true, true) => can1::open_fd(can1, FD_RATES.0, FD_RATES.1, mode, tx1, rx1),
    }
}
