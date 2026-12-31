use gpui::{BackgroundExecutor, WindowBounds};
use std::{
    fs,
    io::{self, Read, Write},
    path::Path,
    sync::{Arc, Mutex},
    time::{Duration, Instant},
};

pub(super) const MIN_WIDTH: f32 = 920.;
pub(super) const MIN_HEIGHT: f32 = 600.;
const QUIET: Duration = Duration::from_millis(250);
type Geometry = ([f32; 4], bool);

pub(super) fn load(dir: &Path) -> Option<Geometry> {
    let mut buf = [0; 512];
    let mut file = fs::File::open(dir.join("window.json")).ok()?;
    let len = usize::try_from(file.metadata().ok()?.len()).ok()?;
    let bytes = buf.get_mut(..len)?;
    file.read_exact(bytes).ok()?;
    serde_json::from_slice(bytes).ok()
}

fn save(dir: &Path, geometry: Geometry) -> io::Result<()> {
    fs::create_dir_all(dir)?;
    let mut tmp = tempfile::NamedTempFile::new_in(dir)?;
    tmp.write_all(&serde_json::to_vec(&geometry)?)?;
    tmp.persist(dir.join("window.json"))?;
    Ok(())
}

#[derive(Default)]
struct Pending {
    latest: Option<Geometry>,
    changed: Option<Instant>,
}

impl Pending {
    // Only the first change in a burst needs to schedule a task.
    fn observe(&mut self, geometry: Geometry, now: Instant) -> bool {
        let ([x, y, w, h], _) = geometry;
        // Allow DPI rounding at the minimum size. Ignore minimized Win32 bounds.
        if w < MIN_WIDTH - 2.
            || h < MIN_HEIGHT - 2.
            || x <= -30000.
            || y <= -30000.
            || self.latest == Some(geometry)
        {
            return false;
        }
        self.latest = Some(geometry);
        self.changed.replace(now).is_none()
    }

    fn flush(&mut self, dir: &Path) {
        if self.changed.take().is_some() {
            if let Some(state) = self.latest {
                if save(dir, state).is_err() {
                    self.latest = None;
                    crate::native::log("DASH: failed to save window bounds");
                }
            }
        }
    }
}

#[derive(Default)]
pub(super) struct Recorder(Arc<Mutex<Pending>>);

impl Recorder {
    pub(super) fn observe(&self, bounds: WindowBounds, bg: &BackgroundExecutor) {
        let max = matches!(bounds, WindowBounds::Maximized(_));
        let (WindowBounds::Windowed(r) | WindowBounds::Maximized(r)) = bounds else {
            return;
        };
        let geometry = (
            [
                r.origin.x.into(),
                r.origin.y.into(),
                r.size.width.into(),
                r.size.height.into(),
            ],
            max,
        );
        if !self.0.lock().unwrap().observe(geometry, Instant::now()) {
            return;
        }
        let pending = self.0.clone();
        let timer = bg.clone();
        bg.spawn(async move {
            let mut delay = QUIET;
            loop {
                timer.timer(delay).await;
                let mut state = pending.lock().unwrap();
                let Some(last) = state.changed else { return };
                delay = QUIET.saturating_sub(last.elapsed());
                if delay.is_zero() {
                    state.flush(&crate::library::data_path());
                    return;
                }
            }
        })
        .detach();
    }
}

impl Drop for Recorder {
    fn drop(&mut self) {
        // The window can close before the timer fires.
        self.0.lock().unwrap().flush(&crate::library::data_path());
    }
}

#[test]
fn drag_schedules_one_write_and_close_keeps_the_latest_restorable_bounds() {
    let dir = tempfile::tempdir().unwrap();
    let mut state = Pending::default();
    let now = Instant::now();
    let first = ([0., 0., MIN_WIDTH, MIN_HEIGHT], false);
    let last = ([-1120., 21., 1100., 710.], true);
    assert!(state.observe(first, now));
    for x in 1..300 {
        assert!(!state.observe(([x as f32, 0., MIN_WIDTH, MIN_HEIGHT], false), now));
    }
    assert!(!state.observe(last, now));
    assert!(!state.observe(([-32000., -32000., 1200., 700.], false), now));
    assert!(!state.observe(([0., 0., 0., 0.], false), now));
    assert!(load(dir.path()).is_none());
    state.flush(dir.path());
    assert_eq!(load(dir.path()), Some(last));
    assert!(!state.observe(last, now));
    assert!(state.observe(first, now));
    state.flush(dir.path());
    assert_eq!(load(dir.path()), Some(first));
    fs::write(dir.path().join("window.json"), [0; 513]).unwrap();
    assert!(load(dir.path()).is_none());
}
