//! The Insulr windows that answer what `insulr` asks of the window (see
//! `api::Request::Ask` and `Answer`), by application id. A debug build's
//! Insulr has an id of its own, so each build is asked what's meant for
//! it, wherever the `insulr` asking runs.

use std::sync::Mutex;
use std::sync::atomic::{AtomicU64, Ordering};

use insulr_core::api::Said;
use serde_json::Value;
use tokio::sync::{mpsc, watch};
use tokio::time::Instant;

use crate::state::Locked;

/// Something asked of a window, with where its answers go.
pub struct Asking {
    pub asked: Value,
    pub caller: Value,
    pub answers: mpsc::UnboundedSender<Said>,
}

/// A window that answers, while its connection is open.
struct Window {
    number: u64,
    app: String,
    asks: mpsc::UnboundedSender<Asking>,
}

pub struct Windows {
    open: Mutex<Vec<Window>>,
    /// Counts the windows that have come, for what waits for one.
    came: watch::Sender<u64>,
    numbers: AtomicU64,
}

impl Default for Windows {
    fn default() -> Self {
        Self { open: Mutex::default(), came: watch::Sender::new(0), numbers: AtomicU64::new(0) }
    }
}

/// A window's place among those that answer, which it leaves as this is
/// dropped.
pub struct Answering<'a> {
    windows: &'a Windows,
    number: u64,
}

impl Drop for Answering<'_> {
    fn drop(&mut self) {
        self.windows.open.locked().retain(|window| window.number != self.number);
    }
}

impl Windows {
    /// Has `asks` take what's asked of the Insulr with application id `app`
    /// for as long as the returned guard is kept, in place of any window
    /// before it.
    pub fn answer(&self, app: String, asks: mpsc::UnboundedSender<Asking>) -> Answering<'_> {
        let number = self.numbers.fetch_add(1, Ordering::Relaxed);
        self.open.locked().push(Window { number, app, asks });
        self.came.send_modify(|came| *came += 1);
        Answering { windows: self, number }
    }

    /// Where what's asked of the Insulr `app` goes: the window that came
    /// last of those that answer for it, but those numbered in `passed`,
    /// with its number.
    fn of(&self, app: &str, passed: &[u64]) -> Option<(u64, mpsc::UnboundedSender<Asking>)> {
        let open = self.open.locked();
        open.iter()
            .rev()
            .find(|window| window.app == app && !window.asks.is_closed() && !passed.contains(&window.number))
            .map(|w| (w.number, w.asks.clone()))
    }

    /// Every window that answers, the one that came last first: the Insulr it
    /// answers for, and where what's asked of it goes.
    pub fn every(&self) -> Vec<(String, mpsc::UnboundedSender<Asking>)> {
        let open = self.open.locked();
        open.iter().rev().map(|window| (window.app.clone(), window.asks.clone())).collect()
    }

    /// Hands `asking` to the Insulr `app`, waiting until `until` for one to
    /// answer, and says which window took it. Those numbered in `passed`
    /// have passed it on (see `insulr_core::api::Said::pass`); once every
    /// one has, it waits no longer. Gives it back when none takes it.
    pub async fn ask(&self, app: &str, mut asking: Asking, until: Instant, passed: &[u64]) -> Result<u64, Asking> {
        let mut came = self.came.subscribe();
        loop {
            came.borrow_and_update();
            // One that has gone without leaving yet hands it back.
            if let Some((number, window)) = self.of(app, passed) {
                match window.send(asking) {
                    Ok(()) => return Ok(number),
                    Err(back) => {
                        asking = back.0;
                        tokio::task::yield_now().await;
                        continue;
                    }
                }
            }
            if !passed.is_empty() || tokio::time::timeout_at(until, came.changed()).await.is_err() {
                return Err(asking);
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::time::Duration;

    fn asking() -> (Asking, mpsc::UnboundedReceiver<Said>) {
        let (answers, said) = mpsc::unbounded_channel();
        (Asking { asked: Value::Null, caller: Value::Null, answers }, said)
    }

    #[tokio::test]
    async fn what_is_asked_goes_to_the_window_of_its_application() {
        let windows = Windows::default();
        let (release, mut released) = mpsc::unbounded_channel();
        let (debug, mut debugged) = mpsc::unbounded_channel();
        let _release = windows.answer("dev.insulr.Insulr".into(), release);
        let _debug = windows.answer("dev.insulr.Insulr.Devel".into(), debug);
        let now = Instant::now();
        assert!(windows.ask("dev.insulr.Insulr.Devel", asking().0, now, &[]).await.is_ok());
        assert!(debugged.try_recv().is_ok() && released.try_recv().is_err());
        assert!(windows.ask("org.example.Other", asking().0, now, &[]).await.is_err());
    }

    #[tokio::test]
    async fn the_window_that_came_last_answers_until_it_goes() {
        let windows = Windows::default();
        let (first, mut firsts) = mpsc::unbounded_channel();
        let (second, mut seconds) = mpsc::unbounded_channel();
        let _first = windows.answer("dev.insulr.Insulr".into(), first);
        let second = windows.answer("dev.insulr.Insulr".into(), second);
        assert!(windows.ask("dev.insulr.Insulr", asking().0, Instant::now(), &[]).await.is_ok());
        assert!(seconds.try_recv().is_ok() && firsts.try_recv().is_err());
        drop(second);
        assert!(windows.ask("dev.insulr.Insulr", asking().0, Instant::now(), &[]).await.is_ok());
        assert!(firsts.try_recv().is_ok());
    }

    #[tokio::test]
    async fn asking_waits_for_a_window_to_come() {
        let windows = std::sync::Arc::new(Windows::default());
        let waiting = {
            let windows = windows.clone();
            tokio::spawn(async move {
                let until = Instant::now() + Duration::from_secs(5);
                windows.ask("dev.insulr.Insulr", asking().0, until, &[]).await.is_ok()
            })
        };
        tokio::time::sleep(Duration::from_millis(50)).await;
        let (asks, mut asked) = mpsc::unbounded_channel();
        let _window = windows.answer("dev.insulr.Insulr".into(), asks);
        assert!(waiting.await.unwrap());
        assert!(asked.try_recv().is_ok());
    }

    #[tokio::test]
    async fn a_window_that_has_gone_is_passed_over() {
        let windows = Windows::default();
        let (asks, asked) = mpsc::unbounded_channel();
        let _window = windows.answer("dev.insulr.Insulr".into(), asks);
        drop(asked);
        let until = Instant::now() + Duration::from_millis(20);
        assert!(windows.ask("dev.insulr.Insulr", asking().0, until, &[]).await.is_err());
    }

    #[tokio::test]
    async fn a_window_that_passes_hands_it_to_the_one_before() {
        let windows = Windows::default();
        let (own, mut owns) = mpsc::unbounded_channel();
        let (far, mut fars) = mpsc::unbounded_channel();
        let _own = windows.answer("dev.insulr.Insulr".into(), own);
        let _far = windows.answer("dev.insulr.Insulr".into(), far);
        let until = Instant::now() + Duration::from_secs(5);
        let Ok(far_number) = windows.ask("dev.insulr.Insulr", asking().0, until, &[]).await else { panic!() };
        assert!(fars.try_recv().is_ok());
        let Ok(own_number) = windows.ask("dev.insulr.Insulr", asking().0, until, &[far_number]).await else { panic!() };
        assert!(owns.try_recv().is_ok() && own_number != far_number);
        // once every window has passed, there's none to wait for
        let started = Instant::now();
        assert!(windows.ask("dev.insulr.Insulr", asking().0, until, &[far_number, own_number]).await.is_err());
        assert!(started.elapsed() < Duration::from_secs(1));
    }
}
