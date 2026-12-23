//! The background threads that serve modules, one for each module id.

use std::collections::hash_map::{Entry, HashMap};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::mpsc::{self, Receiver, RecvTimeoutError, Sender};
use std::sync::{Arc, Mutex};
use std::thread::{self, JoinHandle};
use std::time::Duration;

use crate::invention::RuntimeController;

/// One worker thread for each module, reached by `Command`s. A worker stops
/// when its receiver disconnects. Dropping this tells every worker to stop
/// and waits for none.
pub(crate) struct ModuleWorkers<Command> {
    workers: Mutex<HashMap<String, Worker<Command>>>,
}

struct Worker<Command> {
    commands: Sender<Command>,
    stopped: Stopped,
    thread: JoinHandle<()>,
}

/// The controls of the module now under `module_id`, when it has a `Controls`.
/// A worker keeps those of the module it is started for: the id may be
/// another module's before the worker ends.
pub(crate) fn module_controls<Controls: Clone + 'static>(
    controller: &RuntimeController,
    module_id: &str,
) -> Option<Controls> {
    let surfaces = controller.snapshot.control_surfaces.lock().unwrap();
    let controls = surfaces.get(module_id)?.as_any()?;
    controls.downcast_ref::<Controls>().cloned()
}

/// Whether a worker has been told to stop, for one busy with something else
/// than its receiver.
#[derive(Clone, Default)]
pub(crate) struct Stopped(Arc<AtomicBool>);

impl Stopped {
    pub(crate) fn is_set(&self) -> bool {
        self.0.load(Ordering::Acquire)
    }

    pub(crate) fn set(&self) {
        self.0.store(true, Ordering::Release);
    }

    /// What `work` returns, or `None` as soon as the worker is stopped: `work`
    /// is then never started, or left to end on its own thread and its result
    /// dropped.
    pub(crate) fn or_result<T: Send + 'static>(
        &self,
        work: impl FnOnce() -> T + Send + 'static,
    ) -> Option<T> {
        if self.is_set() {
            return None;
        }
        let (finished, result) = mpsc::channel();
        let thread = thread::spawn(move || finished.send(work()));
        while !self.is_set() {
            match result.recv_timeout(Duration::from_millis(10)) {
                Ok(result) => return Some(result),
                Err(RecvTimeoutError::Timeout) => {}
                Err(RecvTimeoutError::Disconnected) => {
                    let panic = thread.join().expect_err("it sent no result");
                    std::panic::resume_unwind(panic);
                }
            }
        }
        None
    }
}

impl<Command> Default for ModuleWorkers<Command> {
    fn default() -> Self {
        Self {
            workers: Mutex::default(),
        }
    }
}

impl<Command> Drop for ModuleWorkers<Command> {
    fn drop(&mut self) {
        let workers = self.workers.get_mut();
        for worker in workers.unwrap_or_else(|held| held.into_inner()).values() {
            worker.stopped.set();
        }
    }
}

impl<Command: Send + 'static> ModuleWorkers<Command> {
    /// Starts `run` as `module_id`'s worker, once the one it replaces has
    /// ended.
    pub(crate) fn start(
        &self,
        module_id: String,
        run: impl FnOnce(Receiver<Command>, Stopped) + Send + 'static,
    ) {
        loop {
            self.stop(&module_id);
            // Another start may have taken the place meanwhile.
            if let Entry::Vacant(place) = self.workers.lock().unwrap().entry(module_id.clone()) {
                let (commands, received) = mpsc::channel();
                let stopped = Stopped::default();
                let told = stopped.clone();
                let thread = thread::spawn(move || run(received, told));
                place.insert(Worker {
                    commands,
                    stopped,
                    thread,
                });
                return;
            }
        }
    }

    /// Sends `command` to `module_id`'s worker, if it has one.
    pub(crate) fn send(&self, module_id: &str, command: Command) {
        if let Some(worker) = self.workers.lock().unwrap().get(module_id) {
            let _ = worker.commands.send(command);
        }
    }

    /// Stops `module_id`'s worker, if it has one, and waits for it to end.
    pub(crate) fn stop(&self, module_id: &str) {
        let worker = self.workers.lock().unwrap().remove(module_id);
        if let Some(Worker {
            commands,
            stopped,
            thread,
        }) = worker
        {
            stopped.set();
            drop(commands);
            let _ = thread.join();
        }
    }

    /// Stops every worker, waiting for each to end.
    pub(crate) fn stop_all(&self) {
        let module_ids: Vec<String> = self.workers.lock().unwrap().keys().cloned().collect();
        for module_id in module_ids {
            self.stop(&module_id);
        }
    }

    /// How many workers are running.
    #[cfg(test)]
    pub(crate) fn running(&self) -> usize {
        self.workers.lock().unwrap().len()
    }
}

#[cfg(test)]
mod tests {
    use std::convert::Infallible;
    use std::time::Duration;

    use super::*;
    use crate::test_support::{wait_until, WAIT_TIMEOUT};

    #[test]
    fn dropping_the_workers_tells_a_busy_one_to_stop() {
        let workers = ModuleWorkers::<Infallible>::default();
        let (ending, ended) = mpsc::channel();
        workers.start("module".to_string(), move |_, stopped| {
            // Busy with something else than its receiver.
            ending.send(wait_until(|| stopped.is_set())).unwrap();
        });
        drop(workers);
        assert_eq!(ended.recv_timeout(2 * WAIT_TIMEOUT), Ok(true));
    }

    #[test]
    fn a_worker_started_while_another_start_waits_ends_before_it_is_replaced() {
        let workers = ModuleWorkers::<Infallible>::default();
        let id = || "module".to_string();
        let (ending, ended) = mpsc::channel();
        let (release, released) = mpsc::channel::<()>();
        workers.start(id(), move |stopped, _| {
            let _ = stopped.recv();
            ending.send(()).unwrap();
            let _ = released.recv();
        });
        let (starting, started) = mpsc::channel();
        let (overlapping, overlap) = mpsc::channel();
        thread::scope(|scope| {
            // Waits for the first worker to end.
            scope.spawn(|| workers.start(id(), move |_, _| starting.send(()).unwrap()));
            ended.recv_timeout(WAIT_TIMEOUT).unwrap();
            workers.start(id(), move |stopped, _| {
                let _ = stopped.recv();
                // Long enough for a worker running beside this one to say so.
                let beside = started.recv_timeout(Duration::from_millis(200));
                overlapping.send(beside.is_ok()).unwrap();
            });
            drop(release);
        });
        assert_eq!(overlap.recv_timeout(WAIT_TIMEOUT), Ok(false));
        workers.stop_all();
        assert_eq!(workers.running(), 0);
    }
}
