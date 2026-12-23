//! Runs `code` modules in an embedded JavaScript engine, off the audio thread.

use std::sync::mpsc::{Receiver, RecvTimeoutError};
use std::time::Duration;

use boa_engine::property::Attribute;
use boa_engine::{js_string, Context, Source};

use crate::invention::{RuntimeController, RuntimeModuleInfo};
use crate::module_workers::{ModuleWorkers, Stopped};
use crate::ControlValue;

mod graph_api;
mod js_interop;

use graph_api::install_api;
use js_interop::{call_hook, clear_error, set_error, set_status};

/// Fastest rate the host ticks a code module, matching the control's editor
/// range. A declared `tick_rate` above this is stored as written, but the host
/// ticks at this rate instead of busy-looping.
const MAX_TICK_RATE_HZ: f32 = 1000.0;

/// Longest the host waits between ticks. A positive rate too small to name a
/// representable period (such as `1e-38`) waits this long instead of panicking.
const MAX_TICK_PERIOD: Duration = Duration::from_secs(24 * 60 * 60);

/// Period between ticks for a positive `tick_rate`, bounded to
/// `1 / MAX_TICK_RATE_HZ` through `MAX_TICK_PERIOD`.
fn tick_period(tick_rate: f32) -> Duration {
    let rate = tick_rate.min(MAX_TICK_RATE_HZ);
    Duration::try_from_secs_f32(1.0 / rate)
        .unwrap_or(MAX_TICK_PERIOD)
        .min(MAX_TICK_PERIOD)
}

/// Asks a host to call its script's `reset` hook.
struct Reset;

/// Runs one JavaScript host thread for each `code` module.
///
/// Hosts start with the invention or as a `code` module is added, and end
/// with either, so no script runs on the audio thread. Control threads only:
/// stopping a host waits for its script to return, though not for a reply it
/// is fetching.
#[derive(Default)]
pub struct ScriptManager {
    hosts: ModuleWorkers<Reset>,
}

impl ScriptManager {
    /// Starts a host for every `code` module of the running invention.
    pub fn start_all(&self, controller: RuntimeController) {
        for module in controller.snapshot.list_modules() {
            self.start_module(controller.clone(), module);
        }
    }

    /// Starts `module`'s host, or restarts it, when it is a `code` module.
    pub fn start_module(&self, controller: RuntimeController, module: RuntimeModuleInfo) {
        if module.module_type != "code" {
            return;
        }
        let RuntimeModuleInfo { id, config, .. } = module;
        self.hosts.start(id.clone(), move |commands, stopped| {
            run_host(id, config, controller, commands, stopped);
        });
    }

    /// Runs the `reset` hook of `module_id`'s script, if it has a host.
    pub fn reset_module(&self, module_id: &str) {
        self.hosts.send(module_id, Reset);
    }

    /// Stops `module_id`'s host, if it has one.
    pub fn stop_module(&self, module_id: &str) {
        self.hosts.stop(module_id);
    }

    /// Stops every host.
    pub fn stop_all(&self) {
        self.hosts.stop_all();
    }

    /// How many script hosts are running.
    #[cfg(test)]
    pub(crate) fn running(&self) -> usize {
        self.hosts.running()
    }
}

/// Serves one `code` module: starts its script, then ticks it at its
/// `tick_rate` until `commands` disconnects.
fn run_host(
    module_id: String,
    config: serde_json::Value,
    controller: RuntimeController,
    commands: Receiver<Reset>,
    stopped: Stopped,
) {
    set_status(&controller, &module_id, "starting");
    clear_error(&controller, &module_id);

    let mut context = Context::default();
    if let Err(err) = start_script(&module_id, &config, &controller, &stopped, &mut context) {
        match stopped.is_set() {
            true => set_status(&controller, &module_id, "stopped"),
            false => set_error(&controller, &module_id, &err),
        }
        return;
    }
    set_status(&controller, &module_id, "running");

    loop {
        let enabled = matches!(
            controller.snapshot.get_control(&module_id, "enabled"),
            Ok(ControlValue::Bool(true))
        );
        let tick_rate = match controller.snapshot.get_control(&module_id, "tick_rate") {
            Ok(ControlValue::Number(value)) => value.max(0.0),
            _ => 0.0,
        };
        let ticking = enabled && tick_rate > 0.0;
        let timeout = if ticking {
            tick_period(tick_rate)
        } else {
            Duration::from_millis(250)
        };

        let hook = match commands.recv_timeout(timeout) {
            Ok(Reset) => {
                clear_error(&controller, &module_id);
                "reset"
            }
            Err(RecvTimeoutError::Timeout) if ticking => "tick",
            Err(RecvTimeoutError::Timeout) => continue,
            Err(RecvTimeoutError::Disconnected) => {
                set_status(&controller, &module_id, "stopped");
                return;
            }
        };
        match call_hook(hook, &mut context) {
            Err(err) if !stopped.is_set() => set_error(&controller, &module_id, &err),
            _ => {}
        }
    }
}

/// Evaluates the configured script and calls its entrypoint, or `init` when
/// it does not define the one named.
fn start_script(
    module_id: &str,
    config: &serde_json::Value,
    controller: &RuntimeController,
    stopped: &Stopped,
    context: &mut Context,
) -> Result<(), String> {
    install_api(module_id, controller, stopped, context)?;

    let text = |key: &str| config.get(key).and_then(|value| value.as_str());
    let script = text("script").unwrap_or_default();
    let entrypoint = text("entrypoint").unwrap_or("init");
    context
        .eval(Source::from_bytes(script.as_bytes()))
        .and_then(|result| {
            let name = js_string!("__fugue_result");
            context.register_global_property(name, result, Attribute::all())
        })
        .map_err(|err| err.to_string())?;

    if !call_hook(entrypoint, context)? && entrypoint != "init" {
        call_hook("init", context)?;
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn tick_period_follows_the_rate_within_bounds() {
        assert_eq!(tick_period(4.0), Duration::from_millis(250));
        assert_eq!(tick_period(MAX_TICK_RATE_HZ), Duration::from_millis(1));
    }

    #[test]
    fn tiny_tick_rate_waits_the_longest_period_instead_of_panicking() {
        assert_eq!(tick_period(1e-38), MAX_TICK_PERIOD);
        assert_eq!(tick_period(f32::MIN_POSITIVE), MAX_TICK_PERIOD);
        assert_eq!(tick_period(1e-9), MAX_TICK_PERIOD);
    }

    #[test]
    fn huge_tick_rate_ticks_no_faster_than_the_maximum_rate() {
        let fastest = Duration::from_secs_f32(1.0 / MAX_TICK_RATE_HZ);
        assert_eq!(tick_period(1e9), fastest);
        assert_eq!(tick_period(f32::MAX), fastest);
        assert_eq!(tick_period(f32::INFINITY), fastest);
    }
}
