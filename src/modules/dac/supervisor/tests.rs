use super::super::device::FakeHost;
use super::*;
use cpal::SupportedBufferSize;
use std::sync::atomic::AtomicU64;

fn range(channels: u16, min: u32, max: u32, format: SampleFormat) -> SupportedStreamConfigRange {
    SupportedStreamConfigRange::new(channels, min, max, SupportedBufferSize::Unknown, format)
}

fn default_config() -> SupportedStreamConfig {
    SupportedStreamConfig::new(2, 44_100, SupportedBufferSize::Unknown, SampleFormat::F32)
}

#[test]
fn backoff_doubles_up_to_the_cap_and_resets() {
    let mut backoff = Backoff::default();
    assert!(backoff.is_first_failure());
    let delays: Vec<_> = (0..7).map(|_| backoff.failed()).collect();
    assert_eq!(delays[0], Duration::from_millis(100));
    assert_eq!(delays[1], Duration::from_millis(200));
    assert_eq!(delays[4], Duration::from_millis(1600));
    assert_eq!(delays[5], MAX_RETRY);
    assert_eq!(delays[6], MAX_RETRY);
    assert!(!backoff.is_first_failure());

    backoff.reset();
    assert_eq!(backoff.failed(), FIRST_RETRY);
}

#[test]
fn backoff_never_overflows() {
    let mut backoff = Backoff { failures: u32::MAX };
    assert_eq!(backoff.failed(), MAX_RETRY);
}

#[test]
fn rebuild_config_prefers_the_default_format_and_channels() {
    let ranges = vec![
        range(1, 8_000, 96_000, SampleFormat::F32),
        range(2, 8_000, 96_000, SampleFormat::I16),
        range(2, 8_000, 96_000, SampleFormat::F32),
    ];
    let config = config_at_rate(&default_config(), ranges, 48_000).unwrap();
    assert_eq!(config.sample_rate(), 48_000);
    assert_eq!(config.channels(), 2);
    assert_eq!(config.sample_format(), SampleFormat::F32);
}

#[test]
fn rebuild_config_falls_back_to_matching_channels_then_anything() {
    let ranges = vec![
        range(1, 8_000, 96_000, SampleFormat::F32),
        range(2, 8_000, 96_000, SampleFormat::I16),
    ];
    let config = config_at_rate(&default_config(), ranges, 48_000).unwrap();
    assert_eq!(config.channels(), 2);
    assert_eq!(config.sample_format(), SampleFormat::I16);

    let ranges = vec![range(6, 8_000, 96_000, SampleFormat::I32)];
    let config = config_at_rate(&default_config(), ranges, 48_000).unwrap();
    assert_eq!(config.channels(), 6);
}

#[test]
fn rebuild_config_refuses_a_rate_no_range_supports() {
    let ranges = vec![range(2, 44_100, 44_100, SampleFormat::F32)];
    assert!(config_at_rate(&default_config(), ranges, 48_000).is_none());
}

#[test]
fn only_stopping_errors_request_a_rebuild() {
    use super::super::StreamErrorKind;
    assert!(StreamErrorKind::DeviceNotAvailable.stops_stream());
    assert!(StreamErrorKind::StreamInvalidated.stops_stream());
    assert!(!StreamErrorKind::DeviceChanged.stops_stream());
    assert!(!StreamErrorKind::RealtimeDenied.stops_stream());
    assert!(!StreamErrorKind::Other.stops_stream());
}

fn test_shared() -> Arc<Shared> {
    Arc::new(Shared {
        render: Mutex::new(Box::new(|_: &mut [f32], _: &mut [f32]| {})),
        diagnostics: Arc::new(AudioDiagnostics::new()),
        sample_rate: 48_000,
        device_name: None,
        log_missed_deadlines: false,
        rebuild_requested: AtomicBool::new(false),
        shutdown: AtomicBool::new(false),
        supervisor: OnceLock::new(),
    })
}

/// `supervise` on its own thread with a fake opener, past its first open.
/// Dropped, it stops, so a failed assertion cannot leave it running.
struct Running {
    shared: Arc<Shared>,
    exited: mpsc::Receiver<()>,
}

impl Running {
    fn start(
        shared: &Arc<Shared>,
        open: impl FnMut(&Arc<Shared>) -> Result<(), Box<dyn std::error::Error>> + Send + 'static,
    ) -> Self {
        Self::start_waiting(shared, open, park_for)
    }

    fn start_waiting(
        shared: &Arc<Shared>,
        open: impl FnMut(&Arc<Shared>) -> Result<(), Box<dyn std::error::Error>> + Send + 'static,
        wait: impl FnMut(Option<Duration>) + Send + 'static,
    ) -> Self {
        let (ready_tx, ready_rx) = mpsc::sync_channel(1);
        let (exited_tx, exited) = mpsc::channel();
        let thread_shared = shared.clone();
        thread::spawn(move || {
            supervise(thread_shared, ready_tx, open, wait);
            let _ = exited_tx.send(());
        });
        ready_rx.recv().unwrap().unwrap();
        Self {
            shared: shared.clone(),
            exited,
        }
    }

    fn stop(&self) {
        self.shared.shutdown.store(true, Ordering::Release);
        self.shared.wake();
    }

    fn exits_within(&self, limit: Duration) -> bool {
        self.exited.recv_timeout(limit).is_ok()
    }
}

impl Drop for Running {
    fn drop(&mut self) {
        self.stop();
    }
}

/// Longer than any retry waits: something that has not happened by then
/// never will.
const LIMIT: Duration = Duration::from_secs(10);

/// `stop()` lands while a rebuild is inside cpal, whose own parking eats
/// the wake. The supervisor must still exit instead of sleeping forever.
#[test]
fn stop_during_a_rebuild_is_not_lost() {
    let shared = test_shared();
    let mut opens = 0;
    let running = Running::start(&shared, move |shared| {
        opens += 1;
        if opens == 2 {
            // Like `Supervisor::stop` arriving mid-rebuild...
            shared.shutdown.store(true, Ordering::Release);
            shared.wake();
            // ...and cpal parking internally, consuming that wake.
            thread::park();
        }
        Ok(())
    });
    shared.request_rebuild();
    assert!(running.exits_within(LIMIT), "hung after a stop mid-rebuild");
}

/// A rebuild requested while another rebuild is inside cpal still runs.
#[test]
fn a_rebuild_requested_mid_rebuild_is_not_lost() {
    let shared = test_shared();
    let (opened_tx, opened) = mpsc::channel();
    let mut opens = 0;
    let running = Running::start(&shared, move |shared| {
        opens += 1;
        if opens == 2 {
            shared.request_rebuild();
            thread::park();
        }
        let _ = opened_tx.send(());
        Ok(())
    });
    shared.request_rebuild();
    for open in 1..=3 {
        assert!(opened.recv_timeout(LIMIT).is_ok(), "open {open} never ran");
    }
    running.stop();
    assert!(running.exits_within(LIMIT));
    assert_eq!(shared.diagnostics.snapshot().stream_restart_count, 2);
}

/// Stopping while retrying for a device wakes the thread: here the retry is
/// an hour away.
#[test]
fn stop_while_waiting_for_a_device_does_not_wait_out_the_retry() {
    let shared = test_shared();
    let mut first = true;
    let open = move |_: &Arc<Shared>| match std::mem::take(&mut first) {
        true => Ok(()),
        false => Err("no output device".into()),
    };
    // Told once the flags are read for the last time before the park, so the
    // stop has only its wake to be heard by.
    let (retrying_tx, retrying) = mpsc::channel();
    let running = Running::start_waiting(&shared, open, move |delay| {
        if delay.is_some() {
            let _ = retrying_tx.send(());
        }
        park_for(delay.map(|_| Duration::from_secs(3600)));
    });
    shared.request_rebuild();
    retrying.recv_timeout(LIMIT).expect("a retry");
    running.stop();
    assert!(running.exits_within(LIMIT), "waited out the retry");
}

/// Exercises a real rebuild on the machine's default output, or on the device
/// `FUGUE_OUTPUT_DEVICE` names. Plays silence. Run with `cargo test --
/// --ignored` on a machine with audio; set `FUGUE_OUTPUT_DEVICE` to a
/// loopback device (e.g. "BlackHole 16ch") to keep it off the speakers.
#[test]
#[ignore = "needs an audio output device"]
fn a_requested_rebuild_keeps_the_same_render_function_playing() {
    let sample_rate = super::super::default_sample_rate().expect("an output device");
    let diagnostics = Arc::new(AudioDiagnostics::new());
    let rendered = Arc::new(AtomicU64::new(0));
    let counter = rendered.clone();
    let render: BlockRenderFn = Box::new(move |left, right| {
        counter.fetch_add(left.len() as u64, Ordering::Relaxed);
        left.fill(0.0);
        right.fill(0.0);
    });
    let device_name = super::super::device::requested_output_device();
    let mut supervisor =
        Supervisor::start(render, diagnostics.clone(), sample_rate, device_name, false).unwrap();

    thread::sleep(Duration::from_millis(300));
    let before = rendered.load(Ordering::Relaxed);
    assert!(before > 0, "the first stream rendered nothing");

    supervisor.shared.request_rebuild();
    thread::sleep(Duration::from_millis(500));

    let snapshot = diagnostics.snapshot();
    assert_eq!(snapshot.stream_restart_count, 1);
    assert!(
        rendered.load(Ordering::Relaxed) > before,
        "no audio after the rebuild"
    );
    assert!(snapshot.last_callback_age_ms.unwrap() < 100.0);

    supervisor.stop();
    let stopped_at = rendered.load(Ordering::Relaxed);
    thread::sleep(Duration::from_millis(100));
    assert_eq!(
        rendered.load(Ordering::Relaxed),
        stopped_at,
        "audio after stop"
    );
}

/// A named device that goes away is waited for, never replaced by the
/// default output that is still there, and is used again once it returns.
/// Every open goes through `stream_device`, the routing `open_stream` uses.
#[test]
fn a_missing_named_device_is_retried_never_replaced_by_the_default() {
    const NAMED: &str = "Loopback";
    const DEFAULT: &str = "Speakers";
    let mut shared = test_shared();
    Arc::get_mut(&mut shared).unwrap().device_name = Some(NAMED.into());
    let host = Arc::new(FakeHost::new(DEFAULT, &[DEFAULT, NAMED]));
    // The device each open chose, or `None` for an open that was refused.
    let (chosen_tx, chosen) = mpsc::channel();
    let open_host = host.clone();
    let _running = Running::start(&shared, move |shared| {
        let choice = stream_device(&*open_host, shared);
        let _ = chosen_tx.send(choice.as_ref().ok().copied());
        choice.map(|_| ())
    });
    let next = || chosen.recv_timeout(LIMIT).expect("another open");
    assert_eq!(next(), Some(NAMED));

    host.set_devices(&[DEFAULT]);
    shared.request_rebuild();
    assert_eq!((next(), next()), (None, None), "retried, not replaced");

    host.set_devices(&[DEFAULT, NAMED]);
    // Opens may have been refused before the device came back.
    let reopened = std::iter::repeat_with(next).take(20).flatten().next();
    assert_eq!(reopened, Some(NAMED), "reopened once it returned");
    assert_eq!(host.default_lookups(), 0, "consulted the default output");
}
