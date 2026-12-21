use crate::model::Model;
use crate::session::Session;
use crate::store::{Shared, Store};
use aqua_core::TextPurpose;
use aqua_protocol::{ImeBackend, ImeCommand, ImeDocument, ImeEvent, ImeTraits};
use raw_window_handle::{HasWindowHandle, RawWindowHandle};
use std::cell::Cell;
use std::rc::Rc;
use windows::core::{Error, Interface, BOOL, HRESULT};
use windows::Win32::Foundation::{E_NOINTERFACE, E_NOTIMPL, E_POINTER, HWND, RPC_E_CHANGED_MODE};
use windows::Win32::System::Com::{
    CoCreateInstance, CoInitializeEx, CLSCTX_INPROC_SERVER, COINIT_APARTMENTTHREADED,
};
use windows::Win32::UI::TextServices::{
    CLSID_TF_ThreadMgr, ITextStoreACP, ITfCompartmentMgr, ITfContext,
    ITfContextOwnerCompositionServices, ITfDocumentMgr, ITfFnReconversion, ITfThreadMgr,
    GUID_COMPARTMENT_KEYBOARD_DISABLED, GUID_SYSTEM_FUNCTIONPROVIDER, TF_DEFAULT_SELECTION,
    TF_ES_READWRITE, TF_ES_SYNC, TF_E_NOCONVERSION, TF_E_NOINTERFACE, TF_E_NOPROVIDER,
    TF_E_NOSELECTION, TF_E_NOSERVICE, TF_SELECTION,
};

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum TsfError {
    NoWindowHandle,
    ComApartment,
    Win32(&'static str, i32),
    NotReconvertible,
}

impl std::fmt::Display for TsfError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            TsfError::NoWindowHandle => write!(f, "window has no Win32 handle"),
            TsfError::ComApartment => write!(f, "thread is not a single-threaded COM apartment"),
            TsfError::Win32(call, code) => write!(f, "{call} failed with {code:#x}"),
            TsfError::NotReconvertible => write!(f, "selection cannot be reconverted"),
        }
    }
}

impl std::error::Error for TsfError {}

fn win32(call: &'static str) -> impl Fn(Error) -> TsfError {
    move |error| TsfError::Win32(call, error.code().0)
}

fn reconversion_failure(call: &'static str, code: HRESULT) -> TsfError {
    match code {
        E_NOTIMPL | E_NOINTERFACE | TF_E_NOCONVERSION | TF_E_NOINTERFACE | TF_E_NOPROVIDER
        | TF_E_NOSERVICE | TF_E_NOSELECTION => TsfError::NotReconvertible,
        _ => TsfError::Win32(call, code.0),
    }
}

struct Active {
    thread_mgr: ITfThreadMgr,
    client_id: u32,
    document_mgr: ITfDocumentMgr,
    idle_mgr: ITfDocumentMgr,
    context: ITfContext,
    attributes: crate::attribute::Subscription,
    shared: Rc<Shared>,
    enabled: bool,
    _store: ITextStoreACP,
}

pub struct TsfIme {
    hwnd: HWND,
    active: Option<Active>,
}

impl TsfIme {
    pub fn new(window: &impl HasWindowHandle) -> Result<Self, TsfError> {
        let handle = window
            .window_handle()
            .map_err(|_| TsfError::NoWindowHandle)?;
        match handle.as_raw() {
            RawWindowHandle::Win32(handle) => Ok(Self::from_hwnd(handle.hwnd.get())),
            _ => Err(TsfError::NoWindowHandle),
        }
    }

    pub fn from_hwnd(hwnd: isize) -> Self {
        Self {
            hwnd: HWND(hwnd as *mut _),
            active: None,
        }
    }

    fn activate(&mut self, document: &ImeDocument) -> Result<&mut Active, TsfError> {
        if self.active.is_none() {
            self.active = Some(build(self.hwnd, document)?);
        }
        Ok(self.active.as_mut().expect("activated above"))
    }
}

fn build(hwnd: HWND, document: &ImeDocument) -> Result<Active, TsfError> {
    let init = unsafe { CoInitializeEx(None, COINIT_APARTMENTTHREADED) };
    if init == RPC_E_CHANGED_MODE {
        return Err(TsfError::ComApartment);
    }
    if init.is_err() {
        return Err(TsfError::Win32("CoInitializeEx", init.0));
    }
    let thread_mgr: ITfThreadMgr =
        unsafe { CoCreateInstance(&CLSID_TF_ThreadMgr, None, CLSCTX_INPROC_SERVER) }
            .map_err(win32("CoCreateInstance(ThreadMgr)"))?;
    let client_id = unsafe { thread_mgr.Activate() }.map_err(win32("ITfThreadMgr::Activate"))?;
    let document_mgr =
        unsafe { thread_mgr.CreateDocumentMgr() }.map_err(win32("CreateDocumentMgr"))?;
    let idle_mgr = unsafe { thread_mgr.CreateDocumentMgr() }.map_err(win32("CreateDocumentMgr"))?;
    let shared = Shared::new(Model::new(document), hwnd);
    let store: ITextStoreACP = Store {
        shared: shared.clone(),
    }
    .into();
    let unknown: windows::core::IUnknown = store.cast().map_err(win32("store->IUnknown"))?;
    let mut context = None;
    let mut edit_cookie = 0u32;
    unsafe { document_mgr.CreateContext(client_id, 0, &unknown, &mut context, &mut edit_cookie) }
        .map_err(win32("CreateContext"))?;
    let context = context.ok_or(TsfError::Win32("CreateContext", E_POINTER.0))?;
    unsafe { document_mgr.Push(&context) }.map_err(win32("Push"))?;
    let attributes = crate::attribute::watch(&context, shared.clone())
        .map_err(win32("AdviseSink(ITfTextEditSink)"))?;
    Ok(Active {
        thread_mgr,
        client_id,
        document_mgr,
        idle_mgr,
        context,
        attributes,
        shared,
        enabled: false,
        _store: store,
    })
}

fn associate(
    thread_mgr: &ITfThreadMgr,
    hwnd: HWND,
    document: Option<&ITfDocumentMgr>,
) -> Result<(), TsfError> {
    match unsafe { thread_mgr.AssociateFocus(hwnd, document) } {
        Ok(_) => Ok(()),
        Err(error) if error.code().is_ok() => Ok(()),
        Err(error) => Err(win32("AssociateFocus")(error)),
    }
}

impl Active {
    fn focus(&mut self, hwnd: HWND) -> Result<(), TsfError> {
        unsafe {
            associate(&self.thread_mgr, hwnd, Some(&self.document_mgr))?;
            self.thread_mgr
                .SetFocus(&self.document_mgr)
                .map_err(win32("SetFocus"))?;
        }
        self.enabled = true;
        crate::keystroke::enter_focus();
        Ok(())
    }

    fn unfocus(&mut self, hwnd: HWND) -> Result<(), TsfError> {
        self.abandon(hwnd);
        crate::keystroke::leave_focus();
        self.enabled = false;
        unsafe {
            associate(&self.thread_mgr, hwnd, Some(&self.idle_mgr))?;
            self.thread_mgr
                .SetFocus(&self.idle_mgr)
                .map_err(win32("SetFocus(idle)"))?;
        }
        Ok(())
    }

    fn gate_keyboard(&self, traits: ImeTraits) -> Result<(), TsfError> {
        let disabled = traits.purpose == TextPurpose::Password;
        let compartment = self
            .context
            .cast::<ITfCompartmentMgr>()
            .and_then(|manager| unsafe {
                manager.GetCompartment(&GUID_COMPARTMENT_KEYBOARD_DISABLED)
            })
            .map_err(win32("GetCompartment(KeyboardDisabled)"))?;
        unsafe {
            compartment.SetValue(
                self.client_id,
                &crate::scope::int_variant(i32::from(disabled)),
            )
        }
        .map_err(win32("ITfCompartment::SetValue(KeyboardDisabled)"))
    }

    fn composing(&self) -> bool {
        self.enabled && self.shared.model.borrow().composition().is_some()
    }

    fn terminate(&self) -> Result<(), TsfError> {
        let services = self
            .context
            .cast::<ITfContextOwnerCompositionServices>()
            .map_err(win32("QueryInterface(ITfContextOwnerCompositionServices)"))?;
        unsafe { services.TerminateComposition(None) }.map_err(win32("TerminateComposition"))
    }

    fn abandon(&self, hwnd: HWND) {
        let mark = self.shared.model.borrow().event_mark();
        if self.composing()
            && let Err(error) = self.terminate()
        {
            eprintln!("aqua: ending the previous TSF composition for {hwnd:?}: {error}");
        }
        self.shared.model.borrow_mut().abandon_composition(mark);
    }

    fn cancel(&self) -> Result<(), TsfError> {
        let removed = self.shared.model.borrow_mut().discard_composition();
        if let Some(change) = removed {
            self.shared.notify(crate::model::Notify {
                text: Some(change),
                selection: true,
                layout: false,
                traits: false,
            });
        }
        self.terminate()
    }

    fn reconvert(&self) -> Result<(), TsfError> {
        if self.shared.model.borrow().traits().purpose == TextPurpose::Password {
            return Err(TsfError::NotReconvertible);
        }
        let provider = unsafe {
            self.thread_mgr
                .GetFunctionProvider(&GUID_SYSTEM_FUNCTIONPROVIDER)
        }
        .map_err(|error| reconversion_failure("GetFunctionProvider", error.code()))?;
        let function: ITfFnReconversion = unsafe {
            provider.GetFunction(&windows::core::GUID::zeroed(), &ITfFnReconversion::IID)
        }
        .and_then(|unknown| unknown.cast())
        .map_err(|error| reconversion_failure("GetFunction(Reconversion)", error.code()))?;
        let outcome = Rc::new(Cell::new(Err(TsfError::NotReconvertible)));
        let context = self.context.clone();
        let slot = outcome.clone();
        let session = Session::spawn(move |cookie| {
            let mut selection = [TF_SELECTION::default()];
            let mut fetched = 0u32;
            unsafe {
                context.GetSelection(cookie, TF_DEFAULT_SELECTION, &mut selection, &mut fetched)
            }?;
            let range = selection[0]
                .range
                .take()
                .ok_or_else(|| Error::from_hresult(windows::Win32::Foundation::E_FAIL))?;
            let mut target = None;
            let mut convertible = BOOL(0);
            unsafe { function.QueryRange(&range, &mut target, &mut convertible) }?;
            if let (true, Some(target)) = (convertible.as_bool(), target) {
                unsafe { function.Reconvert(&target) }?;
                slot.set(Ok(()));
            }
            Ok(())
        });
        let hr = unsafe {
            self.context
                .RequestEditSession(self.client_id, &session, TF_ES_READWRITE | TF_ES_SYNC)
        }
        .map_err(|error| reconversion_failure("RequestEditSession", error.code()))?;
        if hr.is_err() {
            return Err(reconversion_failure("RequestEditSession", hr));
        }
        outcome.replace(Err(TsfError::NotReconvertible))
    }
}

impl ImeBackend for TsfIme {
    type Error = TsfError;

    fn command(&mut self, command: ImeCommand) -> Result<(), TsfError> {
        let hwnd = self.hwnd;
        match command {
            ImeCommand::Enable(document) => {
                let active = self.activate(&document)?;
                if active.enabled {
                    active.abandon(hwnd);
                }
                let notify = active.shared.model.borrow_mut().apply_document(&document);
                active.shared.notify(notify);
                active.gate_keyboard(document.traits)?;
                if !active.enabled {
                    active.focus(hwnd)?;
                }
                Ok(())
            }
            ImeCommand::Update(document) => match self.active.as_mut().filter(|a| a.enabled) {
                Some(active) => {
                    if document.traits.purpose == TextPurpose::Password && active.composing() {
                        active.abandon(hwnd);
                    }
                    let notify = active.shared.model.borrow_mut().apply_document(&document);
                    active.shared.notify(notify);
                    match notify.traits {
                        true => active.gate_keyboard(document.traits),
                        false => Ok(()),
                    }
                }
                None => Ok(()),
            },
            ImeCommand::Disable => match self.active.as_mut().filter(|a| a.enabled) {
                Some(active) => active.unfocus(hwnd),
                None => Ok(()),
            },
            ImeCommand::Reconvert => match self.active.as_ref().filter(|a| a.enabled) {
                Some(active) => active.reconvert(),
                None => Err(TsfError::NotReconvertible),
            },
            ImeCommand::CommitComposition => {
                if let Some(active) = self.active.as_ref().filter(|active| active.composing()) {
                    active.terminate()?;
                }
                Ok(())
            }
            ImeCommand::CancelComposition => {
                if let Some(active) = self.active.as_ref().filter(|active| active.composing()) {
                    active.cancel()?;
                }
                Ok(())
            }
        }
    }

    fn drain(&mut self, out: &mut Vec<ImeEvent>) {
        if let Some(active) = self.active.as_ref() {
            active.shared.model.borrow_mut().drain(out);
        }
    }
}

impl Drop for TsfIme {
    fn drop(&mut self) {
        if let Some(active) = self.active.take() {
            let hwnd = self.hwnd;
            let mut active = active;
            if active.enabled
                && let Err(error) = active.unfocus(hwnd)
            {
                eprintln!("aqua: unfocusing TSF window {hwnd:?}: {error}");
            }
            if let Err(error) = active.attributes.stop() {
                eprintln!("aqua: unadvising TSF text edit sink for {hwnd:?}: {error}");
            }
            if let Err(error) = unsafe {
                active
                    .document_mgr
                    .Pop(windows::Win32::UI::TextServices::TF_POPF_ALL)
            } {
                eprintln!("aqua: popping TSF document for {hwnd:?}: {error}");
            }
            if let Err(error) = unsafe { active.thread_mgr.Deactivate() } {
                eprintln!("aqua: deactivating TSF for {hwnd:?}: {error}");
            }
        }
    }
}
