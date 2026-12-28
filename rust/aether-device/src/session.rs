//! Opening the real board (hidapi). Called only by the app's `connect`; no
//! test calls into this module.

use crate::driver::{Driver, Inert};
use crate::keymap::KeyMap;
use crate::magnet::Magnet;
use crate::mini60::{Mini60, Mini60Profile};
use crate::link::{self, hid, InterfaceInfo};
use crate::win60::{LightRange, Win60};
use std::sync::Arc;

/// One attached HID collection as enumeration reports it (for board detection).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct SeenDevice {
    pub vid: u16,
    pub pid: u16,
    pub product: Option<String>,
}

/// Every attached HID collection's ids and product string.
pub fn enumerate_all(api: &mut hidapi::HidApi) -> Vec<SeenDevice> {
    let _ = api.refresh_devices();
    api.device_list()
        .map(|d| SeenDevice {
            vid: d.vendor_id(),
            pid: d.product_id(),
            product: d.product_string().map(|s| s.trim().to_string()).filter(|s| !s.is_empty()),
        })
        .collect()
}

/// One row of the submit-a-board picker (`Api.list_hid_devices`), before grouping.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct HidRow {
    pub path: String,
    pub vid: u16,
    pub pid: u16,
    pub manufacturer: String,
    pub product: String,
    pub usage_page: u16,
    pub interface_number: i32,
}

/// Every HID collection, in enumeration order.
pub fn hid_rows(api: &mut hidapi::HidApi) -> Vec<HidRow> {
    let _ = api.refresh_devices();
    api.device_list()
        .map(|d| HidRow {
            path: d.path().to_string_lossy().into_owned(),
            vid: d.vendor_id(),
            pid: d.product_id(),
            manufacturer: d.manufacturer_string().unwrap_or("").to_string(),
            product: d.product_string().unwrap_or("").to_string(),
            usage_page: d.usage_page(),
            interface_number: d.interface_number(),
        })
        .collect()
}

/// Open a device path for READ-ONLY capture of unknown hardware. The caller
/// must never write to the returned link.
pub fn open_path_read_only(api: &mut hidapi::HidApi, path: &str) -> Result<Box<dyn link::Link>, String> {
    let info = InterfaceInfo { path: path.to_string(), usage_page: 0, usage: 0, interface_number: -1 };
    hid::open(api, &info).map(|l| Box::new(l) as Box<dyn link::Link>).map_err(|e| e.to_string())
}

/// Is a device with these ids attached (`AulaDevice.present`)?
pub fn present(api: &mut hidapi::HidApi, vid: u16, pid: u16) -> bool {
    !hid::enumerate(api, vid, pid).is_empty()
}

/// Which collections of a VID:PID may belong to the board being opened.
/// Several keyboards share one VID:PID and only the USB product string tells
/// them apart, so with more than one attached the ids alone would pick a
/// neighbour and write this board's key indices to it. A device carrying one
/// of `own` wins. Without one, only the `fallback` entry of the ids (the one an
/// unknown string resolves to) may take a device no other entry claims.
pub fn product_matches(product: Option<&str>, strings: &[String]) -> bool {
    let norm = |s: &str| s.trim().to_lowercase();
    product.is_some_and(|p| strings.iter().any(|s| norm(s) == norm(p)))
}

/// `products[i]` is the product string of `items[i]`.
pub fn pick_by_product<T>(items: Vec<T>, products: &[Option<String>], own: &[String], others: &[String], fallback: bool) -> Vec<T> {
    let mine: Vec<bool> = products.iter().map(|p| product_matches(p.as_deref(), own)).collect();
    let any_mine = mine.contains(&true);
    items
        .into_iter()
        .zip(mine.iter().zip(products))
        .filter(|(_, (m, p))| if any_mine { **m } else { fallback && !product_matches(p.as_deref(), others) })
        .map(|(i, _)| i)
        .collect()
}

/// What the registry says about the board to open.
#[derive(Debug, Clone)]
pub struct BoardSpec {
    pub name: String,
    pub vid: u16,
    pub pid: u16,
    pub usage_page: Option<u16>,
    /// This entry's USB product strings.
    pub product_strings: Vec<String>,
    /// Product strings claimed by OTHER entries with the same VID:PID.
    pub sibling_strings: Vec<String>,
    /// This entry is what an unknown product string on these ids resolves to.
    pub fallback: bool,
    /// The registry `protocol` (Python module name); `None` = not decoded.
    pub protocol: Option<String>,
    pub range: LightRange,
    /// Experimental protocols the user opted into (`AETHER_EXPERIMENTAL`).
    pub experimental: Vec<String>,
    /// MINI 60 family: frame size and the registry lighting block
    /// (`drivers.mini60.frame_len_for_profile` + the profile's `lighting`).
    pub mini60: Mini60Profile,
    /// A MINI 60 family board on which only lighting is proven (registry
    /// `actuation: "wip"`): every other write is refused.
    pub lighting_only: bool,
    /// The board's layout JSON text (the magnet driver maps design codes to key ids with it).
    pub keymap_json: Option<String>,
}

pub struct OpenedBoard {
    pub driver: Arc<dyn Driver>,
    pub iface: InterfaceInfo,
    pub serial: Option<String>,
}

/// The protocols this build can drive (`drivers.get_driver`'s table).
///
/// `protocol_sonix` / `protocol_sayo` open the device but get the inert driver, like Python's
/// `NullDriver` for them (their frames are decoded but no driver exists). `protocol_magnet` is
/// always drivable; only its live travel stream needs `AETHER_EXPERIMENTAL=magnet`.
pub fn protocol_ported(protocol: Option<&str>) -> bool {
    matches!(
        protocol,
        None | Some("protocol" | "protocol_mini60" | "protocol_magnet" | "protocol_sonix" | "protocol_sayo")
    )
}

/// `drivers.LightingOnlyDriver`: the family driver's lighting passes through, every other
/// operation is the trait's `Unsupported` default.
struct LightingOnly(Mini60);

impl Driver for LightingOnly {
    fn name(&self) -> &str {
        self.0.name()
    }
    fn supports(&self, feature: &str) -> bool {
        matches!(feature, "lighting" | "lighting_read" | "device_info")
    }
    fn connect(&self) -> crate::driver::DResult<()> {
        self.0.connect()
    }
    fn rx_age(&self) -> Option<std::time::Duration> {
        self.0.rx_age()
    }
    fn device_info(&self) -> crate::driver::DResult<Option<(Option<String>, Option<String>)>> {
        self.0.device_info()
    }
    fn set_lighting(&self, light: &aether_protocol::Light) -> crate::driver::DResult<()> {
        self.0.set_lighting(light)
    }
}

/// Find the board's vendor collection, open it, pick its driver and run the
/// driver's handshake.
pub fn open_board(api: &mut hidapi::HidApi, spec: &BoardSpec) -> Result<OpenedBoard, String> {
    if !protocol_ported(spec.protocol.as_deref()) {
        return Err(format!(
            "{}: its protocol ({}) is not in the Rust build yet",
            spec.name,
            spec.protocol.as_deref().unwrap_or("?")
        ));
    }
    let found = hid::enumerate(api, spec.vid, spec.pid);
    let products: Vec<Option<String>> = found
        .iter()
        .map(|i| {
            api.device_list()
                .find(|d| d.path().to_bytes() == i.path.as_bytes())
                .and_then(hidapi::DeviceInfo::product_string)
                .map(str::to_owned)
        })
        .collect();
    let matches = pick_by_product(found, &products, &spec.product_strings, &spec.sibling_strings, spec.fallback);
    let strict = cfg!(target_os = "macos");
    let page = spec.usage_page.unwrap_or(link::VENDOR_USAGE_PAGE);
    let iface = link::find_vendor_interface(&matches, page, strict)
        .map_err(|link::PickError::Unresolved(why)| why)?
        .ok_or_else(|| format!("keyboard not found (is the {} plugged in by USB?)", spec.name))?;
    // The device list was refreshed above; serial_number only accesses its cached metadata.
    let serial = api.device_list()
        .find(|d| d.path().to_bytes() == iface.path.as_bytes())
        .and_then(hidapi::DeviceInfo::serial_number)
        .map(str::trim)
        .filter(|s| !s.is_empty())
        .map(str::to_owned);
    let dev = hid::open(api, &iface).map_err(|e| e.to_string())?;
    let driver: Arc<dyn Driver> = build_driver(spec, Box::new(dev))?;
    driver.connect().map_err(|e| e.to_string())?;
    Ok(OpenedBoard { driver, iface, serial })
}

/// `drivers.get_driver`: the driver for `spec.protocol` over an opened link. Split out so the
/// app's mock hardware builds exactly the same drivers.
pub fn build_driver(spec: &BoardSpec, link: Box<dyn link::Link>) -> Result<Arc<dyn Driver>, String> {
    Ok(match spec.protocol.as_deref() {
        Some("protocol") => Arc::new(Win60::named(&spec.name, link, spec.range)),
        Some("protocol_mini60") => {
            let mut profile = spec.mini60.clone();
            profile.name = Some(spec.name.clone());
            let mut drv = Mini60::new(link, profile).map_err(|e| e.to_string())?;
            drv.experimental_f75 = spec.experimental.iter().any(|f| f == "f75");
            if spec.lighting_only {
                Arc::new(LightingOnly(drv))
            } else {
                Arc::new(drv)
            }
        }
        Some("protocol_magnet") => {
            let km = spec
                .keymap_json
                .as_deref()
                .ok_or_else(|| format!("{}: no keymap loaded", spec.name))
                .and_then(|t| KeyMap::from_json(t).map_err(|e| e.to_string()))?;
            let mut m = Magnet::named(&spec.name, link, km);
            m.experimental = spec.experimental.iter().any(|f| f == "magnet");
            Arc::new(m)
        }
        _ => Arc::new(Inert::new(&spec.name, link)),
    })
}

#[cfg(test)]
mod pick_tests {
    use super::*;

    fn pick(products: &[Option<&str>], own: &[&str], others: &[&str]) -> Vec<usize> {
        let p: Vec<Option<String>> = products.iter().map(|p| p.map(str::to_owned)).collect();
        let s = |v: &[&str]| v.iter().map(|s| s.to_string()).collect::<Vec<_>>();
        pick_by_product((0..p.len()).collect(), &p, &s(own), &s(others), true)
    }

    #[test]
    fn a_sibling_entry_never_takes_an_unknown_device() {
        let p = vec![Some("Something new".to_string()), None];
        let own = vec!["AULA F75 HE Dongle".to_string()];
        assert!(pick_by_product(vec![0, 1], &p, &own, &[], false).is_empty());
    }

    #[test]
    fn the_boards_own_string_wins_over_a_neighbour_on_the_same_ids() {
        let seen = [Some("WIN 60 HE"), Some("win 68 he ")];
        assert_eq!(pick(&seen, &["WIN 68 HE"], &["WIN 60 HE"]), [1]);
        assert_eq!(pick(&seen, &["WIN 60 HE"], &["WIN 68 HE"]), [0]);
    }

    #[test]
    fn without_its_own_string_only_unclaimed_devices_qualify() {
        assert!(pick(&[Some("AULA F75 HE Dongle")], &["MINI 60 HE PRO Dongle"], &["AULA F75 HE Dongle"]).is_empty());
        assert_eq!(pick(&[Some("Something new"), None], &["WIN 60 HE"], &["WIN 68 HE"]), [0, 1]);
    }
}
