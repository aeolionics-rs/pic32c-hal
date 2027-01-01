// SPDX-FileCopyrightText: 2026 Aeolionics, LLC
//
// SPDX-License-Identifier: MIT OR Apache-2.0

//! The clock tree (DS60001795 chapters 19, OSCCTRL, and 20, GCLK; on the
//! PIC32CM SG00, DS60001921 chapters 21 and 22, and on the GC00, DS60001916
//! chapters 17 and 18, the same IP): the crystal
//! oscillator (XOSC), PLL0, and the twelve generic clock generators that
//! feed the CPU (generator 0) and the peripherals' channels.
//!
//! [`crate::init`] applies a [`Config`], checked first by
//! [`Config::frequencies`], then records the [`Frequencies`] for drivers
//! ([`frequencies`]). It sets the flash wait states for the CPU's rate
//! itself: on the PIC32CK one per 20 MHz, with the address wait state over
//! 60 MHz (table 52-44); on the SG00 one per 24 MHz (table 48-41).
//!
//! Out of reset the CPU runs from the DFLL48M, open loop (about 48 MHz, not
//! trimmed to anything: use the crystal for anything timed), through
//! generator 0; XOSC and PLL0 are off and generators 1 to 11 disabled.
//! On the SG00 and GC00 it can be tuned to a USB host instead
//! (`Dfll48m::UsbRecovery`).
//! OSCCTRL, GCLK, MCLK and FCR have no Secure alias on the SG parts.
//!
//! The two chips' PLL0s differ in their outputs: the PIC32CK's output 0 is
//! a fractional divider, which this module doesn't offer, and its integer
//! outputs are 1 to 5; the SG00's five outputs, 0 to 4, are all integer
//! dividers. [`PLL_OUTPUTS`] is the first one's number. The SG00's PLL also
//! needs the additional voltage regulator (SUPC VREGCTRL.AVREGEN), which
//! `init` turns on first.
//!
//! The PIC32CK's high-speed USB PHY's PLL takes the XOSC directly, not a
//! generator: with a 12 or 24 MHz XOSC, `init` also passes it on to the PHY
//! (XOSCCTRLA.USBHSDIV 1, which only changes while the XOSC is off), and
//! [`usbhs_reference_hz`] says so.

use core::cell::Cell;
use core::ptr::{read_volatile, write_volatile};

use critical_section::Mutex;

#[cfg(pic32ck)]
const OSCCTRL: usize = 0x4400_C000;
#[cfg(pic32cm_sg_gc)]
const OSCCTRL: usize = 0x4400_6000;
const OSCCTRL_INTFLAG: usize = OSCCTRL + 0x0C;
const OSCCTRL_STATUS: usize = OSCCTRL + 0x10;
const OSCCTRL_XOSCCTRLA: usize = OSCCTRL + 0x14;
const OSCCTRL_XOSCCTRLB: usize = OSCCTRL + 0x18;
#[cfg(pic32cm_sg_gc)]
const OSCCTRL_DFLLCTRLB: usize = OSCCTRL + 0x30;
#[cfg(pic32cm_sg_gc)]
const OSCCTRL_DFLLMUL: usize = OSCCTRL + 0x3C;
#[cfg(pic32cm_sg_gc)]
const OSCCTRL_SYNCBUSY: usize = OSCCTRL + 0x78;
const OSCCTRL_PLL0CTRL: usize = OSCCTRL + 0x40;
const OSCCTRL_PLL0FBDIV: usize = OSCCTRL + 0x44;
const OSCCTRL_PLL0REFDIV: usize = OSCCTRL + 0x48;
const OSCCTRL_PLL0POSTDIVA: usize = OSCCTRL + 0x4C;
const OSCCTRL_PLL0POSTDIVB: usize = OSCCTRL + 0x50;

#[cfg(pic32ck)]
const GCLK: usize = 0x4401_0000;
#[cfg(pic32cm_sg_gc)]
const GCLK: usize = 0x4400_8000;
const GCLK_SYNCBUSY: usize = GCLK + 0x04;
const GCLK_GENCTRL: usize = GCLK + 0x20;
const GCLK_PCHCTRL: usize = GCLK + 0x80;

const FCR_CTRLA: usize = 0x4400_2000;

/// SUPC: the additional regulator the SG00's PLL needs.
#[cfg(pic32cm_sg_gc)]
const SUPC_STATUS: usize = 0x4500_200C;
#[cfg(pic32cm_sg_gc)]
const SUPC_VREGCTRL: usize = 0x4500_201C;
#[cfg(pic32cm_sg_gc)]
const VREGCTRL_AVREGEN: u32 = 1 << 16;
#[cfg(pic32cm_sg_gc)]
const STATUS_ADDVREGRDY0: u32 = 1 << 8;

const XOSC_ENABLE: u32 = 1 << 1;
const XOSC_AGC: u32 = 1 << 2;
const XOSC_XTALEN: u32 = 1 << 3;
/// STARTUP 8: about 7.8 ms for the crystal to settle.
const XOSC_STARTUP: u32 = 0x8 << 8;
/// XOSCCTRLB.GRES: the automatic gain control's reserve.
const XOSC_GRES: u32 = 1 << 2;
const XOSC_READY: u32 = 1 << 0;
/// XOSCCTRLA.USBHSDIV 1: the XOSC, undivided, to the USBHS PHY's PLL.
#[cfg(usb_hs)]
const XOSC_USBHSDIV1: u32 = 1 << 24;
/// DFLLCTRLB: closed loop, on USB's start of frame, without the chill cycle
/// or quick lock.
#[cfg(pic32cm_sg_gc)]
const DFLL_USB_RECOVERY: u32 = LOOPEN | 1 << 3 | 1 << 4 | 1 << 5;
#[cfg(pic32cm_sg_gc)]
const LOOPEN: u32 = 1 << 0;
/// DFLLMUL.MUL for USB's 1 kHz start of frame: 48 MHz.
#[cfg(pic32cm_sg_gc)]
const DFLL_USB_MUL: u32 = 48_000;
/// DFLLMUL.STEP: the first tuning step, 4, which table 40-23's note 6
/// (DS60001916) gives for a 1 kHz reference.
#[cfg(pic32cm_sg_gc)]
const DFLL_USB_STEP: u32 = 4 << 16;
#[cfg(pic32cm_sg_gc)]
const DFLL_SYNC_CTRLB: u32 = 1 << 2;
#[cfg(pic32cm_sg_gc)]
const DFLL_SYNC_MUL: u32 = 1 << 5;
#[cfg(pic32cm_sg_gc)]
const STATUS_DFLLLOCK: u32 = 1 << 9;
const PLL_ENABLE: u32 = 1 << 1;
const PLL_REFSEL_SHIFT: u32 = 8;
const PLL_BWSEL_SHIFT: u32 = 11;
const PLL_LOCK: u32 = 1 << 24;
const PLL_OUTEN: u32 = 1 << 7;
const GENEN: u32 = 1 << 8;
const IDC: u32 = 1 << 9;
const DIV_SHIFT: u32 = 16;
const CHEN: u32 = 1 << 6;
#[cfg(pic32ck)]
const FCR_ADRWS: u32 = 1 << 14;
const FCR_FWS_SHIFT: u32 = 8;

/// The DFLL48M's nominal rate, open loop.
pub const DFLL48M_HZ: u32 = 48_000_000;
/// The ultra-low-power oscillator's rate.
pub const OSCULP32K_HZ: u32 = 32_768;
/// The generic clock generators.
pub const GENERATORS: usize = 12;
/// The CPU's highest rate (at -40 to +85 °C; table 52-44).
#[cfg(pic32ck)]
pub const CPU_MAX_HZ: u32 = 120_000_000;
/// The CPU's highest rate (DS60001921 table 48-41's 72 MHz with two wait
/// states).
#[cfg(pic32cm_sg_gc)]
pub const CPU_MAX_HZ: u32 = 72_000_000;
/// PLL0's integer outputs: the first one's number (1 on the PIC32CK, whose
/// output 0 is the fractional one; 0 on the SG00). [`Pll0::outputs`] and
/// [`Source::Pll0`] count from it.
#[cfg(pic32ck)]
pub const PLL_OUTPUTS: u8 = 1;
/// See the PIC32CK's.
#[cfg(pic32cm_sg_gc)]
pub const PLL_OUTPUTS: u8 = 0;

/// The crystal oscillator's input.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Xosc {
    /// A crystal on XIN/XOUT (PD00/PD01 on the PIC32CK, PD05/PD04 on the
    /// SG00), at this rate, with automatic gain control.
    Crystal(u32),
    /// An external clock on XIN, at this rate.
    External(u32),
}

impl Xosc {
    const fn hz(self) -> u32 {
        match self {
            Self::Crystal(hz) | Self::External(hz) => hz,
        }
    }
}

/// PLL0's reference.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum PllReference {
    Xosc,
    Dfll48m,
}

/// How the DFLL48M keeps its rate.
#[cfg(pic32cm_sg_gc)]
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum Dfll48m {
    /// From its factory calibration alone: 45.6 to 49.12 MHz over
    /// temperature and voltage (DS60001916 table 40-23).
    #[default]
    OpenLoop,
    /// Tuned to the USB host's start of frame (DFLLCTRLB.USBCRM), one a
    /// millisecond while the bus is active: within 0.25 % of 48 MHz once
    /// locked ([`dfll48m_locked`]), which is what USB needs, for a USB
    /// device without a crystal. Without a host it runs as open loop.
    /// Everything clocked from it moves by up to a few percent as it locks.
    ///
    /// The HAL never stops the DFLL48M, so Microchip's erratum 2.9.1
    /// (DS80001195A: tuning corrupted when it's enabled again) doesn't
    /// arise, unless the application stops it, by standby or otherwise.
    UsbRecovery,
}

/// PLL0: reference / `refdiv` to the phase detector (4 to 48 MHz), times
/// `fbdiv` to the VCO (800 to 1,600 MHz), divided by each output's divider
/// (1 to 63). `outputs[i]` is output `PLL_OUTPUTS + i`'s divider (output
/// `i + 1` on the PIC32CK, whose fractional output 0 isn't offered; output
/// `i` on the SG00), or `None` for off.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Pll0 {
    pub reference: PllReference,
    pub refdiv: u8,
    pub fbdiv: u16,
    pub outputs: [Option<u8>; 5],
}

/// A generator's source (table 20-8).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Source {
    Xosc,
    Osculp32k,
    Dfll48m,
    /// PLL0's output 1 to 5 (on the SG00, 0 to 4: [`PLL_OUTPUTS`]).
    Pll0(u8),
}

impl Source {
    const fn code(self) -> u32 {
        match self {
            Self::Xosc => 0x00,
            Self::Osculp32k => 0x03,
            Self::Dfll48m => 0x05,
            Self::Pll0(output) => 0x06 + output as u32,
        }
    }
}

/// A generator: `source` divided by `divide` (1 to 65,535).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Generator {
    pub source: Source,
    pub divide: u16,
}

impl Generator {
    /// `source`, undivided.
    #[must_use]
    pub const fn new(source: Source) -> Self {
        Self { source, divide: 1 }
    }

    /// `source` divided by `divide`.
    #[must_use]
    pub const fn divided(source: Source, divide: u16) -> Self {
        Self { source, divide }
    }
}

/// The clock tree to set up. Generator 0 clocks the CPU and must be given;
/// a generator left `None` is left as it is (off, out of reset).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Config {
    pub xosc: Option<Xosc>,
    pub pll0: Option<Pll0>,
    /// How the DFLL48M keeps its rate.
    #[cfg(pic32cm_sg_gc)]
    pub dfll48m: Dfll48m,
    pub generators: [Option<Generator>; GENERATORS],
}

/// What went wrong with a [`Config`], or bringing it up.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Error {
    /// The XOSC's rate is outside 4 to 48 MHz.
    XoscRange,
    /// PLL0's reference isn't configured, or REFDIV, FBDIV or an output's
    /// divider is outside its range.
    PllDivider,
    /// The phase detector's input is outside 4 to 48 MHz.
    PllReferenceRange,
    /// The VCO is outside 800 to 1,600 MHz.
    PllVcoRange,
    /// A generator's source isn't configured, or its divider is 0.
    GeneratorSource(usize),
    /// Generator 0 isn't given.
    NoCpuClock,
    /// The CPU would run over [`CPU_MAX_HZ`].
    CpuTooFast(u32),
    /// The crystal oscillator never reported ready.
    XoscTimeout,
    /// PLL0 never locked.
    PllTimeout,
    /// The additional regulator the SG00's PLL needs never reported ready.
    #[cfg(pic32cm_sg_gc)]
    RegulatorTimeout,
    /// The DFLL48M's settings never synchronised.
    #[cfg(pic32cm_sg_gc)]
    Dfll48mTimeout,
    /// A generator never synchronised.
    GeneratorTimeout(usize),
}

/// The rates a [`Config`] gives, in Hz.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Frequencies {
    pub xosc: Option<u32>,
    pub pll0_vco: Option<u32>,
    /// PLL0's outputs, from [`PLL_OUTPUTS`] (1 to 5 on the PIC32CK, 0 to 4
    /// on the SG00).
    pub pll0: [Option<u32>; 5],
    pub generators: [Option<u32>; GENERATORS],
}

impl Frequencies {
    /// The CPU's rate (generator 0's).
    #[must_use]
    pub const fn cpu(&self) -> u32 {
        match self.generators[0] {
            Some(hz) => hz,
            None => DFLL48M_HZ,
        }
    }
}

impl Config {
    /// The clocks as they come out of reset: generator 0 from the
    /// DFLL48M, nothing else.
    #[must_use]
    pub const fn boot() -> Self {
        let mut generators = [None; GENERATORS];
        generators[0] = Some(Generator::new(Source::Dfll48m));
        Self {
            xosc: None,
            pll0: None,
            #[cfg(pic32cm_sg_gc)]
            dfll48m: Dfll48m::OpenLoop,
            generators,
        }
    }

    /// `xosc` (an 8, 12, 16, 20, 24, 40 or 48 MHz crystal or clock: one
    /// whose multiple is 960 MHz; over 45 MHz it's halved first, to keep
    /// FBDIV at 21 or more) through PLL0 to a 960 MHz VCO, and:
    /// - generator 0, the CPU: 120 MHz (output 2, / 8);
    /// - generator 2: 80 MHz (output 3, / 12), for CAN;
    /// - generator 3: 48 MHz (output 4, / 20), for USB and the SERCOMs;
    /// - generator 4: 16 MHz (generator 3's source / 3), for the time
    ///   driver.
    ///
    /// # Panics
    ///
    /// If `xosc`'s rate doesn't divide 960 MHz, or is outside 4 to 48 MHz
    /// (at compile time, in a `const`).
    #[cfg(pic32ck)]
    #[must_use]
    pub const fn pll_from_xosc(xosc: Xosc) -> Self {
        let (refdiv, fbdiv) = pll_dividers(xosc, 960_000_000);
        let mut generators = [None; GENERATORS];
        generators[0] = Some(Generator::new(Source::Pll0(2)));
        generators[2] = Some(Generator::new(Source::Pll0(3)));
        generators[3] = Some(Generator::new(Source::Pll0(4)));
        generators[4] = Some(Generator::divided(Source::Pll0(4), 3));
        Self {
            xosc: Some(xosc),
            pll0: Some(Pll0 {
                reference: PllReference::Xosc,
                refdiv,
                fbdiv,
                outputs: [None, Some(8), Some(12), Some(20), None],
            }),
            generators,
        }
    }

    /// `xosc` (an 8, 12, 16, 20, 24, 40 or 48 MHz crystal or clock: one
    /// whose multiple is 1,440 MHz; over 45 MHz it's halved first) through
    /// PLL0 to a 1,440 MHz VCO, and:
    /// - generator 0, the CPU: 72 MHz (output 0, / 20);
    /// - generator 2: 40 MHz (output 1, / 36), for CAN (whose clock may
    ///   not be faster than the bus's 72 MHz, DS60001921 37.5.6);
    /// - generator 3: 48 MHz (output 2, / 30), for USB and the SERCOMs;
    /// - generator 4: 16 MHz (generator 3's source / 3), for the time
    ///   driver.
    ///
    /// The same generators as the PIC32CK's preset, at the SG00's rates.
    ///
    /// # Panics
    ///
    /// If `xosc`'s rate doesn't divide 1,440 MHz, or is outside 4 to 48 MHz
    /// (at compile time, in a `const`).
    #[cfg(pic32cm_sg_gc)]
    #[must_use]
    pub const fn pll_from_xosc(xosc: Xosc) -> Self {
        let (refdiv, fbdiv) = pll_dividers(xosc, 1_440_000_000);
        let mut generators = [None; GENERATORS];
        generators[0] = Some(Generator::new(Source::Pll0(0)));
        generators[2] = Some(Generator::new(Source::Pll0(1)));
        generators[3] = Some(Generator::new(Source::Pll0(2)));
        generators[4] = Some(Generator::divided(Source::Pll0(2), 3));
        Self {
            xosc: Some(xosc),
            pll0: Some(Pll0 {
                reference: PllReference::Xosc,
                refdiv,
                fbdiv,
                outputs: [Some(20), Some(36), Some(30), None, None],
            }),
            dfll48m: Dfll48m::OpenLoop,
            generators,
        }
    }

    /// The DFLL48M through PLL0 to a 1,440 MHz VCO, for a board without a main
    /// crystal: [`Self::pll_from_xosc`]'s generators at the same nominal
    /// rates (72 MHz CPU, 40 MHz on 2, 48 MHz on 3, 16 MHz on 4).
    ///
    /// The DFLL48M runs open loop, 45.6 to 49.12 MHz over temperature and
    /// voltage (DS60001916 table 40-23), and every rate here moves with it:
    /// near enough for a UART, not for USB, nor for CAN with other nodes. At
    /// its fastest the CPU runs at 73.7 MHz, 2.3 % over its rating, as
    /// Microchip's own 72 MHz projects from the DFLL48M do. For a USB
    /// device, set [`Self::dfll48m`] to [`Dfll48m::UsbRecovery`].
    #[cfg(pic32cm_sg_gc)]
    #[must_use]
    pub const fn pll_from_dfll48m() -> Self {
        let mut config = Self::pll_from_xosc(Xosc::External(DFLL48M_HZ));
        config.xosc = None;
        if let Some(pll) = &mut config.pll0 {
            pll.reference = PllReference::Dfll48m;
        }
        config
    }

    /// The rates this configuration gives, after checking it: nominal ones,
    /// from a DFLL48M at 48 MHz.
    ///
    /// # Errors
    ///
    /// The first rule it breaks.
    pub fn frequencies(&self) -> Result<Frequencies, Error> {
        let xosc = match self.xosc {
            Some(xosc) if !(4_000_000..=48_000_000).contains(&xosc.hz()) => return Err(Error::XoscRange),
            xosc => xosc.map(Xosc::hz),
        };
        let mut pll0 = [None; 5];
        let mut pll0_vco = None;
        if let Some(pll) = self.pll0 {
            let reference = match pll.reference {
                PllReference::Xosc => xosc.ok_or(Error::PllDivider)?,
                PllReference::Dfll48m => DFLL48M_HZ,
            };
            if !(1..=63).contains(&pll.refdiv) || !(21..=1023).contains(&pll.fbdiv) {
                return Err(Error::PllDivider);
            }
            let pfd = reference / u32::from(pll.refdiv);
            if !(4_000_000..=48_000_000).contains(&pfd) {
                return Err(Error::PllReferenceRange);
            }
            let vco = u64::from(reference) * u64::from(pll.fbdiv) / u64::from(pll.refdiv);
            if !(800_000_000..=1_600_000_000).contains(&vco) {
                return Err(Error::PllVcoRange);
            }
            let vco = u32::try_from(vco).map_err(|_| Error::PllVcoRange)?;
            for (rate, divider) in pll0.iter_mut().zip(pll.outputs) {
                if let Some(divider) = divider {
                    if !(1..=63).contains(&divider) {
                        return Err(Error::PllDivider);
                    }
                    *rate = Some(vco / u32::from(divider));
                }
            }
            pll0_vco = Some(vco);
        }
        let mut generators = [None; GENERATORS];
        for (n, (rate, generator)) in generators.iter_mut().zip(self.generators).enumerate() {
            let Some(generator) = generator else { continue };
            let source = match generator.source {
                Source::Xosc => xosc,
                Source::Osculp32k => Some(OSCULP32K_HZ),
                Source::Dfll48m => Some(DFLL48M_HZ),
                Source::Pll0(output) => output.checked_sub(PLL_OUTPUTS).and_then(|i| pll0.get(usize::from(i)).copied().flatten()),
            };
            let source = source.ok_or(Error::GeneratorSource(n))?;
            if generator.divide == 0 {
                return Err(Error::GeneratorSource(n));
            }
            *rate = Some(source / u32::from(generator.divide));
        }
        let cpu = generators[0].ok_or(Error::NoCpuClock)?;
        if cpu > CPU_MAX_HZ {
            return Err(Error::CpuTooFast(cpu));
        }
        Ok(Frequencies { xosc, pll0_vco, pll0, generators })
    }
}

impl Default for Config {
    /// [`Config::boot`].
    fn default() -> Self {
        Self::boot()
    }
}

/// REFDIV and FBDIV taking `xosc` to `vco`: REFDIV 2 over 45 MHz, else 1.
///
/// # Panics
///
/// If `xosc`'s rate doesn't divide `vco`, or is outside 4 to 48 MHz.
const fn pll_dividers(xosc: Xosc, vco: u32) -> (u8, u16) {
    let hz = xosc.hz();
    assert!(hz >= 4_000_000 && hz <= 48_000_000 && vco.is_multiple_of(hz), "the XOSC's rate must divide the preset's VCO");
    let refdiv: u8 = if hz > 45_000_000 { 2 } else { 1 };
    #[expect(clippy::cast_possible_truncation, reason = "at most 360, from the assert")]
    let fbdiv = (vco / hz * refdiv as u32) as u16;
    (refdiv, fbdiv)
}

/// Flash wait states (FCR.CTRLA, AUTOWS off) for a CPU rate: one per 20 MHz
/// over the first, and the address wait state with three or more.
#[cfg(pic32ck)]
fn flash_wait_states(cpu_hz: u32) -> u32 {
    let fws = cpu_hz.saturating_sub(1) / 20_000_000;
    (fws << FCR_FWS_SHIFT) | if fws >= 3 { FCR_ADRWS } else { 0 }
}

/// Flash wait states (FCR.CTRLA, AUTOWS off) for a CPU rate: one per 24 MHz
/// over the first (DS60001921 table 48-41), no address wait state.
#[cfg(pic32cm_sg_gc)]
fn flash_wait_states(cpu_hz: u32) -> u32 {
    (cpu_hz.saturating_sub(1) / 24_000_000) << FCR_FWS_SHIFT
}

static FREQUENCIES: Mutex<Cell<Option<Frequencies>>> = Mutex::new(Cell::new(None));

/// The rates [`crate::init`] set up, or `None` before it.
#[must_use]
pub fn frequencies() -> Option<Frequencies> {
    critical_section::with(|cs| FREQUENCIES.borrow(cs).get())
}

/// Whether an XOSC of `hz` can be the USBHS PHY's reference: it takes
/// 12 or 24 MHz (DS60001795 37.2, note 2; CTRLA.REFCLKSEL).
#[cfg(usb_hs)]
const fn usbhs_reference(hz: u32) -> bool {
    hz == 12_000_000 || hz == 24_000_000
}

/// The rate [`crate::init`] passes the USBHS PHY's PLL from the XOSC (12 or
/// 24 MHz), or `None` if the XOSC is off or at another rate.
#[cfg(usb_hs)]
#[must_use]
pub fn usbhs_reference_hz() -> Option<u32> {
    frequencies().and_then(|f| f.xosc).filter(|&hz| usbhs_reference(hz))
}

/// A generator's rate, once [`crate::init`] has set the clocks up.
#[must_use]
pub fn generator_hz(generator: usize) -> Option<u32> {
    frequencies().and_then(|f| f.generators.get(generator).copied().flatten())
}

/// Whether the DFLL48M is locked to the USB host's start of frame
/// ([`Dfll48m::UsbRecovery`]).
#[cfg(pic32cm_sg_gc)]
#[must_use]
pub fn dfll48m_locked() -> bool {
    read(OSCCTRL_STATUS) & STATUS_DFLLLOCK != 0
}

fn read(address: usize) -> u32 {
    // SAFETY: a clock controller register, read whole.
    unsafe { read_volatile(address as *const u32) }
}

fn write(address: usize, value: u32) {
    // SAFETY: a clock controller register; this module and the drivers'
    // own channels are its only writers.
    unsafe { write_volatile(address as *mut u32, value) }
}

/// Polls `done` up to `polls` times.
fn wait(polls: u32, mut done: impl FnMut() -> bool) -> bool {
    for _ in 0..polls {
        if done() {
            return true;
        }
        core::hint::spin_loop();
    }
    false
}

/// Sets generator `n` in one write, as the datasheet requires, and waits
/// for it to synchronise.
fn set_generator(n: usize, generator: Generator) -> Result<(), Error> {
    // DIV 1 and 0 both mean undivided; IDC must be set for an odd division
    // and clear for an even one.
    let divide = if generator.divide == 1 { 0 } else { u32::from(generator.divide) };
    let idc = if divide % 2 == 1 { IDC } else { 0 };
    write(GCLK_GENCTRL + 4 * n, (divide << DIV_SHIFT) | idc | generator.source.code() | GENEN);
    if wait(1_000_000, || read(GCLK_SYNCBUSY) & (1 << (2 + n)) == 0) { Ok(()) } else { Err(Error::GeneratorTimeout(n)) }
}

/// Feeds peripheral channel `channel` (table 20-2) from generator
/// `generator`, and waits for the channel to report enabled. The HAL's
/// drivers do this for their own peripherals; this is for the others.
pub fn enable_channel(channel: usize, generator: usize) {
    let address = GCLK_PCHCTRL + 4 * channel;
    #[expect(clippy::cast_possible_truncation, reason = "generators number under 16")]
    write(address, generator as u32 | CHEN);
    wait(1_000_000, || read(address) & CHEN != 0);
}

/// Sets the DFLL48M's loop, with the CPU running from it: open loop unless
/// there is a start of frame to tune to, so nothing waits for a lock.
#[cfg(pic32cm_sg_gc)]
fn set_dfll(mode: Dfll48m) -> Result<(), Error> {
    let synced = |bit| if wait(1_000_000, || read(OSCCTRL_SYNCBUSY) & bit == 0) { Ok(()) } else { Err(Error::Dfll48mTimeout) };
    if read(OSCCTRL_DFLLCTRLB) != 0 {
        write(OSCCTRL_DFLLCTRLB, 0);
        synced(DFLL_SYNC_CTRLB)?;
    }
    if mode == Dfll48m::UsbRecovery {
        // Writing DFLLMUL puts the tuning back to the factory calibration.
        write(OSCCTRL_DFLLMUL, DFLL_USB_MUL | DFLL_USB_STEP);
        synced(DFLL_SYNC_MUL)?;
        write(OSCCTRL_DFLLCTRLB, DFLL_USB_RECOVERY);
        synced(DFLL_SYNC_CTRLB)?;
    }
    Ok(())
}

/// Brings `config` up, from whatever the clocks are now.
///
/// # Errors
///
/// [`Config::frequencies`]'s, before anything changes; or the step that
/// didn't complete, with the CPU still on the DFLL48M.
///
/// # Safety
///
/// Once, from [`crate::init`], before any driver uses a generator.
pub(crate) unsafe fn init(config: &Config) -> Result<Frequencies, Error> {
    let frequencies = config.frequencies()?;
    let dfll = Generator::new(Source::Dfll48m);

    // Back to the DFLL48M, at its wait states, if the CPU is elsewhere:
    // the XOSC's and PLL0's settings can't change while they run it.
    if read(GCLK_GENCTRL) & 0x1F != Source::Dfll48m.code() {
        write(FCR_CTRLA, flash_wait_states(CPU_MAX_HZ));
        set_generator(0, dfll)?;
    }
    write(FCR_CTRLA, flash_wait_states(DFLL48M_HZ));
    #[cfg(pic32cm_sg_gc)]
    set_dfll(config.dfll48m)?;

    if let Some(xosc) = config.xosc {
        let control = match xosc {
            Xosc::Crystal(_) => {
                write(OSCCTRL_XOSCCTRLB, XOSC_GRES);
                XOSC_STARTUP | XOSC_XTALEN | XOSC_AGC
            }
            Xosc::External(_) => XOSC_STARTUP,
        };
        #[cfg(usb_hs)]
        let control = control | if usbhs_reference(xosc.hz()) { XOSC_USBHSDIV1 } else { 0 };
        write(OSCCTRL_XOSCCTRLA, 0);
        write(OSCCTRL_XOSCCTRLA, control);
        write(OSCCTRL_XOSCCTRLA, control | XOSC_ENABLE);
        if !wait(50_000_000, || read(OSCCTRL_STATUS) & XOSC_READY != 0) {
            return Err(Error::XoscTimeout);
        }
    }

    if let Some(pll) = config.pll0 {
        // The SG00's PLL runs from the additional regulator (as Zephyr's
        // clock driver for the part does it).
        #[cfg(pic32cm_sg_gc)]
        {
            write(SUPC_VREGCTRL, read(SUPC_VREGCTRL) | VREGCTRL_AVREGEN);
            if !wait(1_000_000, || read(SUPC_STATUS) & STATUS_ADDVREGRDY0 != 0) {
                return Err(Error::RegulatorTimeout);
            }
        }
        let refsel = match pll.reference {
            PllReference::Xosc => 1,
            PllReference::Dfll48m => 2,
        };
        // Table 19-17, by the phase detector's input.
        let reference = match pll.reference {
            PllReference::Xosc => frequencies.xosc.unwrap_or(0),
            PllReference::Dfll48m => DFLL48M_HZ,
        };
        let bwsel = match reference / u32::from(pll.refdiv) {
            0..10_000_000 => 1,
            10_000_000..20_000_000 => 2,
            20_000_000..30_000_000 => 3,
            _ => 4,
        };
        let control = (refsel << PLL_REFSEL_SHIFT) | (bwsel << PLL_BWSEL_SHIFT);
        write(OSCCTRL_PLL0CTRL, 0);
        write(OSCCTRL_PLL0CTRL, control);
        write(OSCCTRL_PLL0REFDIV, u32::from(pll.refdiv));
        write(OSCCTRL_PLL0FBDIV, u32::from(pll.fbdiv));
        // One byte per output, from output 0 in POSTDIVA's low byte: the
        // divider in bits 5:0, OUTEN in bit 7. Off outputs (and the
        // PIC32CK's fractional output 0) keep a legal divider.
        let mut bytes = [0x20u32; 6];
        for (i, output) in pll.outputs.iter().enumerate() {
            if let Some(divider) = output {
                bytes[usize::from(PLL_OUTPUTS) + i] = u32::from(*divider) | PLL_OUTEN;
            }
        }
        write(OSCCTRL_PLL0POSTDIVA, bytes[0] | (bytes[1] << 8) | (bytes[2] << 16) | (bytes[3] << 24));
        // The SG00's POSTDIVB has output 4 alone.
        #[cfg(pic32ck)]
        write(OSCCTRL_PLL0POSTDIVB, bytes[4] | (bytes[5] << 8));
        #[cfg(pic32cm_sg_gc)]
        write(OSCCTRL_PLL0POSTDIVB, bytes[4]);
        write(OSCCTRL_INTFLAG, PLL_LOCK);
        write(OSCCTRL_PLL0CTRL, control | PLL_ENABLE);
        if !wait(10_000_000, || read(OSCCTRL_INTFLAG) & PLL_LOCK != 0) {
            return Err(Error::PllTimeout);
        }
    }

    for (n, generator) in config.generators.iter().enumerate().skip(1) {
        if let Some(generator) = *generator {
            set_generator(n, generator)?;
        }
    }
    // The CPU last, with the wait states for the faster of the two rates
    // while it changes.
    let cpu = frequencies.cpu();
    write(FCR_CTRLA, flash_wait_states(cpu.max(DFLL48M_HZ)));
    if let Some(generator) = config.generators[0] {
        set_generator(0, generator)?;
    }
    write(FCR_CTRLA, flash_wait_states(cpu));
    let _ = read(FCR_CTRLA);
    critical_section::with(|cs| FREQUENCIES.borrow(cs).set(Some(frequencies)));
    Ok(frequencies)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[cfg(usb_hs)]
    #[test]
    fn the_usbhs_phy_takes_12_or_24_mhz() {
        assert!(usbhs_reference(12_000_000));
        assert!(usbhs_reference(24_000_000));
        assert!(!usbhs_reference(16_000_000));
        assert!(!usbhs_reference(48_000_000));
    }

    #[cfg(pic32cm_sg_gc)]
    #[test]
    fn the_sg00_crystal_preset() {
        let c = Config::pll_from_xosc(Xosc::Crystal(12_000_000));
        let f = c.frequencies().unwrap();
        assert_eq!(f.pll0_vco, Some(1_440_000_000));
        assert_eq!(f.pll0, [Some(72_000_000), Some(40_000_000), Some(48_000_000), None, None]);
        assert_eq!(f.generators[0], Some(72_000_000));
        assert_eq!(f.generators[2], Some(40_000_000));
        assert_eq!(f.generators[3], Some(48_000_000));
        assert_eq!(f.generators[4], Some(16_000_000));
        assert_eq!(f.generators[1], None);
        // Output 0 is GENCTRL.SRC 6, "PLL 0 port CLKOUT1" in the data sheet.
        assert_eq!(Source::Pll0(0).code(), 6);
        for hz in [8_000_000, 16_000_000, 24_000_000, 48_000_000] {
            assert_eq!(Config::pll_from_xosc(Xosc::External(hz)).frequencies().unwrap().pll0_vco, Some(1_440_000_000));
        }
        let mut c = c;
        c.pll0.as_mut().unwrap().outputs[0] = Some(19);
        assert_eq!(c.frequencies(), Err(Error::CpuTooFast(75_789_473)));
        c.generators[0] = Some(Generator::new(Source::Pll0(3)));
        assert_eq!(c.frequencies(), Err(Error::GeneratorSource(0)));
        c.generators[0] = Some(Generator::new(Source::Pll0(5)));
        assert_eq!(c.frequencies(), Err(Error::GeneratorSource(0)));
    }

    #[cfg(pic32cm_sg_gc)]
    #[test]
    fn the_dfll48m_preset() {
        let c = Config::pll_from_dfll48m();
        let f = c.frequencies().unwrap();
        assert_eq!(c.pll0.unwrap().reference, PllReference::Dfll48m);
        assert_eq!(f.xosc, None);
        assert_eq!(c.dfll48m, Dfll48m::OpenLoop);
        assert_eq!(f.pll0_vco, Some(1_440_000_000));
        assert_eq!(f.generators, Config::pll_from_xosc(Xosc::Crystal(12_000_000)).frequencies().unwrap().generators);
    }

    #[cfg(pic32cm_sg_gc)]
    #[test]
    fn sg00_wait_states() {
        assert_eq!(flash_wait_states(24_000_000), 0);
        assert_eq!(flash_wait_states(48_000_000), 1 << FCR_FWS_SHIFT);
        assert_eq!(flash_wait_states(72_000_000), 2 << FCR_FWS_SHIFT);
    }

    #[cfg(pic32ck)]
    #[test]
    fn the_crystal_preset() {
        let f = Config::pll_from_xosc(Xosc::Crystal(12_000_000)).frequencies().unwrap();
        assert_eq!(f.pll0_vco, Some(960_000_000));
        assert_eq!(f.generators[0], Some(120_000_000));
        assert_eq!(f.generators[2], Some(80_000_000));
        assert_eq!(f.generators[3], Some(48_000_000));
        assert_eq!(f.generators[4], Some(16_000_000));
        assert_eq!(f.generators[1], None);
        for hz in [8_000_000, 16_000_000, 24_000_000, 48_000_000] {
            assert_eq!(Config::pll_from_xosc(Xosc::External(hz)).frequencies().unwrap().pll0_vco, Some(960_000_000));
        }
    }

    #[test]
    fn boot() {
        let f = Config::boot().frequencies().unwrap();
        assert_eq!(f.cpu(), DFLL48M_HZ);
        assert_eq!(f.generators[1..], [None; GENERATORS - 1]);
    }

    #[cfg(pic32ck)]
    #[test]
    fn checks() {
        let mut c = Config::pll_from_xosc(Xosc::Crystal(12_000_000));
        c.generators[0] = Some(Generator::new(Source::Pll0(1)));
        assert_eq!(c.frequencies(), Err(Error::GeneratorSource(0)));
        c.generators[0] = Some(Generator::divided(Source::Pll0(2), 0));
        assert_eq!(c.frequencies(), Err(Error::GeneratorSource(0)));
        c.generators[0] = None;
        assert_eq!(c.frequencies(), Err(Error::NoCpuClock));

        let mut c = Config::pll_from_xosc(Xosc::Crystal(12_000_000));
        c.pll0.as_mut().unwrap().outputs[1] = Some(7);
        assert_eq!(c.frequencies(), Err(Error::CpuTooFast(137_142_857)));
        c.pll0.as_mut().unwrap().fbdiv = 140;
        assert_eq!(c.frequencies(), Err(Error::PllVcoRange));
        c.pll0.as_mut().unwrap().refdiv = 4;
        assert_eq!(c.frequencies(), Err(Error::PllReferenceRange));

        let mut c = Config::boot();
        c.xosc = Some(Xosc::Crystal(50_000_000));
        assert_eq!(c.frequencies(), Err(Error::XoscRange));
        c.xosc = None;
        c.generators[1] = Some(Generator::new(Source::Xosc));
        assert_eq!(c.frequencies(), Err(Error::GeneratorSource(1)));
    }

    #[cfg(pic32ck)]
    #[test]
    fn wait_states() {
        assert_eq!(flash_wait_states(20_000_000), 0);
        assert_eq!(flash_wait_states(48_000_000), 2 << FCR_FWS_SHIFT);
        assert_eq!(flash_wait_states(60_000_000), 2 << FCR_FWS_SHIFT);
        assert_eq!(flash_wait_states(80_000_000), (3 << FCR_FWS_SHIFT) | FCR_ADRWS);
        assert_eq!(flash_wait_states(120_000_000), (5 << FCR_FWS_SHIFT) | FCR_ADRWS);
    }
}
