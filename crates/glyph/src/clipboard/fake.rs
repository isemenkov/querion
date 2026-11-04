//! A compositor with a seat and ext data-control and nothing else, run on
//! a thread of the test, and an app that copies and pastes through it.

use std::io::{self, Read, Write};
use std::os::fd::{AsFd, OwnedFd};
use std::os::unix::net::UnixStream;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex, PoisonError};
use std::thread::{self, JoinHandle};
use std::time::Duration;

use wayland_client::globals::{GlobalListContents, registry_queue_init};
use wayland_client::protocol::{wl_registry, wl_seat as client_seat};
use wayland_client::{Connection, Dispatch as ClientDispatch, EventQueue, Proxy, QueueHandle};
use wayland_protocols::ext::data_control::v1::client as dc;
use wayland_protocols::ext::data_control::v1::server::ext_data_control_device_v1::{
    self, ExtDataControlDeviceV1,
};
use wayland_protocols::ext::data_control::v1::server::ext_data_control_manager_v1::{
    self, ExtDataControlManagerV1,
};
use wayland_protocols::ext::data_control::v1::server::ext_data_control_offer_v1::{
    self, ExtDataControlOfferV1,
};
use wayland_protocols::ext::data_control::v1::server::ext_data_control_source_v1::{
    self, ExtDataControlSourceV1,
};
use wayland_server::backend::ClientData;
use wayland_server::protocol::wl_seat::{self, WlSeat};
use wayland_server::{
    Client, DataInit, Dispatch, Display, DisplayHandle, GlobalDispatch, New, Resource,
};

pub(super) const LIMIT: Duration = Duration::from_secs(10);

/// The compositor; dropping it closes every client's socket.
pub(super) struct Compositor {
    handle: DisplayHandle,
    stop: Arc<AtomicBool>,
    thread: Option<JoinHandle<()>>,
}

#[derive(Default)]
struct Fake {
    devices: Vec<ExtDataControlDeviceV1>,
    selections: [Option<ExtDataControlSourceV1>; 2],
}

struct FakeClient;

impl ClientData for FakeClient {}

type SourceMimes = Mutex<Vec<String>>;

impl Compositor {
    pub(super) fn start(data_control: bool) -> Self {
        let mut display: Display<Fake> = Display::new().unwrap_or_else(|e| panic!("{e}"));
        let handle = display.handle();
        handle.create_global::<Fake, WlSeat, ()>(1, ());
        if data_control {
            handle.create_global::<Fake, ExtDataControlManagerV1, ()>(1, ());
        }
        let stop = Arc::new(AtomicBool::new(false));
        let stopped = Arc::clone(&stop);
        let thread = thread::spawn(move || {
            let mut fake = Fake::default();
            while !stopped.load(Ordering::Acquire) {
                display.dispatch_clients(&mut fake).ok();
                display.flush_clients().ok();
                thread::sleep(Duration::from_millis(1));
            }
        });
        Self {
            handle,
            stop,
            thread: Some(thread),
        }
    }

    pub(super) fn connect(&self) -> Connection {
        let (server, client) = UnixStream::pair().unwrap_or_else(|e| panic!("{e}"));
        self.handle
            .clone()
            .insert_client(server, Arc::new(FakeClient))
            .unwrap_or_else(|e| panic!("{e}"));
        Connection::from_socket(client).unwrap_or_else(|e| panic!("{e}"))
    }
}

impl Drop for Compositor {
    fn drop(&mut self) {
        self.stop.store(true, Ordering::Release);
        if let Some(thread) = self.thread.take() {
            thread.join().ok();
        }
    }
}

impl Fake {
    fn set(&mut self, handle: &DisplayHandle, idx: usize, source: Option<ExtDataControlSourceV1>) {
        if let Some(old) = self.selections[idx].take()
            && Some(&old) != source.as_ref()
        {
            old.cancelled();
        }
        self.selections[idx] = source;
        for device in self.devices.clone() {
            self.announce(handle, &device, idx);
        }
    }

    fn announce(&self, handle: &DisplayHandle, device: &ExtDataControlDeviceV1, idx: usize) {
        let offer = self.selections[idx].as_ref().and_then(|source| {
            let client = device.client()?;
            let offer = client
                .create_resource::<ExtDataControlOfferV1, ExtDataControlSourceV1, Self>(
                    handle,
                    1,
                    source.clone(),
                )
                .ok()?;
            device.data_offer(&offer);
            if let Some(mimes) = source.data::<SourceMimes>() {
                for mime in mimes.lock().unwrap_or_else(PoisonError::into_inner).iter() {
                    offer.offer(mime.clone());
                }
            }
            Some(offer)
        });
        if idx == 0 {
            device.selection(offer.as_ref());
        } else {
            device.primary_selection(offer.as_ref());
        }
    }
}

impl GlobalDispatch<WlSeat, ()> for Fake {
    fn bind(
        _: &mut Self,
        _: &DisplayHandle,
        _: &Client,
        resource: New<WlSeat>,
        (): &(),
        data_init: &mut DataInit<'_, Self>,
    ) {
        data_init.init(resource, ());
    }
}

impl Dispatch<WlSeat, ()> for Fake {
    fn request(
        _: &mut Self,
        _: &Client,
        _: &WlSeat,
        _: wl_seat::Request,
        (): &(),
        _: &DisplayHandle,
        _: &mut DataInit<'_, Self>,
    ) {
    }
}

impl GlobalDispatch<ExtDataControlManagerV1, ()> for Fake {
    fn bind(
        _: &mut Self,
        _: &DisplayHandle,
        _: &Client,
        resource: New<ExtDataControlManagerV1>,
        (): &(),
        data_init: &mut DataInit<'_, Self>,
    ) {
        data_init.init(resource, ());
    }
}

impl Dispatch<ExtDataControlManagerV1, ()> for Fake {
    fn request(
        state: &mut Self,
        _: &Client,
        _: &ExtDataControlManagerV1,
        request: ext_data_control_manager_v1::Request,
        (): &(),
        handle: &DisplayHandle,
        data_init: &mut DataInit<'_, Self>,
    ) {
        match request {
            ext_data_control_manager_v1::Request::CreateDataSource { id } => {
                data_init.init(id, SourceMimes::default());
            }
            ext_data_control_manager_v1::Request::GetDataDevice { id, .. } => {
                let device = data_init.init(id, ());
                state.devices.push(device.clone());
                state.announce(handle, &device, 0);
                state.announce(handle, &device, 1);
            }
            _ => {}
        }
    }
}

impl Dispatch<ExtDataControlDeviceV1, ()> for Fake {
    fn request(
        state: &mut Self,
        _: &Client,
        device: &ExtDataControlDeviceV1,
        request: ext_data_control_device_v1::Request,
        (): &(),
        handle: &DisplayHandle,
        _: &mut DataInit<'_, Self>,
    ) {
        match request {
            ext_data_control_device_v1::Request::SetSelection { source } => {
                state.set(handle, 0, source);
            }
            ext_data_control_device_v1::Request::SetPrimarySelection { source } => {
                state.set(handle, 1, source);
            }
            ext_data_control_device_v1::Request::Destroy => {
                state.devices.retain(|kept| kept != device);
            }
            _ => {}
        }
    }
}

impl Dispatch<ExtDataControlSourceV1, SourceMimes> for Fake {
    fn request(
        state: &mut Self,
        _: &Client,
        source: &ExtDataControlSourceV1,
        request: ext_data_control_source_v1::Request,
        mimes: &SourceMimes,
        handle: &DisplayHandle,
        _: &mut DataInit<'_, Self>,
    ) {
        match request {
            ext_data_control_source_v1::Request::Offer { mime_type } => {
                mimes
                    .lock()
                    .unwrap_or_else(PoisonError::into_inner)
                    .push(mime_type);
            }
            ext_data_control_source_v1::Request::Destroy => {
                for idx in 0..2 {
                    if state.selections[idx].as_ref() == Some(source) {
                        state.selections[idx] = None;
                        for device in state.devices.clone() {
                            state.announce(handle, &device, idx);
                        }
                    }
                }
            }
            _ => {}
        }
    }
}

impl Dispatch<ExtDataControlOfferV1, ExtDataControlSourceV1> for Fake {
    fn request(
        _: &mut Self,
        _: &Client,
        _: &ExtDataControlOfferV1,
        request: ext_data_control_offer_v1::Request,
        source: &ExtDataControlSourceV1,
        _: &DisplayHandle,
        _: &mut DataInit<'_, Self>,
    ) {
        if let ext_data_control_offer_v1::Request::Receive { mime_type, fd } = request {
            source.send(mime_type, fd.as_fd());
        }
    }
}

/// Another app on the compositor, driven from the test thread.
pub(super) struct App {
    queue: EventQueue<AppState>,
    state: AppState,
    qh: QueueHandle<AppState>,
    manager: dc::ext_data_control_manager_v1::ExtDataControlManagerV1,
    device: dc::ext_data_control_device_v1::ExtDataControlDeviceV1,
}

/// What the app's sources do when asked for their text.
#[derive(Debug, Clone)]
pub(super) enum Serve {
    Text(String),
    /// Keep the pipe open and write nothing.
    Silent,
}

#[derive(Default)]
struct AppState {
    offers: [Option<dc::ext_data_control_offer_v1::ExtDataControlOfferV1>; 2],
    held: Vec<OwnedFd>,
    cancelled: usize,
}

impl App {
    pub(super) fn connect(compositor: &Compositor) -> Self {
        let conn = compositor.connect();
        let (globals, mut queue) =
            registry_queue_init::<AppState>(&conn).unwrap_or_else(|e| panic!("{e}"));
        let qh = queue.handle();
        let seat: client_seat::WlSeat = globals
            .bind(&qh, 1..=1, ())
            .unwrap_or_else(|e| panic!("{e}"));
        let manager: dc::ext_data_control_manager_v1::ExtDataControlManagerV1 = globals
            .bind(&qh, 1..=1, ())
            .unwrap_or_else(|e| panic!("{e}"));
        let device = manager.get_data_device(&seat, &qh, ());
        let mut state = AppState::default();
        queue
            .roundtrip(&mut state)
            .unwrap_or_else(|e| panic!("{e}"));
        Self {
            queue,
            state,
            qh,
            manager,
            device,
        }
    }

    pub(super) fn roundtrip(&mut self) {
        self.queue
            .roundtrip(&mut self.state)
            .unwrap_or_else(|e| panic!("{e}"));
    }

    pub(super) fn copy(&mut self, primary: bool, mimes: &[&str], serve: Serve) {
        let source = self.manager.create_data_source(&self.qh, serve);
        for mime in mimes {
            source.offer((*mime).to_owned());
        }
        if primary {
            self.device.set_primary_selection(Some(&source));
        } else {
            self.device.set_selection(Some(&source));
        }
        self.roundtrip();
    }

    pub(super) fn offered(&mut self, primary: bool) -> Vec<String> {
        self.roundtrip();
        self.state.offers[usize::from(primary)]
            .as_ref()
            .and_then(|offer| offer.data::<SourceMimes>())
            .map(|mimes| mimes.lock().unwrap_or_else(PoisonError::into_inner).clone())
            .unwrap_or_default()
    }

    pub(super) fn paste(&mut self, primary: bool, mime: &str) -> String {
        self.roundtrip();
        let offer = self.state.offers[usize::from(primary)]
            .clone()
            .unwrap_or_else(|| panic!("nothing offered"));
        let (mut reader, writer) = io::pipe().unwrap_or_else(|e| panic!("{e}"));
        offer.receive(mime.to_owned(), writer.as_fd());
        self.roundtrip();
        drop(writer);
        let mut text = String::new();
        reader
            .read_to_string(&mut text)
            .unwrap_or_else(|e| panic!("{e}"));
        text
    }

    pub(super) const fn cancelled(&self) -> usize {
        self.state.cancelled
    }

    /// Closes the pipes silent sources held.
    pub(super) fn release(&mut self) {
        self.state.held.clear();
    }
}

impl ClientDispatch<wl_registry::WlRegistry, GlobalListContents> for AppState {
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

impl ClientDispatch<client_seat::WlSeat, ()> for AppState {
    fn event(
        _: &mut Self,
        _: &client_seat::WlSeat,
        _: client_seat::Event,
        (): &(),
        _: &Connection,
        _: &QueueHandle<Self>,
    ) {
    }
}

impl ClientDispatch<dc::ext_data_control_manager_v1::ExtDataControlManagerV1, ()> for AppState {
    fn event(
        _: &mut Self,
        _: &dc::ext_data_control_manager_v1::ExtDataControlManagerV1,
        _: dc::ext_data_control_manager_v1::Event,
        (): &(),
        _: &Connection,
        _: &QueueHandle<Self>,
    ) {
    }
}

impl ClientDispatch<dc::ext_data_control_device_v1::ExtDataControlDeviceV1, ()> for AppState {
    fn event(
        state: &mut Self,
        _: &dc::ext_data_control_device_v1::ExtDataControlDeviceV1,
        event: dc::ext_data_control_device_v1::Event,
        (): &(),
        _: &Connection,
        _: &QueueHandle<Self>,
    ) {
        match event {
            dc::ext_data_control_device_v1::Event::Selection { id } => state.offers[0] = id,
            dc::ext_data_control_device_v1::Event::PrimarySelection { id } => {
                state.offers[1] = id;
            }
            _ => {}
        }
    }

    wayland_client::event_created_child!(AppState, dc::ext_data_control_device_v1::ExtDataControlDeviceV1, [
        dc::ext_data_control_device_v1::EVT_DATA_OFFER_OPCODE => (dc::ext_data_control_offer_v1::ExtDataControlOfferV1, SourceMimes::default()),
    ]);
}

impl ClientDispatch<dc::ext_data_control_offer_v1::ExtDataControlOfferV1, SourceMimes>
    for AppState
{
    fn event(
        _: &mut Self,
        _: &dc::ext_data_control_offer_v1::ExtDataControlOfferV1,
        event: dc::ext_data_control_offer_v1::Event,
        mimes: &SourceMimes,
        _: &Connection,
        _: &QueueHandle<Self>,
    ) {
        if let dc::ext_data_control_offer_v1::Event::Offer { mime_type } = event {
            mimes
                .lock()
                .unwrap_or_else(PoisonError::into_inner)
                .push(mime_type);
        }
    }
}

impl ClientDispatch<dc::ext_data_control_source_v1::ExtDataControlSourceV1, Serve> for AppState {
    fn event(
        state: &mut Self,
        source: &dc::ext_data_control_source_v1::ExtDataControlSourceV1,
        event: dc::ext_data_control_source_v1::Event,
        serve: &Serve,
        _: &Connection,
        _: &QueueHandle<Self>,
    ) {
        match event {
            dc::ext_data_control_source_v1::Event::Send { fd, .. } => match serve {
                Serve::Text(text) => {
                    let mut file = std::fs::File::from(fd);
                    let bytes = text.clone().into_bytes();
                    thread::spawn(move || file.write_all(&bytes).ok());
                }
                Serve::Silent => state.held.push(fd),
            },
            dc::ext_data_control_source_v1::Event::Cancelled => {
                state.cancelled += 1;
                source.destroy();
            }
            _ => {}
        }
    }
}
