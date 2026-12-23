use super::{
    Button, Canvas, Checkbox, Container, Dropdown, Dynamic, Element, ElementKind, Fragment,
    LowerError, Media, Scroll, Slider, Tabs, Text, Viewport3D,
};

impl From<Fragment> for Element {
    fn from(f: Fragment) -> Self {
        f.build()
    }
}

macro_rules! impl_into_element {
    ($($ty:ty),+ $(,)?) => {
        $(
            impl From<$ty> for Element {
                fn from(builder: $ty) -> Self {
                    builder.build()
                }
            }
        )+
    };
}

impl_into_element!(
    Container, Text, Button, Scroll, Canvas, Viewport3D, Checkbox, Slider, Dropdown, Tabs, Dynamic,
    Media,
);

impl Element {
    /// Append a child to a built element. Collection containers are
    /// window-managed: attaching children to one is a lowering error, never
    /// a silent drop (see [`LowerError::CollectionChildren`]).
    pub fn child(mut self, child: impl Into<Element>) -> Self {
        self.children.push(child.into());
        self
    }

    /// Append several children to a built element, in call order (arrays,
    /// `Vec`s, and lazy iterators all work). Repeated calls append.
    pub fn children<I, E>(mut self, children: I) -> Self
    where
        I: IntoIterator<Item = E>,
        E: Into<Element>,
    {
        for c in children {
            self.children.push(c.into());
        }
        self
    }

    /// Splice this element into a flat list, expanding fragments
    /// structurally (synthetic children first, matching [`Element`] order).
    /// A keyed fragment collapses onto its single child; any other keyed
    /// fragment is an error (the key would silently vanish). Bindings on a
    /// bare fragment have no node to attach to and are a bug — debug-asserted.
    pub(crate) fn splice_into(self, out: &mut Vec<Element>) -> Result<(), LowerError> {
        if !self.is_fragment() {
            out.push(self);
            return Ok(());
        }
        let Element {
            key,
            role,
            collection_semantics,
            mut synth,
            mut children,
            bindings,
            ..
        } = self;
        debug_assert!(
            bindings.is_empty(),
            "fragment carrying bindings has no node to attach them to"
        );
        let mut flat = Vec::new();
        flat.append(&mut synth);
        flat.append(&mut children);
        // Roles/coordinates set on a fragment propagate to children that
        // lack one (covers children appended after the `.role()` call).
        // Eager propagation in `Element::role` already handled earlier ones.
        for c in flat.iter_mut() {
            if c.role.is_none() {
                c.role = role;
            }
            if c.collection_semantics.is_none() {
                c.collection_semantics = collection_semantics.clone();
            }
        }
        if key.is_some() {
            if flat.len() != 1 {
                return Err(LowerError::KeyedFragment {
                    children: flat.len(),
                });
            }
            let mut only = flat.pop().unwrap();
            if only.key.is_none() {
                only.key = key;
            }
            return only.splice_into(out);
        }
        for c in flat {
            c.splice_into(out)?;
        }
        Ok(())
    }

    /// Mutable flattened children (synthetic first, then explicit, splicing
    /// nested fragments). Mirrors [`Element::flat_children`] exactly —
    /// lowering and binding walks must agree.
    pub(crate) fn flat_children_mut(&mut self) -> Vec<&mut Element> {
        let mut out = Vec::new();
        Self::push_flat_mut(&mut self.synth, &mut out);
        Self::push_flat_mut(&mut self.children, &mut out);
        out
    }

    fn push_flat_mut<'a>(list: &'a mut [Element], out: &mut Vec<&'a mut Element>) {
        for el in list.iter_mut() {
            if el.is_fragment() {
                Self::push_flat_mut(&mut el.synth, out);
                Self::push_flat_mut(&mut el.children, out);
            } else {
                out.push(el);
            }
        }
    }

    /// Flattened children in paint order: synthetic children first, then
    /// explicit ones, splicing nested fragments. Lowering and the binding
    /// walk share this so node/element correspondence always agrees.
    pub(super) fn flat_children(&self) -> Vec<&Element> {
        let mut out = Vec::new();
        Self::push_flat(&self.synth, &mut out);
        Self::push_flat(&self.children, &mut out);
        out
    }

    fn push_flat<'a>(list: &'a [Element], out: &mut Vec<&'a Element>) {
        for el in list {
            if matches!(el.kind, ElementKind::Fragment) {
                Self::push_flat(&el.synth, out);
                Self::push_flat(&el.children, out);
            } else {
                out.push(el);
            }
        }
    }
}

pub(crate) fn splice_top_level(elements: Vec<Element>) -> Result<Vec<Element>, LowerError> {
    let mut out = Vec::new();
    for el in elements {
        el.splice_into(&mut out)?;
    }
    Ok(out)
}
