//! The system clipboard and primary selection through `ext-data-control-v1`
//! on a Wayland connection of Glyph's own; `winit` does not share its
//! connection, and data-control needs no window focus or serial.

#[cfg(test)]
mod fake;
#[cfg(test)]
mod tests;

use std::fmt;
use std::fs::File;
use std::io::{self, Read, Write};
use std::os::fd::{AsFd, OwnedFd};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex, MutexGuard, PoisonError};
use std::thread::{self, JoinHandle};
use std::time::Duration;

use glyph_editor::{ClipText, PasteError, SelectionTarget, WHOLE_FILE_LIMIT};
use log::{debug, warn};
use wayland_client::backend::WaylandError;
use wayland_client::globals::{GlobalListContents, registry_queue_init};
use wayland_client::protocol::{wl_callback, wl_registry, wl_seat};
use wayland_client::{Connection, Dispatch, EventQueue, Proxy, QueueHandle, event_created_child};
use wayland_protocols::ext::data_control::v1::client::ext_data_control_device_v1::{
    self, ExtDataControlDeviceV1,
};
use wayland_protocols::ext::data_control::v1::client::ext_data_control_manager_v1::ExtDataControlManagerV1;
use wayland_protocols::ext::data_control::v1::client::ext_data_control_offer_v1::{
    self, ExtDataControlOfferV1,
};
use wayland_protocols::ext::data_control::v1::client::ext_data_control_source_v1::{
    self, ExtDataControlSourceV1,
};

use crate::workers::{self, Spawner};

/// What Glyph offers, and accepts in this order: the types `wl-copy` uses
/// for text.
pub(crate) const MIME_TYPES: [&str; 3] = ["text/plain;charset=utf-8", "UTF8_STRING", "text/plain"];

/// How long input waits for a paste.
pub(crate) const PASTE_TIMEOUT: Duration = Duration::from_secs(2);

const FLUSH_RETRY: Duration = Duration::from_millis(10);
const FLUSH_TRIES: u32 = 200;

#[derive(Debug)]
pub(crate) enum ClipboardEvent {
    Pasted {
        seq: u64,
        target: SelectionTarget,
        result: Result<String, PasteError>,
    },
    /// Another app took the selection.
    Lost(SelectionTarget),
    /// The connection ended; the system clipboard is gone.
    Disconnected,
}

/// Where the clipboard reports to and runs its blocking jobs.
pub(crate) trait Sink: Send + Sync + 'static {
    fn report(&self, event: ClipboardEvent);

    /// # Errors
    ///
    /// When the job cannot be started.
    fn run(&self, job: Box<dyn FnOnce() + Send>) -> Result<(), String>;
}

impl<T: From<ClipboardEvent> + Send + 'static> Sink for Spawner<T> {
    fn report(&self, event: ClipboardEvent) {
        self.deliver(T::from(event));
    }

    fn run(&self, job: Box<dyn FnOnce() + Send>) -> Result<(), String> {
        workers::detached(job)
    }
}

/// The client; without a connection or data-control, `+` and `*` stay
/// inside Glyph.
pub(crate) struct Clipboard {
    inner: Option<Inner>,
}

struct Inner {
    conn: Connection,
    qh: QueueHandle<State>,
    manager: ExtDataControlManagerV1,
    device: ExtDataControlDeviceV1,
    shared: Arc<Mutex<Shared>>,
    sink: Arc<dyn Sink>,
    stop: Arc<AtomicBool>,
    thread: Option<JoinHandle<()>>,
}

/// What the dispatch thread and the UI thread both see.
#[derive(Default)]
struct Shared {
    offers: [Option<ExtDataControlOfferV1>; 2],
    owned: [Option<ExtDataControlSourceV1>; 2],
    lost: bool,
}

struct State {
    shared: Arc<Mutex<Shared>>,
    sink: Arc<dyn Sink>,
}

struct SourceData {
    target: SelectionTarget,
    text: ClipText,
}

type OfferMimes = Mutex<Vec<String>>;

const fn index(target: SelectionTarget) -> usize {
    match target {
        SelectionTarget::Clipboard => 0,
        SelectionTarget::Primary => 1,
    }
}

fn lock<T>(mutex: &Mutex<T>) -> MutexGuard<'_, T> {
    mutex.lock().unwrap_or_else(PoisonError::into_inner)
}

impl Clipboard {
    pub(crate) const fn unavailable() -> Self {
        Self { inner: None }
    }

    /// Binds the seat and the data-control manager on `conn` and starts
    /// the `glyph-clipboard` thread that dispatches its events.
    ///
    /// # Errors
    ///
    /// When the compositor has no seat or no data-control, or the
    /// connection fails.
    pub(crate) fn connect(conn: Connection, sink: Arc<dyn Sink>) -> Result<Self, String> {
        let (globals, mut queue) = registry_queue_init::<State>(&conn)
            .map_err(|e| format!("cannot read the Wayland globals: {e}"))?;
        let qh = queue.handle();
        let seat: wl_seat::WlSeat = globals
            .bind(&qh, 1..=1, ())
            .map_err(|_| "the compositor has no seat".to_owned())?;
        let manager: ExtDataControlManagerV1 = globals
            .bind(&qh, 1..=1, ())
            .map_err(|_| "the compositor has no ext-data-control".to_owned())?;
        let device = manager.get_data_device(&seat, &qh, ());
        let shared = Arc::new(Mutex::new(Shared::default()));
        let mut state = State {
            shared: Arc::clone(&shared),
            sink: Arc::clone(&sink),
        };
        queue
            .roundtrip(&mut state)
            .map_err(|e| format!("the clipboard connection failed: {e}"))?;
        let stop = Arc::new(AtomicBool::new(false));
        let thread = {
            let stop = Arc::clone(&stop);
            thread::Builder::new()
                .name("glyph-clipboard".to_owned())
                .spawn(move || dispatch(queue, state, &stop))
                .map_err(|e| format!("cannot start the clipboard thread: {e}"))?
        };
        Ok(Self {
            inner: Some(Inner {
                conn,
                qh,
                manager,
                device,
                shared,
                sink,
                stop,
                thread: Some(thread),
            }),
        })
    }

    pub(crate) fn available(&self) -> bool {
        self.inner
            .as_ref()
            .is_some_and(|inner| !lock(&inner.shared).lost)
    }

    /// Offers `text` as `target`; Glyph holds it until another app takes
    /// it, which is reported as `Lost`.
    ///
    /// # Errors
    ///
    /// `Unavailable` without the system clipboard.
    pub(crate) fn set(&self, target: SelectionTarget, text: ClipText) -> Result<(), PasteError> {
        let inner = self.live()?;
        let source = inner
            .manager
            .create_data_source(&inner.qh, SourceData { target, text });
        for mime in MIME_TYPES {
            source.offer(mime.to_owned());
        }
        match target {
            SelectionTarget::Clipboard => inner.device.set_selection(Some(&source)),
            SelectionTarget::Primary => inner.device.set_primary_selection(Some(&source)),
        }
        lock(&inner.shared).owned[index(target)] = Some(source);
        inner.flush();
        Ok(())
    }

    /// Reads `target`'s text on a blocking job, reported as `Pasted`.
    ///
    /// # Errors
    ///
    /// `Unavailable`; `NoText` when nothing with text is offered; `Failed`
    /// when the pipe or the job cannot be made. Nothing is reported then.
    pub(crate) fn paste(&self, target: SelectionTarget, seq: u64) -> Result<(), PasteError> {
        let inner = self.live()?;
        let offer = lock(&inner.shared).offers[index(target)]
            .clone()
            .ok_or(PasteError::NoText)?;
        let mimes = offer
            .data::<OfferMimes>()
            .map(|mimes| lock(mimes).clone())
            .unwrap_or_default();
        let mime = choose_mime(&mimes).ok_or(PasteError::NoText)?.to_owned();
        let (reader, writer) = io::pipe().map_err(|e| PasteError::Failed(e.to_string()))?;
        offer.receive(mime, writer.as_fd());
        inner.flush();
        drop(writer);
        let sink = Arc::clone(&inner.sink);
        inner
            .sink
            .run(Box::new(move || {
                let result = read_text(reader, WHOLE_FILE_LIMIT);
                sink.report(ClipboardEvent::Pasted {
                    seq,
                    target,
                    result,
                });
            }))
            .map_err(PasteError::Failed)
    }

    #[cfg(test)]
    fn offered_mimes(&self, target: SelectionTarget) -> Vec<String> {
        self.inner
            .as_ref()
            .and_then(|inner| lock(&inner.shared).offers[index(target)].clone())
            .and_then(|offer| offer.data::<OfferMimes>().map(|mimes| lock(mimes).clone()))
            .unwrap_or_default()
    }

    fn live(&self) -> Result<&Inner, PasteError> {
        self.inner
            .as_ref()
            .filter(|inner| !lock(&inner.shared).lost)
            .ok_or(PasteError::Unavailable)
    }
}

impl Inner {
    /// A full socket is retried on a job, so the UI thread never waits.
    fn flush(&self) {
        match self.conn.flush() {
            Ok(()) => {}
            Err(WaylandError::Io(e)) if e.kind() == io::ErrorKind::WouldBlock => {
                debug!("the clipboard socket is full, retrying the flush");
                let conn = self.conn.clone();
                let started = self.sink.run(Box::new(move || retry_flush(&conn)));
                if let Err(message) = started {
                    warn!("{message}");
                }
            }
            Err(e) => warn!("cannot send to the clipboard: {e}"),
        }
    }
}

fn retry_flush(conn: &Connection) {
    for _ in 0..FLUSH_TRIES {
        thread::sleep(FLUSH_RETRY);
        match conn.flush() {
            Ok(()) => return,
            Err(WaylandError::Io(e)) if e.kind() == io::ErrorKind::WouldBlock => {}
            Err(e) => {
                warn!("cannot send to the clipboard: {e}");
                return;
            }
        }
    }
    warn!("the clipboard socket stayed full, a request may be late");
}

impl Drop for Clipboard {
    fn drop(&mut self) {
        let Some(inner) = &mut self.inner else {
            return;
        };
        inner.stop.store(true, Ordering::Release);
        inner.conn.display().sync(&inner.qh, ());
        inner.conn.flush().ok();
        if let Some(thread) = inner.thread.take()
            && thread.join().is_err()
        {
            warn!("the clipboard thread panicked");
        }
    }
}

impl fmt::Debug for Clipboard {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("Clipboard")
            .field("available", &self.available())
            .finish_non_exhaustive()
    }
}

fn dispatch(mut queue: EventQueue<State>, mut state: State, stop: &AtomicBool) {
    while !stop.load(Ordering::Acquire) {
        if let Err(e) = queue.blocking_dispatch(&mut state) {
            if !stop.load(Ordering::Acquire) {
                warn!("the clipboard connection ended: {e}");
                state.lose();
            }
            return;
        }
    }
}

impl State {
    fn lose(&self) {
        let mut shared = lock(&self.shared);
        if shared.lost {
            return;
        }
        shared.lost = true;
        shared.offers = [None, None];
        shared.owned = [None, None];
        drop(shared);
        self.sink.report(ClipboardEvent::Disconnected);
    }

    fn offered(&self, target: SelectionTarget, offer: Option<ExtDataControlOfferV1>) {
        let mut shared = lock(&self.shared);
        let idx = index(target);
        let old = std::mem::replace(&mut shared.offers[idx], offer);
        if let Some(old) = old
            && !shared.offers.iter().flatten().any(|kept| *kept == old)
        {
            old.destroy();
        }
    }
}

/// The first of `MIME_TYPES` offered; the charset compared ignoring case
/// and spaces.
pub(crate) fn choose_mime(offered: &[String]) -> Option<&str> {
    let normal = |mime: &str| {
        mime.chars()
            .filter(|c| !c.is_ascii_whitespace())
            .map(|c| c.to_ascii_lowercase())
            .collect::<String>()
    };
    MIME_TYPES.iter().find_map(|wanted| {
        offered
            .iter()
            .find(|mime| normal(mime) == normal(wanted))
            .map(String::as_str)
    })
}

/// The text to its end, at most `limit` bytes.
pub(crate) fn read_text(reader: impl Read, limit: usize) -> Result<String, PasteError> {
    let mut bytes = Vec::new();
    let cap = u64::try_from(limit).unwrap_or(u64::MAX).saturating_add(1);
    reader
        .take(cap)
        .read_to_end(&mut bytes)
        .map_err(|e| PasteError::Failed(e.to_string()))?;
    if bytes.len() > limit {
        return Err(PasteError::TooLarge);
    }
    String::from_utf8(bytes).map_err(|_| PasteError::NotUtf8)
}

pub(crate) fn write_text(text: &ClipText, mut out: impl Write) -> io::Result<()> {
    for chunk in text.chunks() {
        out.write_all(chunk.as_bytes())?;
    }
    out.flush()
}

/// Writes the text for an app that pastes it, off the dispatch thread.
fn serve(text: &ClipText, fd: OwnedFd) {
    match write_text(text, File::from(fd)) {
        Ok(()) => {}
        Err(e) if e.kind() == io::ErrorKind::BrokenPipe => {
            debug!("the pasting app closed the pipe early");
        }
        Err(e) => warn!("cannot hand the clipboard text over: {e}"),
    }
}

impl Dispatch<wl_registry::WlRegistry, GlobalListContents> for State {
    fn event(
        _: &mut Self,
        _: &wl_registry::WlRegistry,
        _: wl_registry::Event,
        _: &GlobalListContents,
        _: &Connection,
        _: &QueueHandle<Self>,
    ) {
    }
}

impl Dispatch<wl_seat::WlSeat, ()> for State {
    fn event(
        _: &mut Self,
        _: &wl_seat::WlSeat,
        _: wl_seat::Event,
        (): &(),
        _: &Connection,
        _: &QueueHandle<Self>,
    ) {
    }
}

impl Dispatch<wl_callback::WlCallback, ()> for State {
    fn event(
        _: &mut Self,
        _: &wl_callback::WlCallback,
        _: wl_callback::Event,
        (): &(),
        _: &Connection,
        _: &QueueHandle<Self>,
    ) {
    }
}

impl Dispatch<ExtDataControlManagerV1, ()> for State {
    fn event(
        _: &mut Self,
        _: &ExtDataControlManagerV1,
        _: <ExtDataControlManagerV1 as Proxy>::Event,
        (): &(),
        _: &Connection,
        _: &QueueHandle<Self>,
    ) {
    }
}

impl Dispatch<ExtDataControlDeviceV1, ()> for State {
    fn event(
        state: &mut Self,
        device: &ExtDataControlDeviceV1,
        event: ext_data_control_device_v1::Event,
        (): &(),
        _: &Connection,
        _: &QueueHandle<Self>,
    ) {
        match event {
            ext_data_control_device_v1::Event::Selection { id } => {
                state.offered(SelectionTarget::Clipboard, id);
            }
            ext_data_control_device_v1::Event::PrimarySelection { id } => {
                state.offered(SelectionTarget::Primary, id);
            }
            ext_data_control_device_v1::Event::Finished => {
                warn!("the compositor ended the clipboard device");
                device.destroy();
                state.lose();
            }
            _ => {}
        }
    }

    event_created_child!(State, ExtDataControlDeviceV1, [
        ext_data_control_device_v1::EVT_DATA_OFFER_OPCODE => (ExtDataControlOfferV1, OfferMimes::default()),
    ]);
}

impl Dispatch<ExtDataControlOfferV1, OfferMimes> for State {
    fn event(
        _: &mut Self,
        _: &ExtDataControlOfferV1,
        event: ext_data_control_offer_v1::Event,
        mimes: &OfferMimes,
        _: &Connection,
        _: &QueueHandle<Self>,
    ) {
        if let ext_data_control_offer_v1::Event::Offer { mime_type } = event {
            lock(mimes).push(mime_type);
        }
    }
}

impl Dispatch<ExtDataControlSourceV1, SourceData> for State {
    fn event(
        state: &mut Self,
        source: &ExtDataControlSourceV1,
        event: ext_data_control_source_v1::Event,
        data: &SourceData,
        _: &Connection,
        _: &QueueHandle<Self>,
    ) {
        match event {
            ext_data_control_source_v1::Event::Send { mime_type, fd } => {
                debug!("an app pastes the selection as {mime_type}");
                let text = data.text.clone();
                if let Err(message) = state.sink.run(Box::new(move || serve(&text, fd))) {
                    warn!("{message}");
                }
            }
            ext_data_control_source_v1::Event::Cancelled => {
                let mut shared = lock(&state.shared);
                let slot = &mut shared.owned[index(data.target)];
                let current = slot.as_ref() == Some(source);
                if current {
                    *slot = None;
                }
                drop(shared);
                source.destroy();
                if current {
                    state.sink.report(ClipboardEvent::Lost(data.target));
                }
            }
            _ => {}
        }
    }
}
