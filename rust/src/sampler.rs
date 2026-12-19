//! Looks at something again and again on a thread of its own, as a question may take seconds: a sleeping mouse, a slow
//! network.

use crate::log;
use std::sync::mpsc::{RecvTimeoutError, Sender, channel};
use std::time::{Duration, Instant};

/// The longest rest after failures, in intervals.
const MOST_SKIPPED: u32 = 60;

enum Order {
    Pause(bool),
    /// The user wants to know at once.
    Now,
}

/// Ends its thread when it is dropped, after the question it is at.
pub struct Sampler {
    orders: Sender<Order>,
}

impl Sampler {
    /// `look` is told whether the user asked for it. It runs now and then `every` so often.
    pub fn start(
        name: &'static str,
        every: Duration,
        mut look: impl FnMut(bool) -> Result<(), String> + Send + 'static,
    ) -> Self {
        let (orders, heard) = channel();
        let work = move || {
            let (mut paused, mut failures) = (false, 0u32);
            let mut due = Instant::now();
            loop {
                let order = if paused {
                    heard.recv().map_err(|_| RecvTimeoutError::Disconnected)
                } else {
                    heard.recv_timeout(due.saturating_duration_since(Instant::now()))
                };
                let asked = match order {
                    Ok(Order::Pause(on)) => {
                        if paused && !on {
                            due = Instant::now();
                        }
                        paused = on;
                        continue;
                    }
                    Ok(Order::Now) => true,
                    Err(RecvTimeoutError::Timeout) => false,
                    Err(RecvTimeoutError::Disconnected) => return,
                };
                match look(asked) {
                    Ok(()) => failures = 0,
                    Err(e) => {
                        failures += 1;
                        if failures == 1 {
                            log::warn(format!("{name}: {e}"));
                        }
                    }
                }
                due = Instant::now() + every * rest(failures);
            }
        };
        if let Err(e) = std::thread::Builder::new().name(name.into()).spawn(work) {
            log::error(format!("no thread for {name}: {e}"));
        }
        Self { orders }
    }

    pub fn pause(&self, on: bool) {
        self.tell(Order::Pause(on));
    }

    pub fn ask(&self) {
        self.tell(Order::Now);
    }

    fn tell(&self, order: Order) {
        if self.orders.send(order).is_err() {
            log::warn("a sampler has ended");
        }
    }
}

/// How many intervals to wait after so many failures.
fn rest(failures: u32) -> u32 {
    2u32.saturating_pow(failures).min(MOST_SKIPPED)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn it_looks_until_paused_and_at_once_when_asked() {
        let (tell, seen) = channel();
        let sampler = Sampler::start("test", Duration::from_millis(5), move |asked| {
            tell.send(asked).map_err(|e| e.to_string())
        });
        let soon = Duration::from_secs(5);
        assert_eq!(seen.recv_timeout(soon), Ok(false));
        assert_eq!(seen.recv_timeout(soon), Ok(false));
        sampler.pause(true);
        sampler.ask();
        while seen.recv_timeout(soon) == Ok(false) {}
        assert!(seen.recv_timeout(Duration::from_millis(50)).is_err());
        sampler.pause(false);
        assert_eq!(seen.recv_timeout(soon), Ok(false));
        drop(sampler);
        while seen.recv_timeout(soon).is_ok() {}
    }

    #[test]
    fn failures_make_it_rest_longer() {
        assert_eq!([0, 1, 3, 9, 99].map(rest), [1, 2, 8, 60, 60]);
    }
}
