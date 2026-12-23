//! The background threads that serve modules, one for each module id.

use std::collections::HashMap;
use std::sync::mpsc::{self, Receiver, Sender};
use std::sync::Mutex;
use std::thread::{self, JoinHandle};

/// One worker thread for each module, reached by `Command`s. A worker stops
/// when its receiver disconnects.
pub(crate) struct ModuleWorkers<Command> {
    workers: Mutex<HashMap<String, Worker<Command>>>,
}

struct Worker<Command> {
    commands: Sender<Command>,
    thread: JoinHandle<()>,
}

impl<Command> Default for ModuleWorkers<Command> {
    fn default() -> Self {
        Self {
            workers: Mutex::default(),
        }
    }
}

impl<Command: Send + 'static> ModuleWorkers<Command> {
    /// Starts `run` as `module_id`'s worker, once the one it replaces has
    /// ended.
    pub(crate) fn start(
        &self,
        module_id: String,
        run: impl FnOnce(Receiver<Command>) + Send + 'static,
    ) {
        self.stop(&module_id);
        let (commands, received) = mpsc::channel();
        let thread = thread::spawn(move || run(received));
        let worker = Worker { commands, thread };
        self.workers.lock().unwrap().insert(module_id, worker);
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
        if let Some(Worker { commands, thread }) = worker {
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
