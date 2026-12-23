//! `INetworkCostManager`, called through its vtable: `windows-sys` has the COM entry points but
//! not this interface.

use std::ffi::c_void;
use std::marker::PhantomData;
use std::ptr::{NonNull, null, null_mut};
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, Ordering};

use tokio::sync::oneshot;
use windows_sys::Win32::System::Com::{
    CLSCTX_ALL, COINIT_MULTITHREADED, CoCreateInstance, CoInitializeEx, CoUninitialize,
};
use windows_sys::core::{GUID, HRESULT};

use super::{ConnectionCost, MeteredError};

/// `CLSID_NetworkListManager` (`netlistmgr.h`).
static NETWORK_LIST_MANAGER: GUID = GUID::from_u128(0xDCB0_0C01_570F_4A9B_8D69_199F_DBA5_723B);
/// `IID_INetworkCostManager` (`netlistmgr.h`).
static NETWORK_COST_MANAGER: GUID = GUID::from_u128(0xDCB0_0008_570F_4A9B_8D69_199F_DBA5_723B);

// NLM_CONNECTION_COST (`netlistmgr.h`).
const COST_UNRESTRICTED: u32 = 0x1;
const COST_FIXED: u32 = 0x2;
const COST_VARIABLE: u32 = 0x4;
const COST_OVER_DATA_LIMIT: u32 = 0x1_0000;
const COST_ROAMING: u32 = 0x4_0000;

/// `INetworkCostManagerVtbl`: the three `IUnknown` entries, then its own three, in the order of
/// `netlistmgr.h`. Entries that are never called are kept as plain pointers for the layout.
#[repr(C)]
struct CostManagerVtbl {
    query_interface: *const c_void,
    add_ref: *const c_void,
    release: unsafe extern "system" fn(this: *mut c_void) -> u32,
    get_cost: unsafe extern "system" fn(
        this: *mut c_void,
        cost: *mut u32,
        destination: *const c_void,
    ) -> HRESULT,
    get_data_plan_status: *const c_void,
    set_destination_addresses: *const c_void,
}

/// The start of every COM object.
#[repr(C)]
struct CostManagerObject {
    vtbl: *const CostManagerVtbl,
}

/// COM on this thread, until dropped.
struct Apartment {
    /// `CoUninitialize` must run on the thread that initialized, so this must not be sent.
    _thread: PhantomData<*const ()>,
}

impl Apartment {
    fn enter() -> Result<Self, MeteredError> {
        // SAFETY: the reserved argument is null as documented; the flag is a valid COINIT value.
        let hr = unsafe { CoInitializeEx(null(), COINIT_MULTITHREADED.cast_unsigned()) };
        if hr < 0 {
            // Nothing was initialized, so nothing may be uninitialized.
            return Err(failed("CoInitializeEx", hr));
        }
        Ok(Self {
            _thread: PhantomData,
        })
    }
}

impl Drop for Apartment {
    fn drop(&mut self) {
        // SAFETY: balances the successful `CoInitializeEx` (`S_OK` or `S_FALSE`) of `enter`; the
        // type is not `Send`, so this is the same thread.
        unsafe { CoUninitialize() }
    }
}

/// An owned reference to the cost manager. The borrow keeps COM initialized while it exists.
struct CostManager<'a> {
    object: NonNull<CostManagerObject>,
    _apartment: PhantomData<&'a Apartment>,
}

impl<'a> CostManager<'a> {
    fn create(_apartment: &'a Apartment) -> Result<Self, MeteredError> {
        let mut object: *mut c_void = null_mut();
        // SAFETY: both GUIDs are statics that outlive the call, aggregation is not used, and
        // `object` is a valid place for one pointer. COM is initialized: `_apartment` proves it.
        let hr = unsafe {
            CoCreateInstance(
                &raw const NETWORK_LIST_MANAGER,
                null_mut(),
                CLSCTX_ALL,
                &raw const NETWORK_COST_MANAGER,
                &raw mut object,
            )
        };
        if hr < 0 {
            return Err(failed("CoCreateInstance", hr));
        }
        let object = NonNull::new(object.cast()).ok_or(MeteredError::Undefined)?;
        Ok(Self {
            object,
            _apartment: PhantomData,
        })
    }

    fn vtbl(&self) -> &CostManagerVtbl {
        // SAFETY: `object` came from `CoCreateInstance` for IID_INetworkCostManager and this value
        // owns a reference to it, so it is live and starts with a pointer to that interface's
        // vtable, which COM keeps valid and unchanged for as long as the object lives.
        unsafe { &*(*self.object.as_ptr()).vtbl }
    }

    fn cost(&self) -> Result<u32, MeteredError> {
        let mut cost = 0u32;
        // SAFETY: `get_cost` is the fourth entry of the vtable read above and has this signature in
        // `netlistmgr.h`; `this` is the object it belongs to; `cost` is a valid place for one
        // DWORD; a null destination asks for the machine-wide cost.
        let hr =
            unsafe { (self.vtbl().get_cost)(self.object.as_ptr().cast(), &raw mut cost, null()) };
        if hr < 0 {
            return Err(failed("INetworkCostManager::GetCost", hr));
        }
        Ok(cost)
    }
}

impl Drop for CostManager<'_> {
    fn drop(&mut self) {
        // SAFETY: gives back the one reference this value owns; it is not used afterwards, and
        // COM is still initialized because the apartment is borrowed until now.
        unsafe { (self.vtbl().release)(self.object.as_ptr().cast()) };
    }
}

fn failed(call: &str, hr: HRESULT) -> MeteredError {
    MeteredError::Unavailable(format!("{call} returned {:#010x}", hr.cast_unsigned()))
}

fn classify(cost: u32) -> Result<ConnectionCost, MeteredError> {
    const METERED: u32 = COST_FIXED | COST_VARIABLE | COST_OVER_DATA_LIMIT | COST_ROAMING;
    if cost & METERED != 0 {
        Ok(ConnectionCost::Metered)
    } else if cost & COST_UNRESTRICTED != 0 {
        Ok(ConnectionCost::Unmetered)
    } else {
        Err(MeteredError::Undefined)
    }
}

fn ask() -> Result<ConnectionCost, MeteredError> {
    let apartment = Apartment::enter()?;
    let cost = CostManager::create(&apartment)?.cost()?;
    classify(cost)
}

/// COM may block, so each question gets a thread of its own; there is never more than one.
#[derive(Debug, Default)]
pub(super) struct Monitor {
    asking: Arc<AtomicBool>,
}

impl Monitor {
    pub(super) async fn query(&self) -> Result<ConnectionCost, MeteredError> {
        if self.asking.swap(true, Ordering::AcqRel) {
            // The last question still hangs in the system; asking again would only add a thread.
            return Err(MeteredError::Timeout);
        }
        let (sender, answer) = oneshot::channel();
        let asking = Arc::clone(&self.asking);
        let thread = std::thread::Builder::new()
            .name("metered-query".to_owned())
            .spawn(move || {
                let result = ask();
                asking.store(false, Ordering::Release);
                let _ = sender.send(result);
            });
        if let Err(error) = thread {
            self.asking.store(false, Ordering::Release);
            return Err(MeteredError::Unavailable(error.to_string()));
        }
        answer.await.unwrap_or(Err(MeteredError::Undefined))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn costs_are_classified_as_documented() {
        for metered in [
            COST_FIXED,
            COST_VARIABLE,
            COST_ROAMING | COST_UNRESTRICTED,
            COST_OVER_DATA_LIMIT | COST_UNRESTRICTED,
            COST_FIXED | 0x8_0000,
        ] {
            assert_eq!(
                classify(metered),
                Ok(ConnectionCost::Metered),
                "{metered:#x}"
            );
        }
        assert_eq!(classify(COST_UNRESTRICTED), Ok(ConnectionCost::Unmetered));
        // Congestion alone is not a cost.
        assert_eq!(
            classify(COST_UNRESTRICTED | 0x2_0000),
            Ok(ConnectionCost::Unmetered)
        );
        for undefined in [0, 0x2_0000, 0x8000_0000] {
            assert_eq!(classify(undefined), Err(MeteredError::Undefined));
        }
    }

    #[test]
    fn the_vtable_has_six_entries() {
        assert_eq!(size_of::<CostManagerVtbl>(), 6 * size_of::<*const c_void>());
        assert_eq!(
            std::mem::offset_of!(CostManagerVtbl, get_cost),
            3 * size_of::<*const c_void>()
        );
    }

    #[tokio::test]
    async fn a_hanging_question_is_not_asked_twice() {
        let monitor = Monitor::default();
        monitor.asking.store(true, Ordering::Release);
        assert_eq!(monitor.query().await, Err(MeteredError::Timeout));
        monitor.asking.store(false, Ordering::Release);
        assert_ne!(monitor.query().await, Err(MeteredError::Timeout));
    }
}
