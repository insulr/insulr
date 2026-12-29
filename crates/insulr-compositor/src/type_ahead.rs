//! What's typed at a view while the program it waits for has no window yet,
//! kept until it has one.

use insulr_keeper::proto::Request;

#[derive(Default)]
pub struct TypeAhead {
    on: bool,
    kept: Vec<Request>,
}

impl TypeAhead {
    /// Keeps what's typed from now on, until `end`, or with false, nothing.
    pub fn set(&mut self, on: bool) {
        self.on = on;
        if !on {
            self.kept.clear();
        }
    }

    /// Takes the keyboard's `request` when it's one to keep, else hands it
    /// back to be sent now. The release of a key goes where its press did.
    pub fn keep(&mut self, request: Request) -> Option<Request> {
        let ours = match &request {
            Request::Key { keycode, pressed: false, .. } => self.holds(*keycode),
            _ => self.on,
        };
        if !ours {
            return Some(request);
        }
        self.kept.push(request);
        None
    }

    /// Whether the press of `keycode` is kept and its release isn't.
    pub fn holds(&self, keycode: u32) -> bool {
        self.kept
            .iter()
            .rev()
            .find_map(|request| match request {
                Request::Key { keycode: of, pressed, .. } if *of == keycode => Some(*pressed),
                _ => None,
            })
            .unwrap_or(false)
    }

    /// Forgets what was typed, as it isn't for the program: the keyboard
    /// went elsewhere before its window came.
    pub fn forget(&mut self) {
        self.kept.clear();
    }

    /// The window came: what was typed for it, in order.
    pub fn end(&mut self) -> Vec<Request> {
        self.on = false;
        std::mem::take(&mut self.kept)
    }
}

#[cfg(test)]
mod tests {
    use insulr_keeper::proto::Mods;

    use super::*;

    fn key(keycode: u32, pressed: bool) -> Request {
        Request::Key { keycode, pressed, layout: Some(0), time: Some(keycode), mods: None }
    }

    fn said(requests: &[Request]) -> Vec<String> {
        requests.iter().map(|r| format!("{r:?}")).collect()
    }

    #[test]
    fn keys_typed_before_the_window_reach_it_in_order() {
        let mut ahead = TypeAhead::default();
        assert!(ahead.keep(key(24, true)).is_some(), "nothing asked for them to be kept");
        ahead.set(true);
        // Released after what its press was sent to went.
        assert!(ahead.keep(key(24, false)).is_some());
        let typed = || [key(38, true), key(56, true), Request::Modifiers(Mods::default()), key(38, false)];
        for request in typed() {
            assert!(ahead.keep(request).is_none());
        }
        assert!(ahead.holds(56) && !ahead.holds(38));
        assert_eq!(said(&ahead.end()), said(&typed()));
        // Still down as the window came: its release is sent as it happens.
        assert!(ahead.keep(key(56, false)).is_some());
        assert!(ahead.keep(key(40, true)).is_some());
    }

    #[test]
    fn keys_typed_before_the_keyboard_went_elsewhere_are_dropped() {
        let mut ahead = TypeAhead::default();
        ahead.set(true);
        assert!(ahead.keep(key(38, true)).is_none());
        ahead.forget();
        assert!(ahead.keep(key(38, false)).is_some());
        assert!(ahead.keep(key(56, true)).is_none());
        assert_eq!(said(&ahead.end()), said(&[key(56, true)]));
    }
}
