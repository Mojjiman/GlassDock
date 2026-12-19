//! Icons for flyouts and menus, loaded when something first asks for them.

use crate::shell::{Icon, IconLoader, Picture};
use std::cell::{Cell, RefCell};
use std::collections::HashMap;
use std::rc::Rc;

type Known = HashMap<(Picture, i32), Option<Rc<Icon>>>;

pub struct Images {
    loader: IconLoader,
    /// None while it is on its way, or when no source works.
    known: RefCell<Known>,
    asked: Cell<usize>,
}

impl Images {
    /// `notify` runs on another thread when some are ready to be taken.
    pub fn new(notify: impl Fn() + Send + 'static) -> Self {
        Self {
            loader: IconLoader::start(notify),
            known: RefCell::default(),
            asked: Cell::new(0),
        }
    }

    /// `size` is in pixels. The first call asks for the icon and returns none.
    pub fn get(&self, picture: &Picture, size: f32) -> Option<Rc<Icon>> {
        let size = size.round() as i32;
        let mut known = self.known.borrow_mut();
        known
            .entry((picture.clone(), size))
            .or_insert_with(|| {
                self.loader.request(picture.clone(), size);
                self.asked.set(self.asked.get() + 1);
                None
            })
            .clone()
    }

    /// Some are still on their way.
    pub fn waiting(&self) -> bool {
        self.asked.get() > 0
    }

    /// True when icons have come since the last call.
    pub fn take(&self) -> bool {
        let mut any = false;
        while let Ok((picture, size, icon)) = self.loader.done.try_recv() {
            let icon = icon.map(Rc::new);
            self.asked.set(self.asked.get().saturating_sub(1));
            any |= icon.is_some();
            self.known.borrow_mut().insert((picture, size), icon);
        }
        any
    }

    /// Lets go of the pixels once nothing shows them.
    pub fn clear(&self) {
        self.known.borrow_mut().clear();
    }
}
