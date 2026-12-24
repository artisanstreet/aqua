use std::collections::HashMap;
use std::rc::Rc;

#[derive(Clone)]
pub(super) struct Delivery {
    tag: Rc<str>,
}

pub(super) struct Active<T>(HashMap<Rc<str>, T>);

impl<T> Active<T> {
    pub(super) fn new() -> Self {
        Self(HashMap::new())
    }

    pub(super) fn replace<E>(
        &mut self,
        tag: &str,
        bind: impl FnOnce(Delivery) -> Result<T, E>,
    ) -> Result<(), E> {
        let key: Rc<str> = Rc::from(tag);
        let handlers = bind(Delivery {
            tag: Rc::clone(&key),
        })?;
        self.0.remove(&key);
        self.0.insert(key, handlers);
        Ok(())
    }

    pub(super) fn finish(&mut self, delivery: &Delivery) {
        if self
            .0
            .get_key_value(&delivery.tag)
            .is_some_and(|(key, _)| Rc::ptr_eq(key, &delivery.tag))
        {
            self.0.remove(&delivery.tag);
        }
    }
}
