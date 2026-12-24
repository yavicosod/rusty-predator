//! COM/WMI access to the BIOS interface in `ROOT\WMI`: method calls on `AcerGamingFunction`,
//! `APGeAction` and `BatteryControl` (`Wmi`, the app's `Backend`), the raw SMBIOS tables, and
//! `APGeEvent` notifications (`EventStream`).
//!
//! Each call fills the method's input-parameter object (`protocol::Method::arg_names` gives the
//! names), converting every value to the CIM type the class declares for it, runs `ExecMethod`
//! on the class's single instance and reads the output properties. The CIM types come from the
//! class at run time because they differ between firmware versions. The connection is
//! re-established once when the WMI service went away.

use crate::controller::{Backend, Error, Result};
use crate::protocol::{check, Arg, Method};
use std::cell::RefCell;
use std::mem::ManuallyDrop;
use std::rc::Rc;
use windows::core::{BSTR, HSTRING, PCWSTR};
use windows::Win32::System::Com::{
    CoCreateInstance, CoInitializeSecurity, CoSetProxyBlanket, CLSCTX_INPROC_SERVER, EOAC_NONE, RPC_C_AUTHN_LEVEL_CALL,
    RPC_C_AUTHN_LEVEL_DEFAULT, RPC_C_IMP_LEVEL_IMPERSONATE,
};
use windows::Win32::System::Ole::{
    SafeArrayAccessData, SafeArrayCreateVector, SafeArrayDestroy, SafeArrayGetDim, SafeArrayGetElemsize,
    SafeArrayGetLBound, SafeArrayGetUBound, SafeArrayUnaccessData,
};
use windows::Win32::System::Rpc::{RPC_C_AUTHN_WINNT, RPC_C_AUTHZ_NONE};
use windows::Win32::System::Variant::{
    VariantClear, VARENUM, VARIANT, VARIANT_0_0_0, VT_ARRAY, VT_BSTR, VT_I1, VT_I2, VT_I4, VT_I8, VT_INT, VT_TYPEMASK,
    VT_UI1, VT_UI2, VT_UI4, VT_UI8, VT_UINT, VT_VARIANT,
};
use windows::Win32::System::Wmi::{
    IEnumWbemClassObject, IWbemClassObject, IWbemLocator, IWbemServices, WbemLocator, WBEM_FLAG_FORWARD_ONLY,
    WBEM_FLAG_RETURN_IMMEDIATELY, WBEM_FLAG_RETURN_WBEM_COMPLETE, WBEM_GENERIC_FLAG_TYPE, WBEM_INFINITE,
};

/// A Windows/COM error becomes `Error::Wmi`, starting with the HRESULT in hex
/// (`is_disconnect` matches on that prefix).
impl From<windows::core::Error> for Error {
    fn from(e: windows::core::Error) -> Self {
        Error::Wmi(format!("{:#010x} {}", e.code().0.cast_unsigned(), e.message()))
    }
}

/// Owned VARIANT, cleared on drop.
struct Var(VARIANT);

impl Var {
    fn empty() -> Var {
        Var(VARIANT::default())
    }

    fn with(vt: VARENUM, fill: impl FnOnce(&mut VARIANT_0_0_0)) -> Var {
        let mut v = VARIANT::default();
        unsafe {
            let inner = &mut *v.Anonymous.Anonymous;
            inner.vt = vt;
            fill(&mut inner.Anonymous);
        }
        Var(v)
    }

    fn i4(n: i32) -> Var {
        Var::with(VT_I4, |u| u.lVal = n)
    }

    /// A uint32 argument, which WMI passes as `VT_I4` (same bits, read back as unsigned).
    fn u32_arg(n: u64) -> Result<Var> {
        let n = u32::try_from(n).map_err(|_| Error::Range("32-bit input"))?;
        Ok(Var::i4(n.cast_signed()))
    }

    /// WMI passes 64-bit integers as decimal strings.
    fn u64_str(n: u64) -> Var {
        Var::with(VT_BSTR, |u| u.bstrVal = ManuallyDrop::new(BSTR::from(n.to_string())))
    }

    /// A uint8[] argument (SAFEARRAY of `VT_UI1`).
    fn bytes(data: &[u8]) -> Result<Var> {
        Var::array(VT_UI1, data)
    }

    /// A one-dimensional SAFEARRAY of `vt` elements; `T` must have `vt`'s size.
    fn array<T: Copy>(vt: VARENUM, data: &[T]) -> Result<Var> {
        unsafe {
            let len = u32::try_from(data.len()).map_err(|_| Error::Range("array length"))?;
            let sa = SafeArrayCreateVector(vt, 0, len);
            if sa.is_null() {
                return Err(Error::Wmi("SafeArrayCreateVector failed".into()));
            }
            let mut p = std::ptr::null_mut();
            if let Err(e) = SafeArrayAccessData(sa, &raw mut p) {
                let _ = SafeArrayDestroy(sa);
                return Err(e.into());
            }
            std::ptr::copy_nonoverlapping(data.as_ptr(), p.cast::<T>(), data.len());
            let _ = SafeArrayUnaccessData(sa);
            Ok(Var::with(VARENUM(VT_ARRAY.0 | vt.0), |u| u.parray = sa))
        }
    }

    fn vt(&self) -> VARENUM {
        unsafe { self.0.Anonymous.Anonymous.vt }
    }

    /// Integer value of a uint32 (`VT_I4`) or uint64 (`VT_BSTR`) property; other integer types are
    /// accepted too.
    fn as_u64(&self) -> Option<u64> {
        variant_u64(&self.0)
    }

    /// Elements of an integer array property: uint8/16/32/64 (uint64 arrive as strings) or an
    /// array of VARIANTs.
    fn as_u64s(&self) -> Option<Vec<u64>> {
        unsafe {
            if self.vt().0 & VT_ARRAY.0 == 0 {
                return None;
            }
            let sa = self.0.Anonymous.Anonymous.Anonymous.parray;
            if sa.is_null() || SafeArrayGetDim(sa) != 1 {
                return None;
            }
            let lo = SafeArrayGetLBound(sa, 1).ok()?;
            let hi = SafeArrayGetUBound(sa, 1).ok()?;
            let len = usize::try_from(hi - lo + 1).unwrap_or(0);
            let mut p = std::ptr::null_mut();
            SafeArrayAccessData(sa, &raw mut p).ok()?;
            let out = match VARENUM(self.vt().0 & VT_TYPEMASK.0) {
                VT_UI1 | VT_I1 => {
                    Some(std::slice::from_raw_parts(p as *const u8, len).iter().map(|&v| u64::from(v)).collect())
                }
                VT_UI2 | VT_I2 => {
                    Some(std::slice::from_raw_parts(p as *const u16, len).iter().map(|&v| u64::from(v)).collect())
                }
                VT_UI4 | VT_I4 | VT_UINT | VT_INT => {
                    Some(std::slice::from_raw_parts(p as *const u32, len).iter().map(|&v| u64::from(v)).collect())
                }
                VT_UI8 | VT_I8 => Some(std::slice::from_raw_parts(p as *const u64, len).to_vec()),
                VT_BSTR => std::slice::from_raw_parts(p as *const BSTR, len)
                    .iter()
                    .map(|s| s.to_string().trim().parse().ok())
                    .collect(),
                VT_VARIANT => std::slice::from_raw_parts(p as *const VARIANT, len).iter().map(variant_u64).collect(),
                _ => None,
            };
            let _ = SafeArrayUnaccessData(sa);
            out
        }
    }

    /// Contents of a uint8[] property.
    fn as_bytes(&self) -> Option<Vec<u8>> {
        unsafe {
            if self.vt().0 & VT_ARRAY.0 == 0 {
                return None;
            }
            let sa = self.0.Anonymous.Anonymous.Anonymous.parray;
            if sa.is_null() || SafeArrayGetDim(sa) != 1 {
                return None;
            }
            let lo = SafeArrayGetLBound(sa, 1).ok()?;
            let hi = SafeArrayGetUBound(sa, 1).ok()?;
            let len = usize::try_from(hi - lo + 1).unwrap_or(0);
            let elem_size = SafeArrayGetElemsize(sa) as usize;
            let mut p = std::ptr::null_mut();
            SafeArrayAccessData(sa, &raw mut p).ok()?;
            // Element type without the VT_ARRAY flag.
            let elem_vt = self.vt().0 & VT_TYPEMASK.0;
            let out = match elem_size {
                1 => std::slice::from_raw_parts(p as *const u8, len).to_vec(),
                // Some providers hand back uint8[] as an array of VARIANTs.
                _ if elem_vt == VT_VARIANT.0 => std::slice::from_raw_parts(p as *const VARIANT, len)
                    .iter()
                    .map(|v| v.Anonymous.Anonymous.Anonymous.bVal)
                    .collect(),
                _ => {
                    let _ = SafeArrayUnaccessData(sa);
                    return None;
                }
            };
            let _ = SafeArrayUnaccessData(sa);
            Some(out)
        }
    }
}

impl Drop for Var {
    fn drop(&mut self) {
        unsafe {
            let _ = VariantClear(&raw mut self.0);
        }
    }
}

/// Integer value of a VARIANT holding an integer or a decimal string (how WMI passes uint64).
fn variant_u64(v: &VARIANT) -> Option<u64> {
    unsafe {
        let u = &v.Anonymous.Anonymous.Anonymous;
        match v.Anonymous.Anonymous.vt {
            VT_I4 | VT_INT => Some(u64::from(u.lVal.cast_unsigned())),
            VT_UI4 | VT_UINT => Some(u64::from(u.ulVal)),
            VT_I8 | VT_UI8 => Some(u.ullVal),
            VT_UI1 => Some(u64::from(u.bVal)),
            VT_I2 | VT_UI2 => Some(u64::from(u.uiVal)),
            VT_BSTR => u.bstrVal.to_string().trim().parse().ok(),
            _ => None,
        }
    }
}

/// `CIMTYPE` values (wbemcli.h) of the parameters the Acer classes declare.
const CIM_SINT16: i32 = 2;
const CIM_SINT32: i32 = 3;
const CIM_SINT8: i32 = 16;
const CIM_UINT8: i32 = 17;
const CIM_UINT16: i32 = 18;
const CIM_UINT32: i32 = 19;
const CIM_SINT64: i32 = 20;
const CIM_UINT64: i32 = 21;
const CIM_FLAG_ARRAY: i32 = 0x2000;

/// `arg` as the VARIANT WMI expects for a parameter of CIM type `cim` ("Mapping CIM types to
/// automation types"): uint8 is `VT_UI1`, uint16/uint32 `VT_I4`, uint64 a decimal string, and
/// uint8[] a `VT_UI1` SAFEARRAY. A value too wide for the parameter is refused, not truncated.
fn arg_var(cim: i32, arg: &Arg) -> Result<Var> {
    let base = cim & !CIM_FLAG_ARRAY;
    match (cim & CIM_FLAG_ARRAY != 0, arg) {
        (false, Arg::Int(n)) => match base {
            CIM_UINT8 | CIM_SINT8 => {
                let b = u8::try_from(*n).map_err(|_| Error::Range("8-bit input"))?;
                Ok(Var::with(VT_UI1, |u| u.bVal = b))
            }
            CIM_UINT16 | CIM_SINT16 => {
                let w = u16::try_from(*n).map_err(|_| Error::Range("16-bit input"))?;
                Var::u32_arg(u64::from(w))
            }
            CIM_UINT32 | CIM_SINT32 => Var::u32_arg(*n),
            CIM_UINT64 | CIM_SINT64 => Ok(Var::u64_str(*n)),
            _ => Err(Error::Wmi(format!("unsupported parameter type {cim}"))),
        },
        (true, Arg::Bytes(b)) if base == CIM_UINT8 || base == CIM_SINT8 => Var::bytes(b),
        // Reserved uint16[] / uint32[] inputs (BatteryControl): WMI passes those elements as VT_I4.
        (true, Arg::Bytes(b)) if matches!(base, CIM_UINT16 | CIM_SINT16 | CIM_UINT32 | CIM_SINT32) => {
            Var::array(VT_I4, &b.iter().map(|&v| i32::from(v)).collect::<Vec<_>>())
        }
        _ => Err(Error::Wmi(format!("argument does not match parameter type {cim:#x}"))),
    }
}

/// Process-wide COM security; call once after `CoInitializeEx`.
pub fn init_security() {
    unsafe {
        let _ = CoInitializeSecurity(
            None,
            -1,
            None,
            None,
            RPC_C_AUTHN_LEVEL_DEFAULT,
            RPC_C_IMP_LEVEL_IMPERSONATE,
            None,
            EOAC_NONE,
            None,
        );
    }
}

/// Connect to a WMI namespace as the current user, with call-level authentication and
/// impersonation on the proxy.
fn connect_ns(ns: &str) -> Result<IWbemServices> {
    unsafe {
        let loc: IWbemLocator = CoCreateInstance(&WbemLocator, None, CLSCTX_INPROC_SERVER)?;
        let svc =
            loc.ConnectServer(&BSTR::from(ns), &BSTR::new(), &BSTR::new(), &BSTR::new(), 0, &BSTR::new(), None)?;
        CoSetProxyBlanket(
            &svc,
            RPC_C_AUTHN_WINNT,
            RPC_C_AUTHZ_NONE,
            PCWSTR::null(),
            RPC_C_AUTHN_LEVEL_CALL,
            RPC_C_IMP_LEVEL_IMPERSONATE,
            None,
            EOAC_NONE,
        )?;
        Ok(svc)
    }
}

/// Read one property of a WMI object.
fn get_prop(obj: &IWbemClassObject, name: &str) -> Result<Var> {
    let mut v = Var::empty();
    let name = HSTRING::from(name);
    unsafe { obj.Get(&name, 0, &raw mut v.0, None, None) }?;
    Ok(v)
}

/// HRESULTs meaning the WMI service went away (restart, sleep): reconnect and retry once.
const DISCONNECTED: [&str; 5] = ["0x800706ba", "0x800706bf", "0x80010108", "0x80010114", "0x80041015"];

fn is_disconnect(e: &Error) -> bool {
    matches!(e, Error::Wmi(m) if DISCONNECTED.iter().any(|c| m.starts_with(c)))
}

/// One WMI class with its single instance (`AcerGamingFunction`, `APGeAction`).
struct Target {
    class: IWbemClassObject,
    path: BSTR,
}

impl Target {
    /// Locate the class's instance (its `__RELPATH` is what `ExecMethod` needs) and the class
    /// definition (which holds the method signatures).
    fn find(svc: &IWbemServices, class_name: &str) -> Result<Target> {
        unsafe {
            let en = svc.ExecQuery(
                &BSTR::from("WQL"),
                &BSTR::from(format!("SELECT * FROM {class_name}")),
                WBEM_FLAG_FORWARD_ONLY | WBEM_FLAG_RETURN_IMMEDIATELY,
                None,
            )?;
            let mut objs = [None];
            let mut got = 0u32;
            en.Next(WBEM_INFINITE, &mut objs, &raw mut got).ok()?;
            let (1, Some(inst)) = (got, objs[0].take()) else {
                return Err(Error::Wmi(format!(
                    "{class_name} not found (not an Acer gaming laptop, or not run as administrator)"
                )));
            };
            let path = get_prop(&inst, "__RELPATH")?;
            let path = match path.vt() {
                VT_BSTR => (*path.0.Anonymous.Anonymous.Anonymous.bstrVal).clone(),
                _ => return Err(Error::Wmi("instance has no path".into())),
            };
            let mut class = None;
            svc.GetObject(&BSTR::from(class_name), WBEM_FLAG_RETURN_WBEM_COMPLETE, None, Some(&raw mut class), None)?;
            let class = class.ok_or_else(|| Error::Wmi("class definition missing".into()))?;
            Ok(Target { class, path })
        }
    }
}

/// One live connection to `ROOT\WMI`.
struct Conn {
    svc: IWbemServices,
    /// `AcerGamingFunction`, located at connect time (its absence means "not supported").
    gaming: Target,
    /// Other classes (`APGeAction`, `BatteryControl`), each located on first use (absent on some
    /// models). Each outcome, failure included, is cached per class for the life of the connection.
    others: RefCell<Vec<(&'static str, Located)>>,
    /// Input-parameter signature of each method, fetched on first use.
    in_sigs: RefCell<[Option<IWbemClassObject>; Method::COUNT]>,
}

/// Outcome of locating a class's instance, cached per class.
type Located = std::result::Result<Rc<Target>, Error>;

/// The firmware over WMI. Single-threaded (COM objects of the creating apartment).
pub struct Wmi {
    conn: RefCell<Conn>,
}

impl Wmi {
    /// Connect and locate `AcerGamingFunction`; fails on machines without it or without
    /// administrator rights.
    ///
    /// # Errors
    /// `Error::Wmi` when COM, the `ROOT\WMI` namespace or the `AcerGamingFunction` class can't be
    /// reached.
    pub fn connect() -> Result<Wmi> {
        Ok(Wmi { conn: RefCell::new(Conn::connect()?) })
    }

    /// Run `f` on the connection; on a disconnect error, reconnect and retry once.
    fn with_conn<T>(&self, f: impl Fn(&Conn) -> Result<T>) -> Result<T> {
        let first = f(&self.conn.borrow());
        match first {
            Err(e) if is_disconnect(&e) => {
                let fresh = Conn::connect()?;
                *self.conn.borrow_mut() = fresh;
                f(&self.conn.borrow())
            }
            r => r,
        }
    }
}

impl Conn {
    fn connect() -> Result<Conn> {
        let svc = connect_ns("ROOT\\WMI")?;
        let gaming = Target::find(&svc, "AcerGamingFunction")?;
        Ok(Conn { svc, gaming, others: RefCell::new(Vec::new()), in_sigs: RefCell::new(Default::default()) })
    }

    /// The class/instance a method belongs to. No borrow is held across the WMI query.
    fn with_target<T>(&self, m: Method, f: impl FnOnce(&Target) -> Result<T>) -> Result<T> {
        let class = m.class();
        if class == "AcerGamingFunction" {
            return f(&self.gaming);
        }
        let cached = self.others.borrow().iter().find(|(c, _)| *c == class).map(|(_, r)| r.clone());
        let target = if let Some(r) = cached {
            r
        } else {
            let r = Target::find(&self.svc, class).map(Rc::new);
            self.others.borrow_mut().push((class, r.clone()));
            r
        }?;
        f(&target)
    }

    /// A fresh, empty input-parameter object for `m`; `None` when this firmware declares the method
    /// without inputs (`GetGamingKBBacklight` on the PH315-53).
    fn in_params(&self, m: Method) -> Result<Option<IWbemClassObject>> {
        let mut cache = self.in_sigs.borrow_mut();
        let slot = &mut cache[m.index()];
        if slot.is_none() {
            let mut sig = None;
            let name = HSTRING::from(m.name());
            self.with_target(m, |t| {
                unsafe { t.class.GetMethod(&name, 0, &raw mut sig, std::ptr::null_mut()) }.map_err(Error::from)
            })?;
            *slot = sig;
        }
        slot.as_ref().map(|sig| unsafe { sig.SpawnInstance(0) }.map_err(Error::from)).transpose()
    }

    /// Put `arg` into input parameter `name`, converted to the parameter's declared CIM type.
    fn put_arg(params: &IWbemClassObject, name: &str, arg: &Arg) -> Result<()> {
        let name = HSTRING::from(name);
        let mut current = Var::empty();
        let mut cim = 0i32;
        unsafe { params.Get(&name, 0, &raw mut current.0, Some(&raw mut cim), None) }?;
        let v = arg_var(cim, arg)?;
        unsafe { params.Put(&name, 0, &raw const v.0, 0) }?;
        Ok(())
    }

    /// Run `m` with its inputs `args` (in `Method::arg_names` order); returns the output object.
    fn exec_obj(&self, m: Method, args: &[Arg]) -> Result<IWbemClassObject> {
        let (in_names, _) = m.arg_names();
        if in_names.len() != args.len() {
            return Err(Error::Range("argument count"));
        }
        let params = self.in_params(m)?;
        if let Some(params) = &params {
            for (name, arg) in in_names.iter().zip(args) {
                Self::put_arg(params, name, arg)?;
            }
        }
        let mut out = None;
        let method = BSTR::from(m.name());
        self.with_target(m, |t| {
            let flags = WBEM_GENERIC_FLAG_TYPE(0);
            unsafe { self.svc.ExecMethod(&t.path, &method, flags, None, params.as_ref(), Some(&raw mut out), None) }
                .map_err(Error::from)
        })?;
        out.ok_or_else(|| Error::Wmi(format!("{} returned nothing", m.name())))
    }

    /// Call `m` with one input; returns its (first) output parameter.
    fn exec(&self, m: Method, input: &Arg) -> Result<Var> {
        let out = self.exec_obj(m, std::slice::from_ref(input))?;
        get_prop(&out, m.params().1)
    }

    /// Call a method that answers with a byte array. Later firmware puts its status into `gmReturn`
    /// and the array into `gmOutput`; a refused call still fills the array. Where the output is an
    /// integer, its status byte is checked and dropped, so the bytes sit at the same positions.
    fn exec_bytes(&self, m: Method, input: &Arg) -> Result<Vec<u8>> {
        let obj = self.exec_obj(m, std::slice::from_ref(input))?;
        if let Some(status) = get_prop(&obj, "gmReturn").ok().and_then(|v| v.as_u64()) {
            check(status).map_err(|e| Error::Hw(m, e))?;
        }
        let out = get_prop(&obj, m.params().1)?;
        if let Some(bytes) = out.as_bytes() {
            return Ok(bytes);
        }
        let word = out.as_u64().ok_or_else(|| unexpected_output(m, &out))?;
        check(word).map_err(|e| Error::Hw(m, e))?;
        Ok(word.to_le_bytes()[1..].to_vec())
    }

    /// Call `m` with several inputs; returns every output parameter as integers.
    fn exec_args(&self, m: Method, args: &[Arg]) -> Result<Vec<Vec<u64>>> {
        let out = self.exec_obj(m, args)?;
        m.arg_names()
            .1
            .iter()
            .map(|name| {
                let v = get_prop(&out, name)?;
                let values = if v.vt().0 & VT_ARRAY.0 != 0 { v.as_u64s() } else { v.as_u64().map(|n| vec![n]) };
                values.ok_or_else(|| unexpected_output(m, &v))
            })
            .collect()
    }

    /// `MSSMBios_RawSMBiosTables.SMBiosData`: every SMBIOS structure, back to back.
    fn smbios(&self) -> Result<Vec<u8>> {
        read_smbios(&self.svc)
    }
}

fn read_smbios(svc: &IWbemServices) -> Result<Vec<u8>> {
    unsafe {
        let en = svc.ExecQuery(
            &BSTR::from("WQL"),
            &BSTR::from("SELECT SMBiosData FROM MSSMBios_RawSMBiosTables"),
            WBEM_FLAG_FORWARD_ONLY | WBEM_FLAG_RETURN_IMMEDIATELY,
            None,
        )?;
        let mut objs = [None];
        let mut got = 0u32;
        en.Next(WBEM_INFINITE, &mut objs, &raw mut got).ok()?;
        let (1, Some(o)) = (got, objs[0].take()) else {
            return Err(Error::Wmi("no SMBIOS tables".into()));
        };
        get_prop(&o, "SMBiosData")?.as_bytes().ok_or_else(|| Error::Wmi("SMBiosData is not a byte array".into()))
    }
}

/// The raw SMBIOS tables, also on a laptop without the gaming interface.
///
/// # Errors
/// `Error::Wmi` when Windows doesn't give them.
pub fn smbios_tables() -> Result<Vec<u8>> {
    read_smbios(&connect_ns("ROOT\\WMI")?)
}

/// The definitions (MOF text) of the firmware's Acer classes: every method with its parameters.
/// Asks Windows only; no firmware method runs.
///
/// # Errors
/// `Error::Wmi` when Windows can't list its classes.
pub fn acer_classes() -> Result<Vec<String>> {
    let query = "SELECT * FROM meta_class WHERE __CLASS LIKE 'Acer%' OR __CLASS LIKE 'APGe%' \
                 OR __CLASS LIKE '%Gaming%' OR __CLASS LIKE 'BatteryControl%' OR __CLASS LIKE 'WMID%'";
    let mut out = Vec::new();
    unsafe {
        let en = connect_ns("ROOT\\WMI")?.ExecQuery(
            &BSTR::from("WQL"),
            &BSTR::from(query),
            WBEM_FLAG_FORWARD_ONLY | WBEM_FLAG_RETURN_IMMEDIATELY,
            None,
        )?;
        loop {
            let mut objs = [None];
            let mut got = 0u32;
            en.Next(WBEM_INFINITE, &mut objs, &raw mut got).ok()?;
            let (1, Some(class)) = (got, objs[0].take()) else { return Ok(out) };
            out.push(class.GetObjectText(0)?.to_string());
        }
    }
}

/// Error for an output parameter of an unexpected VARIANT type.
fn unexpected_output(m: Method, out: &Var) -> Error {
    Error::Wmi(format!("{}: unexpected output type {}", m.name(), out.vt().0))
}

impl Backend for Wmi {
    fn call(&self, m: Method, input: u64) -> Result<u64> {
        let r = self
            .with_conn(|c| c.exec(m, &Arg::Int(input)))
            .and_then(|out| out.as_u64().ok_or_else(|| unexpected_output(m, &out)));
        log_write(m, &format!("{input:#x}"), &r);
        r
    }

    fn call_bytes(&self, m: Method, input: &[u8]) -> Result<u64> {
        let r = self
            .with_conn(|c| c.exec(m, &Arg::Bytes(input.to_vec())))
            .and_then(|out| out.as_u64().ok_or_else(|| unexpected_output(m, &out)));
        log_write(m, &format!("{input:02X?}"), &r);
        r
    }

    fn get_bytes(&self, m: Method, input: u64) -> Result<Vec<u8>> {
        self.with_conn(|c| c.exec_bytes(m, &Arg::Int(input)))
    }

    fn call_args(&self, m: Method, args: &[Arg]) -> Result<Vec<Vec<u64>>> {
        let r = self.with_conn(|c| c.exec_args(m, args));
        if m.name().starts_with("Set") {
            crate::log::line(&format!("WMI {}.{}({args:?}) -> {r:?}", m.class(), m.name()));
        }
        r
    }

    fn smbios(&self) -> Result<Vec<u8>> {
        self.with_conn(Conn::smbios)
    }
}

/// Log a firmware write (a Set* method) and its raw answer; reads are not logged.
fn log_write(m: Method, input: &str, r: &Result<u64>) {
    if m.name().starts_with("Set") {
        let out = match r {
            Ok(v) => format!("{v:#x}"),
            Err(e) => format!("error {e}"),
        };
        crate::log::line(&format!("WMI {}.{}({input}) -> {out}", m.class(), m.name()));
    }
}

/// Blocking subscription to `APGeEvent` (hotkeys). Runs on its own MTA thread.
pub struct EventStream {
    en: IEnumWbemClassObject,
    /// Keeps the connection alive for as long as the enumerator is used.
    _svc: IWbemServices,
}

impl EventStream {
    /// Subscribe to `APGeEvent`.
    ///
    /// # Errors
    /// As `open_query`.
    pub fn open() -> Result<EventStream> {
        Self::open_query("SELECT * FROM APGeEvent")
    }

    /// Any event query in ROOT\WMI (used by the diagnostics tools).
    ///
    /// # Errors
    /// `Error::Wmi` when the namespace can't be reached or the query is rejected.
    pub fn open_query(query: &str) -> Result<EventStream> {
        let svc = connect_ns("ROOT\\WMI")?;
        let en = unsafe {
            svc.ExecNotificationQuery(
                &BSTR::from("WQL"),
                &BSTR::from(query),
                WBEM_FLAG_FORWARD_ONLY | WBEM_FLAG_RETURN_IMMEDIATELY,
                None,
            )
        }?;
        Ok(EventStream { en, _svc: svc })
    }

    /// Block until the next event object arrives.
    fn next_object(&self) -> Result<IWbemClassObject> {
        loop {
            let mut objs = [None];
            let mut got = 0u32;
            unsafe { self.en.Next(WBEM_INFINITE, &mut objs, &raw mut got) }.ok()?;
            if let (1, Some(o)) = (got, objs[0].take()) {
                return Ok(o);
            }
        }
    }

    /// Wait for the next event; returns its class name and, if present, a uint8[] property.
    ///
    /// # Errors
    /// `Error::Wmi` when the subscription fails, e.g. after the WMI service restarted.
    pub fn next_any(&self, bytes_prop: &str) -> Result<(String, Option<Vec<u8>>)> {
        let o = self.next_object()?;
        let class = get_prop(&o, "__CLASS")
            .ok()
            .filter(|v| v.vt() == VT_BSTR)
            .map(|v| unsafe { v.0.Anonymous.Anonymous.Anonymous.bstrVal.to_string() })
            .unwrap_or_default();
        let bytes = get_prop(&o, bytes_prop).ok().and_then(|v| v.as_bytes());
        Ok((class, bytes))
    }

    /// Wait for the next event and return its `EventDetail` bytes.
    ///
    /// # Errors
    /// `Error::Wmi` when the subscription fails or the event has no `EventDetail` bytes.
    pub fn next(&self) -> Result<Vec<u8>> {
        let o = self.next_object()?;
        get_prop(&o, "EventDetail")?.as_bytes().ok_or_else(|| Error::Wmi("EventDetail missing".into()))
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use windows::Win32::System::Com::{SAFEARRAY, SAFEARRAYBOUND};
    use windows::Win32::System::Ole::{SafeArrayCreate, SafeArrayPutElement};
    use windows::Win32::System::Variant::{VT_BOOL, VT_I1, VT_NULL, VT_R8};

    #[test]
    fn disconnect_codes() {
        assert!(is_disconnect(&Error::Wmi("0x800706ba The RPC server is unavailable.".into())));
        assert!(is_disconnect(&Error::Wmi("0x80041015 Transport failure".into())));
        assert!(!is_disconnect(&Error::Wmi("0x80041003 Access denied".into())));
        assert!(!is_disconnect(&Error::Range("x")));
    }

    #[test]
    fn variant_conversions() {
        assert_eq!(Var::u64_str(0xC7AE_0000).as_u64(), Some(0xC7AE_0000));
        assert_eq!(Var::u64_str(u64::MAX).as_u64(), Some(u64::MAX));
        assert_eq!(Var::i4(-1).as_u64(), Some(0xFFFF_FFFF));
        assert_eq!(Var::empty().as_u64(), None);
        let b = Var::bytes(&[1, 2, 3, 250]).unwrap();
        assert_eq!(b.as_bytes(), Some(vec![1, 2, 3, 250]));
        assert_eq!(b.as_u64(), None);
        assert_eq!(Var::bytes(&[]).unwrap().as_bytes(), Some(vec![]));
        assert_eq!(Var::i4(5).as_bytes(), None);
    }

    fn com_error(code: u32) -> Error {
        Error::from(windows::core::Error::from_hresult(windows::core::HRESULT(code.cast_signed())))
    }

    /// A VARIANT holding the SAFEARRAY `sa` as `VT_ARRAY | elem`.
    fn array(elem: VARENUM, sa: *mut SAFEARRAY) -> Var {
        assert!(!sa.is_null());
        Var::with(VARENUM(VT_ARRAY.0 | elem.0), |u| u.parray = sa)
    }

    #[test]
    fn com_error_starts_with_lowercase_padded_hresult() {
        let Error::Wmi(m) = com_error(0x8007_06BA) else { panic!("not a WMI error") };
        assert!(m.starts_with("0x800706ba "), "{m}");
        let Error::Wmi(m) = com_error(0x8004_1003) else { panic!("not a WMI error") };
        assert!(m.starts_with("0x80041003 "), "{m}");
        let Error::Wmi(m) = com_error(1) else { panic!("not a WMI error") };
        assert!(m.starts_with("0x00000001 "), "{m}");
    }

    #[test]
    fn every_disconnect_hresult_is_detected_after_conversion() {
        for code in [0x8007_06BA, 0x8007_06BF, 0x8001_0108, 0x8001_0114, 0x8004_1015] {
            assert!(is_disconnect(&com_error(code)), "{code:#x}");
        }
        for code in [0x8007_0005, 0x8004_1003, 0x8004_1002, 0x8001_0001, 0x8007_06BB] {
            assert!(!is_disconnect(&com_error(code)), "{code:#x}");
        }
    }

    #[test]
    fn disconnect_needs_the_code_as_prefix_of_a_wmi_error() {
        assert!(is_disconnect(&Error::Wmi("0x80010108".into())));
        assert!(!is_disconnect(&Error::Wmi(String::new())));
        assert!(!is_disconnect(&Error::Wmi("0x800706b".into())));
        assert!(!is_disconnect(&Error::Wmi("call failed: 0x800706ba".into())));
        assert!(!is_disconnect(&Error::Wmi(" 0x800706ba".into())));
        assert!(!is_disconnect(&Error::Os("0x800706ba".into())));
        assert!(!is_disconnect(&Error::NotPresent("0x800706ba")));
        assert!(!is_disconnect(&Error::NeedsAc));
    }

    #[test]
    fn every_integer_variant_type_reads_as_u64() {
        assert_eq!(Var::with(VT_INT, |u| u.lVal = -2).as_u64(), Some(0xFFFF_FFFE));
        assert_eq!(Var::with(VT_UI4, |u| u.ulVal = u32::MAX).as_u64(), Some(u64::from(u32::MAX)));
        assert_eq!(Var::with(VT_UINT, |u| u.ulVal = 7).as_u64(), Some(7));
        assert_eq!(Var::with(VT_I8, |u| u.llVal = -1).as_u64(), Some(u64::MAX));
        assert_eq!(Var::with(VT_UI8, |u| u.ullVal = 0x0001_0000_0000_0100).as_u64(), Some(0x0001_0000_0000_0100));
        assert_eq!(Var::with(VT_UI1, |u| u.bVal = 0xFF).as_u64(), Some(0xFF));
        assert_eq!(Var::with(VT_I2, |u| u.iVal = -1).as_u64(), Some(0xFFFF));
        assert_eq!(Var::with(VT_UI2, |u| u.uiVal = 0x4D00).as_u64(), Some(0x4D00));
        assert_eq!(Var::i4(i32::MIN).as_u64(), Some(0x8000_0000));
        assert_eq!(Var::i4(0).as_u64(), Some(0));
    }

    #[test]
    fn non_integer_variants_read_as_none() {
        assert_eq!(Var::with(VT_NULL, |_| {}).as_u64(), None);
        assert_eq!(Var::with(VT_BOOL, |u| u.boolVal = windows::Win32::Foundation::VARIANT_BOOL(-1)).as_u64(), None);
        assert_eq!(Var::with(VT_R8, |u| u.dblVal = 42.0).as_u64(), None);
        assert_eq!(Var::with(VT_I1, |u| u.cVal = 1).as_u64(), None);
        assert_eq!(Var::with(VT_NULL, |_| {}).as_bytes(), None);
    }

    #[test]
    fn bstr_parses_trimmed_unsigned_decimal_only() {
        let bstr = |s: &str| {
            let s = BSTR::from(s);
            Var::with(VT_BSTR, |u| u.bstrVal = ManuallyDrop::new(s))
        };
        assert_eq!(bstr(" 42\r\n").as_u64(), Some(42));
        assert_eq!(bstr("18446744073709551615").as_u64(), Some(u64::MAX));
        assert_eq!(bstr("18446744073709551616").as_u64(), None);
        assert_eq!(bstr("-1").as_u64(), None);
        assert_eq!(bstr("0x10").as_u64(), None);
        assert_eq!(bstr("").as_u64(), None);
        assert_eq!(bstr("12abc").as_u64(), None);
        assert_eq!(bstr("42").as_bytes(), None);
        assert_eq!(Var::u64_str(0).as_u64(), Some(0));
        assert_eq!(Var::u64_str(0).vt(), VT_BSTR);
    }

    #[test]
    fn u32_argument_is_i4_and_rejects_wider_values() {
        let v = Var::u32_arg(u64::from(u32::MAX)).unwrap();
        assert_eq!(v.vt(), VT_I4);
        assert_eq!(v.as_u64(), Some(u64::from(u32::MAX)));
        assert_eq!(Var::u32_arg(0).unwrap().as_u64(), Some(0));
        assert_eq!(Var::u32_arg(1 << 32).err(), Some(Error::Range("32-bit input")));
        assert_eq!(Var::u32_arg(u64::MAX).err(), Some(Error::Range("32-bit input")));
    }

    #[test]
    fn reserved_uint32_arrays_go_as_i4_elements() {
        let v = arg_var(CIM_FLAG_ARRAY | CIM_UINT32, &Arg::Bytes(vec![0, 7, 0])).unwrap();
        assert_eq!(v.vt(), VARENUM(VT_ARRAY.0 | VT_I4.0));
        assert_eq!(v.as_u64s(), Some(vec![0, 7, 0]));
        assert!(arg_var(CIM_FLAG_ARRAY | CIM_UINT64, &Arg::Bytes(vec![0])).is_err());
    }

    #[test]
    fn large_byte_array_round_trips() {
        let data: Vec<u8> = (0..70_000u32).map(|i| (i % 251) as u8).collect();
        let v = Var::bytes(&data).unwrap();
        assert_eq!(v.vt(), VARENUM(VT_ARRAY.0 | VT_UI1.0));
        assert_eq!(v.as_bytes(), Some(data));
        let empty = Var::bytes(&[]).unwrap();
        assert_eq!(empty.vt(), VARENUM(VT_ARRAY.0 | VT_UI1.0));
        assert_eq!(empty.as_u64(), None);
    }

    #[test]
    fn byte_array_with_nonzero_lower_bound() {
        let v = unsafe {
            let sa = SafeArrayCreateVector(VT_UI1, 5, 3);
            for (idx, b) in (5i32..).zip(&[7u8, 8, 9]) {
                SafeArrayPutElement(sa, &raw const idx, std::ptr::from_ref(b).cast()).unwrap();
            }
            array(VT_UI1, sa)
        };
        assert_eq!(v.as_bytes(), Some(vec![7, 8, 9]));
    }

    #[test]
    fn array_of_variants_reads_as_bytes() {
        let v = unsafe {
            let sa = SafeArrayCreateVector(VT_VARIANT, 0, 3);
            for (idx, b) in (0i32..).zip([0u8, 0x80, 0xFF]) {
                let elem = Var::with(VT_UI1, |u| u.bVal = b);
                SafeArrayPutElement(sa, &raw const idx, (&raw const elem.0).cast()).unwrap();
            }
            array(VT_VARIANT, sa)
        };
        assert_eq!(v.as_bytes(), Some(vec![0, 0x80, 0xFF]));
        let empty = unsafe { array(VT_VARIANT, SafeArrayCreateVector(VT_VARIANT, 0, 0)) };
        assert_eq!(empty.as_bytes(), Some(vec![]));
    }

    #[test]
    fn other_arrays_are_not_bytes() {
        let ints = unsafe { array(VT_I4, SafeArrayCreateVector(VT_I4, 0, 2)) };
        assert_eq!(ints.as_bytes(), None);
        let bounds = [SAFEARRAYBOUND { cElements: 2, lLbound: 0 }; 2];
        let matrix = unsafe { array(VT_UI1, SafeArrayCreate(VT_UI1, 2, bounds.as_ptr())) };
        assert_eq!(matrix.as_bytes(), None);
        let null = Var::with(VARENUM(VT_ARRAY.0 | VT_UI1.0), |u| u.parray = std::ptr::null_mut());
        assert_eq!(null.as_bytes(), None);
    }

    #[test]
    fn arguments_follow_the_declared_cim_type() {
        // uint8 -> VT_UI1, uint16/uint32 -> VT_I4, uint64 -> decimal string, uint8[] -> UI1 array.
        let v = arg_var(CIM_UINT8, &Arg::Int(0xFF)).unwrap();
        assert_eq!((v.vt(), v.as_u64()), (VT_UI1, Some(0xFF)));
        assert_eq!(arg_var(CIM_UINT8, &Arg::Int(0x100)).err(), Some(Error::Range("8-bit input")));
        let v = arg_var(CIM_UINT16, &Arg::Int(0xFFFF)).unwrap();
        assert_eq!((v.vt(), v.as_u64()), (VT_I4, Some(0xFFFF)));
        assert_eq!(arg_var(CIM_UINT16, &Arg::Int(0x1_0000)).err(), Some(Error::Range("16-bit input")));
        let v = arg_var(CIM_UINT32, &Arg::Int(u64::from(u32::MAX))).unwrap();
        assert_eq!((v.vt(), v.as_u64()), (VT_I4, Some(u64::from(u32::MAX))));
        assert_eq!(arg_var(CIM_UINT32, &Arg::Int(1 << 32)).err(), Some(Error::Range("32-bit input")));
        let v = arg_var(CIM_UINT64, &Arg::Int(u64::MAX)).unwrap();
        assert_eq!((v.vt(), v.as_u64()), (VT_BSTR, Some(u64::MAX)));
        let v = arg_var(CIM_UINT8 | CIM_FLAG_ARRAY, &Arg::Bytes(vec![0, 0])).unwrap();
        assert_eq!(v.as_bytes(), Some(vec![0, 0]));
        // Mismatches are refused, never guessed.
        assert!(arg_var(CIM_UINT8 | CIM_FLAG_ARRAY, &Arg::Int(1)).is_err());
        assert!(arg_var(CIM_UINT32, &Arg::Bytes(vec![1])).is_err());
        assert!(arg_var(CIM_UINT64 | CIM_FLAG_ARRAY, &Arg::Bytes(vec![1])).is_err());
        assert!(arg_var(8 /* CIM_STRING */, &Arg::Int(1)).is_err());
    }

    #[test]
    fn integer_arrays_read_as_u64s() {
        let bytes = Var::bytes(&[1, 2, 0xFF]).unwrap();
        assert_eq!(bytes.as_u64s(), Some(vec![1, 2, 0xFF]));
        let words = unsafe {
            let sa = SafeArrayCreateVector(VT_I4, 0, 2);
            for (idx, v) in (0i32..).zip([7i32, -1]) {
                SafeArrayPutElement(sa, &raw const idx, std::ptr::from_ref(&v).cast()).unwrap();
            }
            array(VT_I4, sa)
        };
        assert_eq!(words.as_u64s(), Some(vec![7, 0xFFFF_FFFF]));
        let variants = unsafe {
            let sa = SafeArrayCreateVector(VT_VARIANT, 0, 2);
            for (idx, b) in (0i32..).zip([3u8, 4]) {
                let elem = Var::with(VT_UI1, |u| u.bVal = b);
                SafeArrayPutElement(sa, &raw const idx, (&raw const elem.0).cast()).unwrap();
            }
            array(VT_VARIANT, sa)
        };
        assert_eq!(variants.as_u64s(), Some(vec![3, 4]));
        assert_eq!(Var::i4(5).as_u64s(), None);
        assert_eq!(Var::bytes(&[]).unwrap().as_u64s(), Some(vec![]));
    }

    #[test]
    fn unexpected_output_names_method_and_variant_type() {
        let e = unexpected_output(Method::GetGamingSysInfo, &Var::empty());
        assert_eq!(e, Error::Wmi("GetGamingSysInfo: unexpected output type 0".into()));
        let e = unexpected_output(Method::ApgeGetFunction, &Var::u64_str(1));
        assert_eq!(e, Error::Wmi("GetFunction: unexpected output type 8".into()));
        assert!(!is_disconnect(&e));
    }
}
