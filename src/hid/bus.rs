//! Win32 HID access: list every HID collection with its ids and report sizes, and open one for
//! feature and output reports. Listing opens each collection without access rights, which
//! works also for the keyboards Windows holds open.

use super::{Info, Io};
use crate::controller::{Error, Result};
use std::ffi::c_void;
use windows::core::PCWSTR;
use windows::Win32::Devices::DeviceAndDriverInstallation::{
    SetupDiDestroyDeviceInfoList, SetupDiEnumDeviceInterfaces, SetupDiGetClassDevsW, SetupDiGetDeviceInterfaceDetailW,
    DIGCF_DEVICEINTERFACE, DIGCF_PRESENT, SP_DEVICE_INTERFACE_DATA, SP_DEVICE_INTERFACE_DETAIL_DATA_W,
};
use windows::Win32::Devices::HumanInterfaceDevice::{
    HidD_FreePreparsedData, HidD_GetAttributes, HidD_GetFeature, HidD_GetHidGuid, HidD_GetPreparsedData,
    HidD_SetFeature, HidP_GetCaps, HIDD_ATTRIBUTES, HIDP_CAPS, PHIDP_PREPARSED_DATA,
};
use windows::Win32::Foundation::{CloseHandle, GENERIC_READ, GENERIC_WRITE, HANDLE, WAIT_ABANDONED, WAIT_OBJECT_0};
use windows::Win32::Storage::FileSystem::{
    CreateFileW, WriteFile, FILE_FLAGS_AND_ATTRIBUTES, FILE_SHARE_READ, FILE_SHARE_WRITE, OPEN_EXISTING,
};
use windows::Win32::System::Threading::{CreateMutexW, ReleaseMutex, WaitForSingleObject};

/// `HIDP_STATUS_SUCCESS`.
const HIDP_SUCCESS: i32 = 0x0011_0000;

/// An open HID collection, closed on drop.
pub struct Device(HANDLE);

impl Drop for Device {
    fn drop(&mut self) {
        unsafe {
            let _ = CloseHandle(self.0);
        }
    }
}

impl Device {
    /// Open `path` for reports (read and write, shared).
    ///
    /// # Errors
    /// `Error::Os` when Windows refuses to open it.
    pub fn open(path: &str) -> Result<Device> {
        open(path, GENERIC_READ.0 | GENERIC_WRITE.0)
    }
}

/// A named mutex, held until dropped. Acer's services hold one around each EC HID exchange.
pub struct NamedLock(HANDLE);

impl NamedLock {
    /// Wait up to `timeout_ms` for the mutex `name`; `None` when it can't be created (a `Global\`
    /// name needs administrator rights) or the wait times out. Callers go on without it, as Acer's
    /// QA agent does.
    #[must_use]
    pub fn acquire(name: &str, timeout_ms: u32) -> Option<NamedLock> {
        unsafe {
            let h = CreateMutexW(None, false, &windows::core::HSTRING::from(name)).ok()?;
            let r = WaitForSingleObject(h, timeout_ms);
            if r == WAIT_OBJECT_0 || r == WAIT_ABANDONED {
                Some(NamedLock(h))
            } else {
                let _ = CloseHandle(h);
                None
            }
        }
    }
}

impl Drop for NamedLock {
    fn drop(&mut self) {
        unsafe {
            let _ = ReleaseMutex(self.0);
            let _ = CloseHandle(self.0);
        }
    }
}

impl Io for Device {
    fn set_feature(&self, report: &[u8]) -> Result<()> {
        let len = u32::try_from(report.len()).map_err(|_| Error::Range("report length"))?;
        ok(unsafe { HidD_SetFeature(self.0, report.as_ptr().cast::<c_void>(), len) }, "HidD_SetFeature")
    }

    fn get_feature(&self, report: &mut [u8]) -> Result<()> {
        let len = u32::try_from(report.len()).map_err(|_| Error::Range("report length"))?;
        ok(unsafe { HidD_GetFeature(self.0, report.as_mut_ptr().cast::<c_void>(), len) }, "HidD_GetFeature")
    }

    fn write(&self, report: &[u8]) -> Result<()> {
        unsafe { WriteFile(self.0, Some(report), None, None) }.map_err(|e| Error::Os(format!("HID write: {e}")))
    }
}

/// `Error::Os` naming `what` unless `done`.
fn ok(done: bool, what: &str) -> Result<()> {
    if done {
        Ok(())
    } else {
        Err(Error::Os(format!("{what} failed")))
    }
}

/// Open `path` with `access` (0 = query only), shared for reading and writing.
fn open(path: &str, access: u32) -> Result<Device> {
    let wide: Vec<u16> = path.encode_utf16().chain([0]).collect();
    let share = FILE_SHARE_READ | FILE_SHARE_WRITE;
    unsafe {
        CreateFileW(PCWSTR(wide.as_ptr()), access, share, None, OPEN_EXISTING, FILE_FLAGS_AND_ATTRIBUTES(0), None)
    }
    .map(Device)
    .map_err(|e| Error::Os(format!("open HID device: {e}")))
}

/// Vendor and product ids, usage page and usage, report lengths of an open collection.
fn describe(path: &str, d: &Device) -> Option<Info> {
    unsafe {
        let mut attrs = HIDD_ATTRIBUTES { Size: crate::system::size_u32::<HIDD_ATTRIBUTES>(), ..Default::default() };
        if !HidD_GetAttributes(d.0, &raw mut attrs) {
            return None;
        }
        let mut pre = PHIDP_PREPARSED_DATA::default();
        if !HidD_GetPreparsedData(d.0, &raw mut pre) {
            return None;
        }
        let mut caps = HIDP_CAPS::default();
        let status = HidP_GetCaps(pre, &raw mut caps);
        let _ = HidD_FreePreparsedData(pre);
        (status.0 == HIDP_SUCCESS).then(|| Info {
            path: path.to_string(),
            vid: attrs.VendorID,
            pid: attrs.ProductID,
            usage_page: caps.UsagePage,
            usage: caps.Usage,
            feature_len: caps.FeatureReportByteLength,
            output_len: caps.OutputReportByteLength,
        })
    }
}

/// Every HID collection present, with its ids and report sizes. Read-only; collections that
/// can't be described are left out.
#[must_use]
pub fn list() -> Vec<Info> {
    let mut out = Vec::new();
    unsafe {
        let guid = HidD_GetHidGuid();
        let Ok(set) =
            SetupDiGetClassDevsW(Some(&raw const guid), PCWSTR::null(), None, DIGCF_PRESENT | DIGCF_DEVICEINTERFACE)
        else {
            return out;
        };
        for index in 0.. {
            let mut iface = SP_DEVICE_INTERFACE_DATA {
                cbSize: crate::system::size_u32::<SP_DEVICE_INTERFACE_DATA>(),
                ..Default::default()
            };
            if SetupDiEnumDeviceInterfaces(set, None, &raw const guid, index, &raw mut iface).is_err() {
                break;
            }
            if let Some(path) = interface_path(set, &iface) {
                if let Some(info) = open(&path, 0).ok().and_then(|d| describe(&path, &d)) {
                    out.push(info);
                }
            }
        }
        let _ = SetupDiDestroyDeviceInfoList(set);
    }
    out
}

/// The device path of a device interface (`SP_DEVICE_INTERFACE_DETAIL_DATA_W::DevicePath`).
unsafe fn interface_path(
    set: windows::Win32::Devices::DeviceAndDriverInstallation::HDEVINFO,
    iface: &SP_DEVICE_INTERFACE_DATA,
) -> Option<String> {
    let mut needed = 0u32;
    let _ = SetupDiGetDeviceInterfaceDetailW(set, iface, None, 0, Some(&raw mut needed), None);
    if needed < 8 {
        return None;
    }
    // A u32 buffer keeps the structure aligned; cbSize is the fixed part's size (8 on x64).
    let mut buf = vec![0u32; (needed as usize).div_ceil(4)];
    let detail = buf.as_mut_ptr().cast::<SP_DEVICE_INTERFACE_DETAIL_DATA_W>();
    (*detail).cbSize = crate::system::size_u32::<SP_DEVICE_INTERFACE_DETAIL_DATA_W>();
    SetupDiGetDeviceInterfaceDetailW(set, iface, Some(detail), needed, None, None).ok()?;
    let path = std::ptr::addr_of!((*detail).DevicePath).cast::<u16>();
    let max = (needed as usize - std::mem::offset_of!(SP_DEVICE_INTERFACE_DETAIL_DATA_W, DevicePath)) / 2;
    let chars = std::slice::from_raw_parts(path, max);
    let len = chars.iter().position(|&c| c == 0).unwrap_or(max);
    Some(String::from_utf16_lossy(&chars[..len]))
}

#[cfg(test)]
mod tests {
    #[test]
    fn listing_works_on_any_machine() {
        // Every Windows PC has some HID collection (keyboard, mouse, sensors, buttons); a CI
        // machine may not, so only the shape is checked.
        let all = super::list();
        assert!(all.iter().all(|i| !i.path.is_empty()), "{all:?}");
    }
}
