//! Overlay lifecycle in desktop mode, shared by the shortcut and EE.log threads.

use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex, MutexGuard, PoisonError};

use log::debug;

/// Set to cancel one activation, whatever it is doing. It is never cleared:
/// each activation gets its own, so a cancel cannot be lost or hit the next one.
pub type CloseHandle = Arc<AtomicBool>;

#[derive(Default)]
enum Stage {
    #[default]
    Idle,
    /// An automatic trigger is waiting for the rewards to finish animating.
    Delayed(CloseHandle),
    /// Capturing or visible.
    Active(CloseHandle),
}

impl Stage {
    fn cancel(&mut self) {
        if let Self::Delayed(handle) | Self::Active(handle) = std::mem::take(self) {
            handle.store(true, Ordering::SeqCst);
        }
    }
}

#[derive(Default, Clone)]
pub struct Overlays {
    stage: Arc<Mutex<Stage>>,
    /// Held while capturing and showing. A cancelled activation can still be
    /// waiting for its screenshot or OCR when the next one starts.
    running: Arc<Mutex<()>>,
}

impl Overlays {
    /// Manual trigger: cancel an active overlay, otherwise start a new one.
    pub fn toggle(&self) -> Option<Activation> {
        let mut stage = lock(&self.stage);
        let active = matches!(*stage, Stage::Active(_));
        stage.cancel();
        if active {
            return None;
        }
        let handle = CloseHandle::default();
        *stage = Stage::Active(handle.clone());
        Some(self.activation(handle))
    }

    /// Automatic trigger, to be run after a delay. Ignored while active.
    pub fn schedule(&self) -> Option<Activation> {
        let mut stage = lock(&self.stage);
        if matches!(*stage, Stage::Active(_)) {
            return None;
        }
        stage.cancel();
        let handle = CloseHandle::default();
        *stage = Stage::Delayed(handle.clone());
        Some(self.activation(handle))
    }

    pub fn close(&self) {
        lock(&self.stage).cancel();
    }

    fn activation(&self, close_handle: CloseHandle) -> Activation {
        Activation {
            overlays: self.clone(),
            close_handle,
        }
    }
}

/// Returns the state to idle when dropped, including on errors and panics.
pub struct Activation {
    overlays: Overlays,
    close_handle: CloseHandle,
}

impl Activation {
    /// Capture and show the overlay, unless this activation was cancelled.
    pub fn run(
        self,
        capture: impl FnOnce(CloseHandle) -> anyhow::Result<()>,
    ) -> anyhow::Result<()> {
        if !self.start() {
            debug!("Cancelled before capturing");
            return Ok(());
        }
        let _running = lock(&self.overlays.running);
        if self.close_handle.load(Ordering::SeqCst) {
            debug!("Cancelled before capturing");
            return Ok(());
        }
        capture(self.close_handle.clone())
    }

    fn start(&self) -> bool {
        // Cancelling also takes this lock, so an unset handle means that the
        // current stage is still ours.
        let mut stage = lock(&self.overlays.stage);
        if self.close_handle.load(Ordering::SeqCst) {
            return false;
        }
        *stage = Stage::Active(self.close_handle.clone());
        true
    }
}

impl Drop for Activation {
    fn drop(&mut self) {
        let mut stage = lock(&self.overlays.stage);
        // Leave the stage alone if a newer activation already replaced this one.
        if let Stage::Delayed(handle) | Stage::Active(handle) = &*stage
            && Arc::ptr_eq(handle, &self.close_handle)
        {
            *stage = Stage::Idle;
        }
    }
}

/// A capture that panicked must not stop later ones.
fn lock<T>(mutex: &Mutex<T>) -> MutexGuard<'_, T> {
    mutex.lock().unwrap_or_else(PoisonError::into_inner)
}

#[cfg(test)]
mod tests {
    use std::sync::mpsc;
    use std::time::Duration;

    use super::*;

    fn cancelled(handle: &CloseHandle) -> bool {
        handle.load(Ordering::SeqCst)
    }

    /// Whether the activation got as far as capturing.
    fn runs(activation: Activation) -> bool {
        let mut ran = false;
        activation
            .run(|_| {
                ran = true;
                Ok(())
            })
            .unwrap();
        ran
    }

    #[test]
    fn shortcut_during_capture_cancels_it_and_the_next_one_starts_fresh() {
        let overlays = Overlays::default();
        overlays
            .toggle()
            .unwrap()
            .run(|handle| {
                assert!(!cancelled(&handle));
                assert!(overlays.toggle().is_none());
                assert!(cancelled(&handle));

                // The cancelled capture is still winding down.
                let next = overlays.toggle().unwrap();
                assert!(!cancelled(&next.close_handle));
                assert!(cancelled(&handle));
                Ok(())
            })
            .unwrap();
        assert!(runs(overlays.toggle().unwrap()));
    }

    #[test]
    fn shortcut_before_the_capture_thread_runs_cancels_it() {
        let overlays = Overlays::default();
        let activation = overlays.toggle().unwrap();
        assert!(overlays.toggle().is_none());
        assert!(!runs(activation));
    }

    #[test]
    fn log_close_during_capture_cancels_it() {
        let overlays = Overlays::default();
        overlays
            .toggle()
            .unwrap()
            .run(|handle| {
                overlays.close();
                assert!(cancelled(&handle));
                Ok(())
            })
            .unwrap();
        assert!(runs(overlays.toggle().unwrap()));
    }

    #[test]
    fn log_close_while_idle_does_not_affect_the_next_capture() {
        let overlays = Overlays::default();
        overlays.close();
        assert!(runs(overlays.toggle().unwrap()));
        overlays.close();
        assert!(runs(overlays.schedule().unwrap()));
    }

    #[test]
    fn automatic_trigger_runs_after_an_undisturbed_delay() {
        let overlays = Overlays::default();
        overlays
            .schedule()
            .unwrap()
            .run(|handle| {
                assert!(!cancelled(&handle));
                assert!(overlays.toggle().is_none(), "the shortcut closes it");
                assert!(cancelled(&handle));
                Ok(())
            })
            .unwrap();
    }

    #[test]
    fn log_close_during_the_delay_drops_the_automatic_trigger() {
        let overlays = Overlays::default();
        let automatic = overlays.schedule().unwrap();
        overlays.close();
        assert!(!runs(automatic));
        assert!(runs(overlays.schedule().unwrap()), "next cycle still works");
    }

    #[test]
    fn manual_actions_during_the_delay_drop_the_automatic_trigger() {
        let overlays = Overlays::default();
        let automatic = overlays.schedule().unwrap();
        overlays
            .toggle()
            .unwrap()
            .run(|handle| {
                assert!(!runs(automatic));
                assert!(!cancelled(&handle), "the manual overlay stays open");
                Ok(())
            })
            .unwrap();

        // Also when the user has already closed the overlay again.
        let automatic = overlays.schedule().unwrap();
        let manual = overlays.toggle().unwrap();
        assert!(overlays.toggle().is_none());
        assert!(!runs(automatic));
        assert!(!runs(manual));
        assert!(runs(overlays.toggle().unwrap()));
    }

    #[test]
    fn automatic_trigger_leaves_an_active_overlay_alone() {
        let overlays = Overlays::default();
        overlays
            .toggle()
            .unwrap()
            .run(|handle| {
                assert!(overlays.schedule().is_none());
                assert!(!cancelled(&handle));
                Ok(())
            })
            .unwrap();
    }

    #[test]
    fn repeated_automatic_triggers_run_once() {
        let overlays = Overlays::default();
        let first = overlays.schedule().unwrap();
        let second = overlays.schedule().unwrap();
        assert!(!runs(first));
        assert!(runs(second));
    }

    #[test]
    fn state_recovers_after_errors_and_panics() {
        let overlays = Overlays::default();
        let result = overlays
            .toggle()
            .unwrap()
            .run(|_| anyhow::bail!("screenshot failed"));
        assert!(result.is_err());
        assert!(runs(overlays.toggle().unwrap()));

        for trigger in [Overlays::toggle, Overlays::schedule] {
            let activation = trigger(&overlays).unwrap();
            let thread = std::thread::spawn(move || activation.run(|_| panic!("OCR failed")));
            assert!(thread.join().is_err());
            assert!(runs(trigger(&overlays).unwrap()));
        }
    }

    #[test]
    fn overlays_never_overlap() {
        let overlays = Overlays::default();
        let (started_tx, started_rx) = mpsc::channel();
        let (finish_tx, finish_rx) = mpsc::channel::<()>();
        let first = overlays.toggle().unwrap();
        let first = std::thread::spawn({
            let started = started_tx.clone();
            move || {
                first.run(|_| {
                    started.send("first").unwrap();
                    Ok(finish_rx.recv()?)
                })
            }
        });
        assert_eq!(started_rx.recv().unwrap(), "first");

        assert!(overlays.toggle().is_none());
        let second = overlays.toggle().unwrap();
        let second = std::thread::spawn(move || {
            second.run(|handle| {
                assert!(!cancelled(&handle));
                started_tx.send("second").unwrap();
                Ok(())
            })
        });
        assert!(started_rx.recv_timeout(Duration::from_millis(50)).is_err());

        finish_tx.send(()).unwrap();
        first.join().unwrap().unwrap();
        assert_eq!(started_rx.recv().unwrap(), "second");
        second.join().unwrap().unwrap();
        assert!(runs(overlays.toggle().unwrap()));
    }
}
