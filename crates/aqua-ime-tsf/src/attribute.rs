use crate::store::{extent, Shared};
use aqua_core::PreeditUnderline;
use std::ops::Range;
use std::rc::Rc;
use windows::core::{implement, Interface, Ref, Result, GUID};
use windows::Win32::System::Com::{CoCreateInstance, CLSCTX_INPROC_SERVER};
use windows::Win32::System::Variant::VT_I4;
use windows::Win32::UI::TextServices::{
    CLSID_TF_CategoryMgr, CLSID_TF_DisplayAttributeMgr, ITfCategoryMgr, ITfContext,
    ITfDisplayAttributeMgr, ITfEditRecord, ITfRange, ITfRangeACP, ITfReadOnlyProperty, ITfSource,
    ITfTextEditSink, ITfTextEditSink_Impl, GUID_PROP_ATTRIBUTE, TF_ATTR_INPUT_ERROR,
    TF_ATTR_TARGET_CONVERTED, TF_ATTR_TARGET_NOTCONVERTED, TF_DISPLAYATTRIBUTE, TF_LS_DASH,
    TF_LS_DOT, TF_LS_NONE, TF_LS_SQUIGGLE,
};

fn underline_of(attribute: &TF_DISPLAYATTRIBUTE) -> PreeditUnderline {
    match (attribute.bAttr, attribute.lsStyle) {
        (TF_ATTR_TARGET_CONVERTED | TF_ATTR_TARGET_NOTCONVERTED, _) => PreeditUnderline::Thick,
        (TF_ATTR_INPUT_ERROR, _) | (_, TF_LS_SQUIGGLE) => PreeditUnderline::Squiggly,
        (_, TF_LS_DOT) => PreeditUnderline::Dotted,
        (_, TF_LS_DASH) => PreeditUnderline::Dashed,
        (_, TF_LS_NONE) => PreeditUnderline::None,
        _ if attribute.fBoldLine.as_bool() => PreeditUnderline::Thick,
        _ => PreeditUnderline::Thin,
    }
}

#[implement(ITfTextEditSink)]
struct Watcher {
    shared: Rc<Shared>,
    categories: ITfCategoryMgr,
    attributes: ITfDisplayAttributeMgr,
}

pub(crate) struct Subscription {
    source: ITfSource,
    cookie: u32,
}

impl Subscription {
    pub(crate) fn stop(self) -> Result<()> {
        unsafe { self.source.UnadviseSink(self.cookie) }
    }
}

pub(crate) fn watch(context: &ITfContext, shared: Rc<Shared>) -> Result<Subscription> {
    let sink: ITfTextEditSink = Watcher {
        shared,
        categories: unsafe { CoCreateInstance(&CLSID_TF_CategoryMgr, None, CLSCTX_INPROC_SERVER) }?,
        attributes: unsafe {
            CoCreateInstance(&CLSID_TF_DisplayAttributeMgr, None, CLSCTX_INPROC_SERVER)
        }?,
    }
    .into();
    let source = context.cast::<ITfSource>()?;
    let cookie = unsafe { source.AdviseSink(&ITfTextEditSink::IID, &sink) }?;
    Ok(Subscription { source, cookie })
}

impl Watcher {
    fn underline(
        &self,
        property: &ITfReadOnlyProperty,
        cookie: u32,
        range: &ITfRange,
    ) -> Result<Option<PreeditUnderline>> {
        let value = unsafe { property.GetValue(cookie, range) }?;
        let inner = unsafe { &value.Anonymous.Anonymous };
        if inner.vt != VT_I4 {
            return Ok(None);
        }
        let atom = unsafe { inner.Anonymous.lVal }.cast_unsigned();
        let guid = unsafe { self.categories.GetGUID(atom) }?;
        let (mut info, mut owner) = (None, GUID::zeroed());
        unsafe {
            self.attributes
                .GetDisplayAttributeInfo(&guid, &mut info, &mut owner)
        }?;
        info.map(|info| {
            let mut attribute = TF_DISPLAYATTRIBUTE::default();
            unsafe { info.GetAttributeInfo(&mut attribute) }.map(|()| underline_of(&attribute))
        })
        .transpose()
    }

    fn spans(
        &self,
        context: &ITfContext,
        cookie: u32,
        composition: &Range<u32>,
    ) -> Result<Vec<(Range<u32>, PreeditUnderline)>> {
        let whole = unsafe { context.GetStart(cookie) }?;
        unsafe {
            whole.cast::<ITfRangeACP>()?.SetExtent(
                composition.start.cast_signed(),
                (composition.end - composition.start).cast_signed(),
            )
        }?;
        let property: ITfReadOnlyProperty =
            unsafe { context.GetProperty(&GUID_PROP_ATTRIBUTE) }?.cast()?;
        let mut ranges = None;
        unsafe { property.EnumRanges(cookie, &mut ranges, &whole) }?;
        let Some(ranges) = ranges else {
            return Ok(Vec::new());
        };
        let next = || -> Result<Option<ITfRange>> {
            let (mut slot, mut fetched) = ([None], 0);
            unsafe { ranges.Next(&mut slot, &mut fetched) }?;
            Ok(slot[0].take())
        };
        let mut spans = Vec::new();
        while let Some(range) = next()? {
            if let Some(underline) = self.underline(&property, cookie, &range)? {
                spans.push((extent(&range)?, underline));
            }
        }
        Ok(spans)
    }
}

impl ITfTextEditSink_Impl for Watcher_Impl {
    fn OnEndEdit(
        &self,
        context: Ref<ITfContext>,
        cookie: u32,
        _record: Ref<ITfEditRecord>,
    ) -> Result<()> {
        let composition = self.shared.model.borrow().composition();
        let Some(composition) = composition.filter(|range| !range.is_empty()) else {
            return Ok(());
        };
        let spans = self.spans(context.ok()?, cookie, &composition)?;
        self.shared.model.borrow_mut().style_composition(&spans);
        Ok(())
    }
}
