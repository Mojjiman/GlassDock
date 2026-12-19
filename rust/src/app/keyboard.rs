//! The dock by keyboard: the arrows go from tile to tile, Enter clicks, the menu key opens the menu, Esc leaves.

use super::*;

pub(super) struct Focus {
    /// The tile's key; its place may change.
    key: String,
    /// The window to go back to.
    back: isize,
}

/// The tile after this one that can be clicked, round and round.
fn next(tiles: &[bool], from: Option<usize>, forward: bool) -> Option<usize> {
    let count = tiles.len();
    let start = from.unwrap_or(if forward { count.wrapping_sub(1) } else { 0 });
    let step = |i: usize| {
        if forward {
            (start + i) % count
        } else {
            (start + count - i % count) % count
        }
    };
    (1..=count).map(step).find(|&i| tiles[i])
}

impl App {
    fn clickable(&self) -> Vec<bool> {
        let elements = self.dock.elements.iter();
        elements.map(|e| e.kind != Kind::Divider).collect()
    }

    pub(super) fn focused(&self) -> bool {
        self.focus.is_some()
    }

    /// Gives the dock the keyboard, with this tile first.
    pub(super) fn focus(&mut self, tile: usize) -> Result<()> {
        let key = self.dock.elements[tile].key.clone();
        match &mut self.focus {
            Some(focus) => focus.key = key,
            None => {
                self.close_flyout()?;
                self.reveal(self.store.now.auto_hide.hide_ms)?;
                let back = front().0 as isize;
                self.focus = Some(Focus { key, back });
                window::set_keyboard(true);
                self.activator.activate(self.dock.input.0 as isize);
            }
        }
        self.dock.set_focus(Some(tile))
    }

    /// Win+T: the first app, then one after the other; backwards with Shift.
    pub(super) fn next_focus(&mut self, forward: bool) -> Result<()> {
        let (at, forward) = match &self.focus {
            Some(focus) => (self.dock.index_of(&focus.key), forward),
            None => {
                let tiles = self.dock.elements.len();
                // The one before it, as the search starts behind the place it is given.
                let before = |first| (first + tiles - 1) % tiles.max(1);
                (self.first_app().map(before), true)
            }
        };
        match next(&self.clickable(), at, forward) {
            Some(tile) => self.focus(tile),
            None => Ok(()),
        }
    }

    pub(super) fn leave_focus(&mut self, back: bool) -> Result<()> {
        let Some(focus) = self.focus.take() else {
            return Ok(());
        };
        window::set_keyboard(false);
        if back {
            self.activator.activate(focus.back);
        }
        self.keep_after_use();
        self.pointed = true;
        self.dock.set_focus(None)
    }

    /// The row changed.
    pub(super) fn keep_focus(&mut self) -> Result<()> {
        let Some(focus) = &self.focus else {
            return Ok(());
        };
        match self.dock.index_of(&focus.key) {
            Some(tile) => self.dock.set_focus(Some(tile)),
            None => self.leave_focus(true),
        }
    }

    /// A message for the window that has the keyboard. False when it is something else.
    pub(super) fn typed(&mut self, id: u32, w: usize) -> Result<bool> {
        match id {
            WM_ACTIVATE => {
                if w as u16 as u32 == WA_INACTIVE && front() != self.dock.input {
                    self.leave_focus(false)?;
                }
            }
            WM_KEYDOWN | WM_SYSKEYDOWN => self.pressed(VIRTUAL_KEY(w as u16))?,
            WM_CHAR => {}
            _ => return Ok(false),
        }
        Ok(true)
    }

    fn pressed(&mut self, key: VIRTUAL_KEY) -> Result<()> {
        let Some(focus) = &self.focus else {
            return Ok(());
        };
        let Some(at) = self.dock.index_of(&focus.key) else {
            return self.leave_focus(true);
        };
        let shift = unsafe { GetKeyState(VK_SHIFT.0.into()) } < 0;
        let to = match key {
            VK_LEFT | VK_UP => next(&self.clickable(), Some(at), false),
            VK_RIGHT | VK_DOWN => next(&self.clickable(), Some(at), true),
            VK_TAB => next(&self.clickable(), Some(at), !shift),
            VK_HOME => next(&self.clickable(), None, true),
            VK_END => next(&self.clickable(), Some(0), false),
            VK_RETURN | VK_SPACE => {
                self.leave_focus(false)?;
                return self.click(at);
            }
            VK_APPS => return self.open_menu(Hit::Tile(at)),
            VK_F10 if shift => return self.open_menu(Hit::Tile(at)),
            VK_ESCAPE => return self.leave_focus(true),
            _ => return Ok(()),
        };
        match to {
            Some(tile) => self.focus(tile),
            None => Ok(()),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_arrows_go_round_and_skip_dividers() {
        let tiles = [true, false, true, true];
        assert_eq!(next(&tiles, Some(0), true), Some(2));
        assert_eq!(next(&tiles, Some(3), true), Some(0));
        assert_eq!(next(&tiles, Some(2), false), Some(0));
        assert_eq!(next(&tiles, Some(0), false), Some(3));
        assert_eq!(next(&tiles, None, true), Some(0));
        assert_eq!(next(&[false], Some(0), true), None);
        assert_eq!(next(&[], None, true), None);
    }
}
