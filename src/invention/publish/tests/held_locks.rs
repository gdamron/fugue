//! A block renders while another thread holds every lock a control thread
//! takes on the live graph, and the harness that shows it. A declared
//! module keeps no lock of its own: its surface's route lock is never
//! reachable from the graph.

use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::mpsc;
use std::thread;

use super::module_writes::{REVERB, SEQUENCER};
use super::*;
use crate::ControlValue;

/// How long control-side locks are held against a block expected to take
/// none: longer than any scheduling delay, since it bounds only a failure.
pub(super) const HELD: Duration = Duration::from_secs(30);

/// One block, counted as [`counted_block`] does, rendered while another
/// thread holds every lock a control thread takes on the live graph, and
/// the locks `hold` takes (and returns the guards of), such as a module's
/// own control-side lock. A block that waits for one of them is refused.
pub(super) fn block_while_held<G>(
    rig: &mut Rig,
    hold: impl FnOnce() -> G + Send,
) -> Result<(usize, usize), &'static str> {
    let graph = &mut rig.graph;
    let mut left = [0.0f32; 64];
    let mut right = [0.0f32; 64];
    let render = || allocator_events(|| graph.process_block(&mut left, &mut right));
    let ((), allocs, frees) = while_held(&rig.live, HELD, hold, render)?;
    Ok((allocs, frees))
}

/// Whether a block waits for a lock `hold` takes, or one of the live
/// graph's. Such a block waits however briefly the locks are held.
pub(super) fn waits_for<G>(rig: &mut Rig, hold: impl FnOnce() -> G + Send) -> bool {
    let graph = &mut rig.graph;
    let render = || graph.process_block(&mut [0.0; 64], &mut [0.0; 64]);
    while_held(&rig.live, Duration::from_millis(50), hold, render).is_err()
}

/// What `render` returns, run while another thread holds every lock a
/// control thread takes on `live`, and the locks `hold` takes, until it
/// finishes or `bound` passes: refused then, as it waited for one of them.
pub(super) fn while_held<G, T>(
    live: &LiveGraph,
    bound: Duration,
    hold: impl FnOnce() -> G + Send,
    render: impl FnOnce() -> T,
) -> Result<T, &'static str> {
    let (publisher, pending, state) = (&live.publisher, &live.pending, &live.state);
    let (surfaces, ports, taps) = (&live.control_surfaces, &live.module_ports, &live.taps);
    let released = AtomicBool::new(false);
    let (held, holding) = mpsc::channel();
    let (done, finished) = mpsc::channel::<()>();
    thread::scope(|scope| {
        // Moved in, so a `render` that panics releases the locks at once.
        let done = done;
        let released = &released;
        scope.spawn(move || {
            let graph_locks = (
                publisher.lock().unwrap(),
                pending.lock().unwrap(),
                state.lock().unwrap(),
                surfaces.lock().unwrap(),
                ports.lock().unwrap(),
                taps.hold(),
            );
            let locks = hold();
            held.send(()).unwrap();
            let _ = finished.recv_timeout(bound);
            released.store(true, Ordering::SeqCst);
            drop((graph_locks, locks));
        });
        holding.recv().unwrap();
        let rendered = render();
        let waited = released.load(Ordering::SeqCst);
        let _ = done.send(());
        match waited {
            true => Err("the block waited for a lock"),
            false => Ok(rendered),
        }
    })
}

/// A module that runs `0` every block: by default it locks a mutex, as a
/// module sharing state with control threads under a lock does.
#[derive(Clone)]
pub(super) struct LockingFactory(pub(super) Arc<dyn Fn() + Send + Sync>);

impl LockingFactory {
    fn locking(lock: Arc<Mutex<()>>) -> Self {
        Self(Arc::new(move || drop(lock.lock().unwrap())))
    }
}

struct Locking(Arc<dyn Fn() + Send + Sync>, [f32; crate::MAX_BLOCK]);

impl crate::ModuleFactory for LockingFactory {
    fn type_id(&self) -> &'static str {
        "locking"
    }

    fn build(
        &self,
        _sample_rate: u32,
        _config: &serde_json::Value,
    ) -> Result<crate::ModuleBuildResult, Box<dyn std::error::Error>> {
        let module = Locking(self.0.clone(), [0.0; crate::MAX_BLOCK]);
        Ok(crate::ModuleBuildResult {
            module: crate::GraphModule::Module(Box::new(module)),
            handles: Vec::new(),
            control_surface: None,
            sink: None,
        })
    }
}

impl crate::Module for Locking {
    fn name(&self) -> &str {
        "Locking"
    }

    fn process(&mut self, _frames: usize) -> bool {
        (self.0)();
        true
    }

    fn inputs(&self) -> &[&str] {
        &[]
    }

    fn outputs(&self) -> &[&str] {
        &["audio"]
    }

    fn input_block_mut(&mut self, _index: usize) -> &mut [f32] {
        &mut self.1
    }

    fn output_block(&self, _index: usize) -> &[f32] {
        &self.1
    }

    fn set_input(&mut self, port: &str, _value: f32) -> Result<(), String> {
        Err(format!("no input '{port}'"))
    }

    fn get_output(&self, _port: &str) -> Result<f32, String> {
        Ok(0.0)
    }
}

/// Adds a [`LockingFactory`] module running `each_block` to the rig.
pub(super) fn add_locking(rig: &mut Rig, each_block: LockingFactory) {
    rig.registry.register(each_block);
    rig.adopt_registry();
    let module = rig.build("locking", "locking", serde_json::json!({}));
    rig.live
        .edit(|change| {
            change.upsert("locking", module);
            Ok(())
        })
        .unwrap();
    rig.render(1);
}

#[test]
fn a_block_that_takes_a_held_lock_is_caught() {
    let lock = Arc::new(Mutex::new(()));
    let mut rig = Rig::new(REVERB);
    add_locking(&mut rig, LockingFactory::locking(lock.clone()));

    assert!(block_while_held(&mut rig, || ()).is_ok());
    assert!(waits_for(&mut rig, || lock.lock().unwrap()));
}

#[test]
fn a_reverb_block_renders_while_the_control_locks_are_held() {
    let mut rig = Rig::new(REVERB);
    schedule(
        &mut rig,
        serde_json::json!({ "schedule": [
            { "at_step": 0, "module": "verb", "control": "decay", "value": 1.0, "ramp_steps": 4 }
        ]}),
    );
    write(&rig, "verb", "damping", 0.9.into());
    rig.live.write_input("sched", "clock", 1.0).unwrap();

    assert_eq!(block_while_held(&mut rig, || ()), Ok((0, 0)));
    assert_eq!(read(&rig, "verb", "damping"), 0.9.into());
    let ControlValue::Number(decay) = read(&rig, "verb", "decay") else {
        panic!("a number");
    };
    assert!(decay > 0.5, "{decay}");
}

#[test]
fn a_step_sequencer_block_renders_while_the_control_locks_are_held() {
    let mut rig = Rig::new(SEQUENCER);
    schedule(
        &mut rig,
        serde_json::json!({ "schedule": [
            { "at_step": 0, "module": "seq", "control": "gate_length", "value": 1.0, "ramp_steps": 4 }
        ]}),
    );
    write(&rig, "seq", "root_note", 50.0.into());
    rig.live.write_input("sched", "clock", 1.0).unwrap();

    assert_eq!(block_while_held(&mut rig, || ()), Ok((0, 0)));
    assert_eq!(read(&rig, "seq", "root_note"), 50.0.into());
}
