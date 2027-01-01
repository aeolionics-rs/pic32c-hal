// SPDX-FileCopyrightText: 2026 Aeolionics, LLC
//
// SPDX-License-Identifier: MIT OR Apache-2.0

//! Turns the chip feature into cfgs naming its family and the versions of
//! the peripheral IP it has, as embassy-stm32 does: drivers branch on the IP
//! (`sercom_v6`, `port_v1`, ...), not on the chip, so a new chip with the
//! same IP gets the same code.
//!
//! - `pic32ck`: the PIC32CK SG/GC (Cortex-M33), with `pic32ck_sg` or
//!   `pic32ck_gc` for the variant (the SG has `TrustZone` and the HSM, so
//!   its own PAC and Secure views), `pic32ck_1025` or `pic32ck_2051` for
//!   the flash, and `pins_064`, `pins_100` or `pins_144` for the package,
//!   which picks the chip's pins file. `sercom_v6` (FIFO, 32-bit
//!   DATA, four interrupt lines per SERCOM), `port_v4` (open drain, 2-bit
//!   slew), `dma_axi` (its own DMA IP), `adc_msh`, `rtc_v3`, `wdt_v2`,
//!   `eic_v1`, `cmcc`, `fcw` and `fcw_v1` (FCW 03433), `trng`, `mcan`,
//!   `gmac`, `usb_fs`, `usb_hs` (a MUSB core; not in the 64-pin package).
//! - `pic32cm_pl`: the PIC32CM PL10 (Cortex-M0+). `sercom_v1` (no FIFO,
//!   16-bit DATA, one interrupt line per SERCOM, bus clocks off at reset),
//!   `port_v1` (no open drain, 1-bit slew), `dma_u2223` (the SG00's DMAC,
//!   with 2 channels), `wdt_v1` (the CK's WDT with SYNCBUSY.CLEAR at bit 4
//!   and its own reset causes), `nvmctrl` (its flash controller: 512-byte
//!   pages, 32-bit word writes), `rtc_v3` (the CK's RTC; its OSC32KCTRL
//!   differs), `eic_v1` (the CK's EIC with one vector and no PINSTATE)
//!   and `adc_06272` (its ADC, IP 06272, laid out like an AVR Dx's).
//! - `pic32cm_sg_gc`: the PIC32CM SG00 and GC00 (Cortex-M23), with
//!   `pic32cm_sg` or `pic32cm_gc` for the variant (the GC is the SG without
//!   `TrustZone`, the HSM, the PUF and the `TrustRAM`, so its own PAC), and
//!   `pins_048`, `pins_064` or `pins_100` for the package. The PIC32CK's
//!   `sercom_v6`, `port_v4`, `wdt_v2` and `mcan` (its `M_CAN` is 3.3.0, in a
//!   wrapper), `dma_u2223` (the SAM D21/C21 kind of DMAC), and `fcw` and
//!   `fcw_v2` (FCW 04971: NVMOP in its own register, 16-byte quad writes,
//!   one panel); the other modules whose IP it shares wait to be checked
//!   on it.
//! - `pic32cm_gv`: the PIC32CM GV00 (Cortex-M0+), a generation older than
//!   the others: the SAM D20's IP. `sercom_v0` (no FIFO, 16-bit DATA, one
//!   interrupt line per SERCOM, bus clocks off at reset, the registers at
//!   other offsets, synchronisation in STATUS.SYNCBUSY, no RTS/CTS) and
//!   `port_v0` (`port_v1` with drive strength in place of slew control),
//!   `nvmctrl_v0` (its flash controller: 256-byte rows, a 64-byte page
//!   buffer written by command) and `wdt_v0` (the others' WDT registers,
//!   its synchronisation in STATUS, a generic clock, the reset causes in the
//!   PM), `rtc_v0` (the others' RTC registers at other offsets, a read of
//!   CLOCK asked for first, a generic clock) and `eic_v0` (the others' EIC
//!   less ASYNCH and PINSTATE, at other offsets, its edges on a generic
//!   clock), `adc_u2204` (its ADC, the SAM D20's, with a gain stage) and
//!   `dac` (its 10-bit DAC, which no other chip here has). Its
//!   clocks (SYSCTRL, PM, and a GCLK programmed through ID fields), TC and
//!   the rest are its own; it has no DMA controller.
//!
//! `dma` is set with either DMA IP: the drivers that take DMA channels
//! (`uart`, `spi`) need only that.
//!
//! With feature `time-driver`, it also sets `time_driver` to the counter the
//! time driver takes: the one a `time-driver-*` feature names, else the
//! chip's usual one (`tcc0` on the PIC32CK, the SG00 and the GC00, `tc0_tc1` on the
//! PL10 and the GV00).

use std::env;

const ALL: &[&str] = &[
    "pic32ck",
    "pic32ck_sg",
    "pic32ck_gc",
    "pic32ck_1025",
    "pic32ck_2051",
    "pins_048",
    "pins_064",
    "pins_100",
    "pins_144",
    "pic32cm_pl",
    "pic32cm_sg_gc",
    "pic32cm_sg",
    "pic32cm_gc",
    "pic32cm_gv",
    "sercom_v6",
    "sercom_v1",
    "sercom_v0",
    "port_v4",
    "port_v1",
    "port_v0",
    "dma",
    "dma_axi",
    "dma_u2223",
    "adc_msh",
    "adc_06272",
    "adc_u2204",
    "dac",
    "rtc_v3",
    "rtc_v0",
    "wdt_v2",
    "wdt_v1",
    "wdt_v0",
    "eic_v1",
    "eic_v0",
    "cmcc",
    "fcw",
    "fcw_v1",
    "fcw_v2",
    "nvmctrl",
    "nvmctrl_v0",
    "trng",
    "mcan",
    "gmac",
    "usb_fs",
    "usb_hs",
];

/// The counters the time driver can take on each family, the first the
/// usual one; each is feature `time-driver-<name>` with `_` as `-`.
const PIC32CK_TIMERS: &[&str] = &["tcc0", "tcc1", "tcc2", "tcc3", "tcc4", "tcc5", "tcc6", "tcc7"];
const PIC32CM_PL_TIMERS: &[&str] = &["tc0_tc1", "tc0", "tc1", "tc2"];
/// The GV00's: TC0 and TC1 paired, or TC0, TC1 or TC2 alone (the PL10's
/// names; TC3 to TC7 aren't offered yet).
const PIC32CM_GV_TIMERS: &[&str] = &["tc0_tc1", "tc0", "tc1", "tc2"];
/// The SG00's and the GC00's.
const PIC32CM_SG_GC_TIMERS: &[&str] = &["tcc0", "tcc1", "tcc2", "tcc3", "tcc4", "tcc5", "tcc6"];

const PIC32CK: &[&str] = &[
    "pic32ck",
    "sercom_v6",
    "port_v4",
    "dma",
    "dma_axi",
    "adc_msh",
    "rtc_v3",
    "wdt_v2",
    "eic_v1",
    "cmcc",
    "fcw",
    "fcw_v1",
    "trng",
    "mcan",
    "gmac",
    "usb_fs",
    "usb_hs",
];

const PIC32CM_PL: &[&str] = &["pic32cm_pl", "sercom_v1", "port_v1", "dma", "dma_u2223", "wdt_v1", "nvmctrl", "rtc_v3", "eic_v1", "adc_06272"];

const PIC32CM_SG_GC: &[&str] = &["pic32cm_sg_gc", "sercom_v6", "port_v4", "dma", "dma_u2223", "fcw", "fcw_v2", "rtc_v3", "eic_v1", "adc_msh", "wdt_v2", "mcan", "usb_fs"];

const PIC32CM_GV: &[&str] = &["pic32cm_gv", "sercom_v0", "port_v0", "nvmctrl_v0", "wdt_v0", "rtc_v0", "eic_v0", "adc_u2204", "dac"];

fn main() {
    for cfg in ALL {
        println!("cargo::rustc-check-cfg=cfg({cfg})");
    }
    let timers: Vec<String> = PIC32CK_TIMERS.iter().chain(PIC32CM_PL_TIMERS).map(|t| format!("\"{t}\"")).collect();
    println!("cargo::rustc-check-cfg=cfg(time_driver, values({}))", timers.join(", "));
    let feature = |name: &str| env::var_os(format!("CARGO_FEATURE_{}", name.to_uppercase().replace('-', "_"))).is_some();

    // The chip features that are on, each with its cfgs and its counters.
    let mut chosen: Vec<(String, Vec<String>, &[&str])> = Vec::new();
    for density in ["1025", "2051"] {
        for variant in ["sg", "gc"] {
            for package in ["064", "100", "144"] {
                let name = format!("pic32ck{density}{variant}01{package}");
                if feature(&name) {
                    // The 64-pin package has no pins for the high-speed USB.
                    let mut cfgs: Vec<String> = PIC32CK.iter().filter(|cfg| package != "064" || **cfg != "usb_hs").map(ToString::to_string).collect();
                    cfgs.extend([format!("pic32ck_{variant}"), format!("pic32ck_{density}"), format!("pins_{package}")]);
                    chosen.push((name, cfgs, PIC32CK_TIMERS));
                }
            }
        }
    }
    for (name, variant, package) in [
        ("pic32cm5112sg00100", "pic32cm_sg", "pins_100"),
        ("pic32cm5112gc00048", "pic32cm_gc", "pins_048"),
        ("pic32cm5112gc00064", "pic32cm_gc", "pins_064"),
        ("pic32cm5112gc00100", "pic32cm_gc", "pins_100"),
    ] {
        if feature(name) {
            let cfgs = PIC32CM_SG_GC.iter().copied().chain([variant, package]).map(ToString::to_string).collect();
            chosen.push((name.to_string(), cfgs, PIC32CM_SG_GC_TIMERS));
        }
    }
    for (name, cfgs, timers) in [("pic32cm6408pl10048", PIC32CM_PL, PIC32CM_PL_TIMERS), ("pic32cm3204gv00064", PIC32CM_GV, PIC32CM_GV_TIMERS)] {
        if feature(name) {
            chosen.push((name.to_string(), cfgs.iter().map(ToString::to_string).collect(), timers));
        }
    }
    assert!(chosen.len() <= 1, "choose one chip: features {} are all on", chosen.iter().map(|(name, ..)| format!("`{name}`")).collect::<Vec<_>>().join(", "));
    // With none, lib.rs says so.
    let (cfgs, timers): (Vec<String>, &[&str]) = chosen.pop().map_or((Vec::new(), &[]), |(_, cfgs, timers)| (cfgs, timers));
    for cfg in &cfgs {
        println!("cargo::rustc-cfg={cfg}");
    }
    // Flash reads that return uncorrectable ECC errors: always on the
    // PIC32CK (FCW 03433), on the SG00 and GC00 (04971) with `flash-ecc-hard-fault`.
    let has = |cfg: &str| cfgs.iter().any(|c| c == cfg);
    println!("cargo::rustc-check-cfg=cfg(flash_ecc_checked)");
    if has("fcw_v1") || (has("fcw_v2") && feature("flash-ecc-hard-fault")) {
        println!("cargo::rustc-cfg=flash_ecc_checked");
    }
    let named: Vec<&str> = PIC32CK_TIMERS.iter().chain(PIC32CM_PL_TIMERS).copied().filter(|t| feature(&format!("time-driver-{t}"))).collect();
    let timer = match named.as_slice() {
        [] => timers.first().copied().filter(|_| feature("time-driver")),
        [one] if timers.contains(one) => Some(*one),
        [one] => panic!("feature time-driver-{}: this chip has no such counter (it has {})", one.replace('_', "-"), timers.join(", ").replace('_', "-")),
        more => panic!("time-driver-* features for more than one counter: {}", more.join(", ").replace('_', "-")),
    };
    if let Some(timer) = timer {
        println!("cargo::rustc-cfg=time_driver=\"{timer}\"");
    }
    rng(&cfgs.iter().map(String::as_str).collect::<Vec<_>>(), feature("embassy-crypto-rng"));
}

/// What `embassy-crypto-rng` hands out, chosen by the application through `PIC32C_HAL_RNG`: an
/// environment variable rather than a feature, so that no dependency can change it for the program.
fn rng(cfgs: &[&str], enabled: bool) {
    const VAR: &str = "PIC32C_HAL_RNG";
    const CONSTRUCTIONS: &[&str] = &["drbg", "raw"];
    println!("cargo::rerun-if-env-changed={VAR}");
    let values: Vec<String> = CONSTRUCTIONS.iter().map(|c| format!("\"{c}\"")).collect();
    println!("cargo::rustc-check-cfg=cfg(rng_construction, values({}))", values.join(", "));
    let chosen = env::var(VAR).ok();
    if !enabled {
        if let Some(value) = chosen {
            println!("cargo::warning=pic32c-hal: {VAR}={value} does nothing without the embassy-crypto-rng feature");
        }
        return;
    }
    assert!(cfgs.contains(&"trng"), "feature embassy-crypto-rng: this chip has no TRNG");
    let construction = chosen.as_deref().unwrap_or("drbg");
    assert!(CONSTRUCTIONS.contains(&construction), "{VAR}={construction}: expected one of {}", CONSTRUCTIONS.join(", "));
    if construction == "raw" {
        println!("cargo::warning=pic32c-hal: {VAR}=raw: the embassy-crypto RNG returns unconditioned TRNG words (health-checked)");
    }
    println!("cargo::rustc-cfg=rng_construction=\"{construction}\"");
}
