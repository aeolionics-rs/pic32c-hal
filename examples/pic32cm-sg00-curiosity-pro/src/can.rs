// SPDX-FileCopyrightText: 2026 Aeolionics, LLC
//
// SPDX-License-Identifier: MIT OR Apache-2.0

//! The board's two CAN ports, each on an ATA6561, with the same functions.

use pic32c_hal::can::{Can, EmbassyClock};

/// Events a channel queues.
pub const EVENTS: usize = 64;
/// A channel on either port.
pub type Channel = Can<EmbassyClock, EVENTS>;

macro_rules! port {
    ($(#[$doc:meta])* $module:ident, $can:ident, $irq:ident, $tx:ident, $rx:ident) => {
        $(#[$doc])*
        ///
        /// From the 40 MHz kernel clock on [`GEN_CAN`](crate::GEN_CAN), with
        /// embassy-time as the channel's clock. Feature `can` takes both
        /// controllers' interrupts: a program that binds them itself leaves it
        /// off.
        pub mod $module {
            use pic32c_hal::can::{Can, ClassicMessageRam, Config, EmbassyClock, Error, FdMessageRam, InterruptHandler, MessageRam, Mode, State};
            use pic32c_hal::{Peri, bind_interrupts, peripherals};
            use static_cell::ConstStaticCell;

            pub use super::{Channel, EVENTS};
            use crate::GEN_CAN;

            bind_interrupts!(struct Irqs {
                $irq => InterruptHandler<peripherals::$can>;
            });

            static STATE: State<EmbassyClock, EVENTS> = State::new();
            /// For a classic channel.
            static RAM: ConstStaticCell<ClassicMessageRam> = ConstStaticCell::new(ClassicMessageRam::new());
            /// For an FD channel.
            static FD_RAM: ConstStaticCell<FdMessageRam> = ConstStaticCell::new(FdMessageRam::new());

            /// The port at `bitrate`, sampled at 87.5 %, classic frames only,
            /// in `mode`, started. Call once, after [`init`](crate::init).
            ///
            /// # Errors
            ///
            /// The driver's: if the CAN clock can't give the rate, the
            /// controller doesn't start, or the port was opened before
            /// ([`Error::StateInUse`]).
            pub fn open(can: Peri<'static, peripherals::$can>, bitrate: u32, mode: Mode, tx: Peri<'static, peripherals::$tx>, rx: Peri<'static, peripherals::$rx>) -> Result<Channel, Error> {
                start(can, Config::classic(GEN_CAN, bitrate)?.with_mode(mode), tx, rx, &RAM)
            }

            /// The port as [`open`] but taking FD frames too, their data phase
            /// at `data_bitrate`, sampled at 80 %.
            ///
            /// # Errors
            ///
            /// As [`open`].
            pub fn open_fd(
                can: Peri<'static, peripherals::$can>,
                bitrate: u32,
                data_bitrate: u32,
                mode: Mode,
                tx: Peri<'static, peripherals::$tx>,
                rx: Peri<'static, peripherals::$rx>,
            ) -> Result<Channel, Error> {
                start(can, Config::fd(GEN_CAN, bitrate, data_bitrate)?.with_mode(mode), tx, rx, &FD_RAM)
            }

            /// The port with `config`, started: for what [`open`] and
            /// [`open_fd`] don't offer, such as recovering from bus-off by
            /// itself. It is an FD channel if `config` has a data phase. Build
            /// `config` for [`GEN_CAN`]: [`Config::classic`] and
            /// [`Config::fd`] take it.
            ///
            /// # Errors
            ///
            /// As [`open`].
            pub fn open_with(can: Peri<'static, peripherals::$can>, config: Config, tx: Peri<'static, peripherals::$tx>, rx: Peri<'static, peripherals::$rx>) -> Result<Channel, Error> {
                if config.data.is_some() { start(can, config, tx, rx, &FD_RAM) } else { start(can, config, tx, rx, &RAM) }
            }

            fn start<R: MessageRam>(
                can: Peri<'static, peripherals::$can>,
                config: Config,
                tx: Peri<'static, peripherals::$tx>,
                rx: Peri<'static, peripherals::$rx>,
                ram: &'static ConstStaticCell<R>,
            ) -> Result<Channel, Error> {
                let ram = ram.try_take().ok_or(Error::StateInUse)?;
                let mut can = Can::new(can, Irqs, tx, rx, ram, &STATE, config)?;
                can.start()?;
                Ok(can)
            }
        }
    };
}

port!(
    /// CAN0 on J502: PA11 (TX) and PA10 (RX).
    can0,
    CAN0,
    CAN0_INT0,
    PA11,
    PA10
);
port!(
    /// CAN1 on J503: PD13 (TX) and PD12 (RX).
    can1,
    CAN1,
    CAN1_INT0,
    PD13,
    PD12
);
