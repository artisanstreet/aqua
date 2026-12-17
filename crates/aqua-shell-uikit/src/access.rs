use std::ffi::c_void;

#[allow(clippy::missing_safety_doc)]
pub unsafe trait AccessHooks {
    fn is_element(&self) -> bool;
    fn elements(&self) -> *mut c_void;
    fn hit_test(&self, view_point: (f64, f64)) -> *mut c_void;
    fn appeared(&self);
}
