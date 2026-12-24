//! A click on hypersnip's Windows notification, also once it sits in the notification centre. The popup's click opened the snip
//! through the `hypersnip:` address, but a click in the notification centre did nothing (Discord, 2026-12-20): Windows activates an
//! unpackaged program's notification from there only through the COM activator its AppUserModelID names (`CustomActivator`, the
//! way the Windows App SDK registers unpackaged apps). So the ID names [`CLSID`], whose `LocalServer32` is this program with
//! [`ARG`]; Windows starts it, and [`receive`] hands it the toast's `launch` text (`hypersnip:snip/<id>`), which then goes the way
//! of `--open`.

use std::sync::mpsc;
use std::time::Duration;

use windows::Win32::Foundation::CLASS_E_NOAGGREGATION;
use windows::Win32::System::Com::{
    CLSCTX_LOCAL_SERVER, COINIT_MULTITHREADED, CoInitializeEx, CoRegisterClassObject, CoRevokeClassObject, IClassFactory, IClassFactory_Impl,
    REGCLS_SINGLEUSE,
};
use windows::Win32::UI::Notifications::{INotificationActivationCallback, INotificationActivationCallback_Impl, NOTIFICATION_USER_INPUT_DATA};
use windows::core::{BOOL, GUID, IUnknown, Interface, PCWSTR, Ref, implement};

/// hypersnip's notification activator.
pub const CLSID: GUID = GUID::from_u128(0xd69668b0_b015_4375_87af_a75f08d825e3);

/// What `LocalServer32` starts this program with (COM adds `-Embedding` after it).
pub const ARG: &str = "--toast-activated";

/// `{D69668B0-...}`, as the registry writes a CLSID.
pub fn clsid_text() -> String {
    format!("{{{CLSID:?}}}")
}

#[implement(INotificationActivationCallback)]
struct Callback(mpsc::Sender<String>);

impl INotificationActivationCallback_Impl for Callback_Impl {
    fn Activate(&self, _aumid: &PCWSTR, args: &PCWSTR, _data: *const NOTIFICATION_USER_INPUT_DATA, _count: u32) -> windows::core::Result<()> {
        // SAFETY: Windows passes a valid string (or null, read as empty) for the length of the call.
        let text = if args.is_null() { String::new() } else { unsafe { args.to_string() }.unwrap_or_default() };
        let _ = self.0.send(text);
        Ok(())
    }
}

#[implement(IClassFactory)]
struct Factory(mpsc::Sender<String>);

impl IClassFactory_Impl for Factory_Impl {
    fn CreateInstance(&self, outer: Ref<IUnknown>, riid: *const GUID, object: *mut *mut core::ffi::c_void) -> windows::core::Result<()> {
        if outer.is_some() {
            return Err(CLASS_E_NOAGGREGATION.into());
        }
        let callback: INotificationActivationCallback = Callback(self.0.clone()).into();
        // SAFETY: COM's own contract for a class factory: `object` receives the interface `riid` names.
        unsafe { callback.query(riid, object).ok() }
    }

    fn LockServer(&self, _lock: BOOL) -> windows::core::Result<()> {
        Ok(())
    }
}

/// Started by Windows for a click: offers the activator and waits for its call. The notification's `launch` text, or `None` when
/// no call came within `wait` (or COM could not be set up). On a thread of its own: the multithreaded apartment it joins would keep
/// the main thread from the single-threaded one the toolkit's OLE needs ("cannot change thread mode after it is set").
pub fn receive(wait: Duration) -> Option<String> {
    std::thread::Builder::new().name("hypersnip-activator".into()).spawn(move || offer(wait)).ok()?.join().ok().flatten()
}

fn offer(wait: Duration) -> Option<String> {
    // SAFETY: this thread joins the multithreaded apartment and ends after the call; nothing here needs a message loop.
    unsafe { CoInitializeEx(None, COINIT_MULTITHREADED) }.ok().ok()?;
    let (tx, rx) = mpsc::channel();
    let factory: IClassFactory = Factory(tx).into();
    // SAFETY: the factory lives until the class is revoked below.
    let cookie = match unsafe { CoRegisterClassObject(&CLSID, &factory, CLSCTX_LOCAL_SERVER, REGCLS_SINGLEUSE) } {
        Ok(c) => c,
        Err(e) => {
            log::warn!("notification click: the activator could not be offered: {e}");
            return None;
        }
    };
    let got = rx.recv_timeout(wait).ok();
    unsafe {
        let _ = CoRevokeClassObject(cookie);
    }
    got
}

#[cfg(test)]
mod tests {
    #[test]
    fn the_clsid_is_written_as_the_registry_writes_one() {
        assert_eq!(super::clsid_text(), "{D69668B0-B015-4375-87AF-A75F08D825E3}");
    }
}
