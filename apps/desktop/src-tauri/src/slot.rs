//! The one running watch of a kind, where a stop or a newer start that arrives while a watch
//! is still being set up wins over it.

pub struct Slot<H> {
    epoch: u64,
    current: Option<(u64, H)>,
}

impl<H> Default for Slot<H> {
    fn default() -> Self {
        Self {
            epoch: 0,
            current: None,
        }
    }
}

impl<H> Slot<H> {
    /// Call when a start is requested, before any slow setup.
    pub fn begin(&mut self) -> u64 {
        self.epoch += 1;
        self.epoch
    }

    /// The returned handle should be dropped after the slot is unlocked.
    pub fn stop(&mut self) -> Option<H> {
        self.epoch += 1;
        self.current.take().map(|(_, h)| h)
    }

    /// Creates and installs the watch for `ticket` unless it was overtaken, returning the
    /// watch it replaces. A watch that ends at once cannot report before it is installed,
    /// because reporting needs the lock held here.
    pub fn install_if_current<E>(
        &mut self,
        ticket: u64,
        make: impl FnOnce() -> Result<H, E>,
    ) -> Result<Option<H>, E> {
        if ticket != self.epoch {
            return Ok(None);
        }
        let handle = make()?;
        Ok(self.current.replace((ticket, handle)).map(|(_, h)| h))
    }

    /// For a watch that ends by itself: its handle, or `None` if the user already stopped or
    /// replaced it and so has nothing to be told.
    pub fn finish(&mut self, ticket: u64) -> Option<H> {
        match &self.current {
            Some((id, _)) if *id == ticket => self.current.take().map(|(_, h)| h),
            _ => None,
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn install(slot: &mut Slot<&'static str>, ticket: u64, name: &'static str) -> Option<&'static str> {
        slot.install_if_current(ticket, || Ok::<_, ()>(name)).unwrap()
    }

    #[test]
    fn a_stop_or_newer_start_during_setup_wins() {
        let mut slot = Slot::default();
        let listing = slot.begin();
        assert_eq!(slot.stop(), None);
        install(&mut slot, listing, "stale");
        assert_eq!(slot.finish(listing), None, "a stopped watch was installed");

        let older = slot.begin();
        let newer = slot.begin();
        install(&mut slot, newer, "newer");
        install(&mut slot, older, "older");
        assert_eq!(slot.finish(older), None);
        assert_eq!(slot.finish(newer), Some("newer"));
        assert_eq!(slot.finish(newer), None);
    }

    #[test]
    fn a_start_that_fails_leaves_the_running_watch_able_to_report() {
        let mut slot = Slot::default();
        let first = slot.begin();
        install(&mut slot, first, "first");
        let second = slot.begin();
        assert!(slot.install_if_current(second, || Err::<&str, _>("no")).is_err());
        assert_eq!(slot.finish(first), Some("first"));
    }
}
