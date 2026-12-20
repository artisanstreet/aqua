use std::ffi::c_void;
use std::ptr::NonNull;

#[allow(clippy::missing_safety_doc)]
pub unsafe trait AccessHooks {
    fn is_element(&self) -> bool;
    fn elements(&self) -> *mut c_void;
    fn hit_test(&self, view_point: (f64, f64)) -> *mut c_void;
    fn appeared(&self);
    unsafe fn editing(&self, view: Option<NonNull<c_void>>);
    fn editing_focused(&self);
    unsafe fn tokenizer(&self, view: NonNull<c_void>) -> NonNull<c_void>;
    fn text_position(&self, offset: usize) -> NonNull<c_void>;
    fn text_range(&self, start: usize, end: usize) -> NonNull<c_void>;
    unsafe fn text_offset(&self, position: NonNull<c_void>) -> Option<usize>;
    unsafe fn text_span(&self, range: NonNull<c_void>) -> Option<(usize, usize)>;
    fn dismissible(&self) -> bool;
}
