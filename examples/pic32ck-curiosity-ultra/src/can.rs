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
        /// From the 80 MHz kernel clock on [`GEN_CAN`](crate::clocks::GEN_CAN), with
        /// embassy-time as the channel's clock. Feature `can` takes both
        /// controllers' interrupts: a program that binds them itself leaves it
        /// off.
        pub mod $module {
            use pic32c_hal::can::{Can, ChannelFrame, ClassicMessageRam, Config, EmbassyClock, Error, FdMessageRam, InterruptHandler, MessageRam, Mode, State};
            use pic32c_hal::{Peri, bind_interrupts, peripherals};
            use static_cell::ConstStaticCell;

            pub use super::{Channel, EVENTS};
            use crate::clocks::GEN_CAN;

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

            /// The port with `config`, started, in message RAM and a state of
            /// the program's own, for other lengths than the functions above
            /// have: 16 frames held by the controller, [`EVENTS`] queued by the
            /// channel. A program that stalls the CPU, erasing the flash it
            /// runs from, say, has the controller hold up to 64 frames:
            ///
            /// ```ignore
            /// static RAM: ConstStaticCell<ClassicMessageRam<8, 16, 64>> = ConstStaticCell::new(ClassicMessageRam::new());
            /// static STATE: State<EmbassyClock, 128> = State::new();
            ///
            /// let config = Config::classic(GEN_CAN, 250_000)?;
            /// let can = can0::open_in(p.CAN0, config, p.PB16, p.PB17, RAM.take(), &STATE)?;
            /// ```
            ///
            /// The channel is then a `Can<EmbassyClock, 128>`. [`State`] says
            /// how many events a length needs. An FD channel needs an
            /// [`FdMessageRam`].
            ///
            /// # Errors
            ///
            /// The driver's, as [`Can::new`] and [`Can::start`] give them.
            pub fn open_in<const N: usize, F: ChannelFrame>(
                can: Peri<'static, peripherals::$can>,
                config: Config,
                tx: Peri<'static, peripherals::$tx>,
                rx: Peri<'static, peripherals::$rx>,
                ram: &'static mut impl MessageRam,
                state: &'static State<EmbassyClock, N, F>,
            ) -> Result<Can<EmbassyClock, N, F>, Error> {
                let mut can = Can::new(can, Irqs, tx, rx, ram, state, config)?;
                can.start()?;
                Ok(can)
            }

            fn start<R: MessageRam>(
                can: Peri<'static, peripherals::$can>,
                config: Config,
                tx: Peri<'static, peripherals::$tx>,
                rx: Peri<'static, peripherals::$rx>,
                ram: &'static ConstStaticCell<R>,
            ) -> Result<Channel, Error> {
                open_in(can, config, tx, rx, ram.try_take().ok_or(Error::StateInUse)?, &STATE)
            }
        }
    };
}

port!(
    /// CAN0 on J704 (1 CANL, 2 GND, 3 CANH), through U701: PB16 (TX) and PB17
    /// (RX). SW700 switches its termination.
    can0,
    CAN0,
    CAN0,
    PB16,
    PB17
);
port!(
    /// CAN1 on J705, through U702: PB23 (TX) and PB24 (RX).
    can1,
    CAN1,
    CAN1,
    PB23,
    PB24
);
