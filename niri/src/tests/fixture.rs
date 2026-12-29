use std::ffi::OsStr;
use std::os::fd::AsFd as _;
use std::os::unix::net::UnixStream;
use std::sync::atomic::Ordering;
use std::time::{Duration, Instant};

use calloop::generic::Generic;
use calloop::{EventLoop, Interest, LoopHandle, Mode, PostAction};
use niri_config::Config;
use niri_ipc::socket::Socket;
use niri_ipc::{Action, Reply, Request};
use smithay::output::Output;

use super::client::{Client, ClientId};
use super::server::Server;
use crate::ipc::server::IpcServer;
use crate::niri::{NewClient, Niri};

pub struct Fixture {
    pub event_loop: EventLoop<'static, State>,
    pub handle: LoopHandle<'static, State>,
    pub state: State,
}

pub struct State {
    pub server: Server,
    pub clients: Vec<Client>,
}

impl Fixture {
    pub fn new() -> Self {
        Self::with_config(Config::default())
    }

    pub fn with_config(config: Config) -> Self {
        let event_loop = EventLoop::try_new().unwrap();
        let handle = event_loop.handle();

        let server = Server::new(config);
        let fd = server.event_loop.as_fd().try_clone_to_owned().unwrap();
        let source = Generic::new(fd, Interest::READ, Mode::Level);
        handle
            .insert_source(source, |_, _, state: &mut State| {
                state.server.dispatch();
                Ok(PostAction::Continue)
            })
            .unwrap();

        let state = State {
            server,
            clients: Vec::new(),
        };

        Self {
            event_loop,
            handle,
            state,
        }
    }

    pub fn dispatch(&mut self) {
        self.event_loop
            .dispatch(Duration::ZERO, &mut self.state)
            .unwrap();
    }

    pub fn ipc_action(&mut self, action: Action) -> Reply {
        let socket = self
            .niri()
            .ipc_server
            .as_ref()
            .and_then(|s| s.socket_path.clone());
        let socket = socket.unwrap_or_else(|| {
            let name = format!("niri-test-{:016x}", fastrand::u64(..));
            let server =
                IpcServer::start(&self.niri().event_loop, Some(OsStr::new(&name))).unwrap();
            let socket = server.socket_path.clone().unwrap();
            self.niri().ipc_server = Some(server);
            self.niri_state().ipc_keyboard_layouts_changed();
            socket
        });
        let thread = std::thread::spawn(move || {
            let mut socket = Socket::connect_to(socket).unwrap();
            socket.send(Request::Action(action)).unwrap()
        });
        let deadline = Instant::now() + Duration::from_secs(10);
        while !thread.is_finished() {
            assert!(Instant::now() < deadline, "IPC request did not complete");
            self.dispatch();
            std::thread::sleep(Duration::from_millis(1));
        }
        thread.join().unwrap()
    }

    pub fn niri_state(&mut self) -> &mut crate::niri::State {
        &mut self.state.server.state
    }

    pub fn niri(&mut self) -> &mut Niri {
        &mut self.niri_state().niri
    }

    pub fn niri_output(&self, n: u8) -> Output {
        let niri = &self.state.server.state.niri;
        let idx = usize::from(n - 1);
        let output = niri.global_space.outputs().nth(idx).unwrap();
        output.clone()
    }

    pub fn niri_focus_output(&mut self, n: u8) {
        let niri = &mut self.state.server.state.niri;
        let idx = usize::from(n - 1);
        let output = niri.global_space.outputs().nth(idx).unwrap();
        niri.layout.focus_output(output);
    }

    pub fn niri_complete_animations(&mut self) {
        let niri = self.niri();
        niri.clock.set_complete_instantly(true);
        niri.advance_animations();
        niri.clock.set_complete_instantly(false);
    }

    pub fn add_output(&mut self, n: u8, size: (u16, u16)) {
        let state = self.niri_state();
        let niri = &mut state.niri;
        state.backend.headless().add_output(niri, n, size);
    }

    pub fn add_client(&mut self) -> ClientId {
        self.add_client_with(|niri, client| {
            niri.insert_client(NewClient {
                client,
                restricted: false,
                credentials_unknown: false,
            });
        })
    }

    fn add_client_with(&mut self, insert: impl FnOnce(&mut Niri, UnixStream)) -> ClientId {
        let (sock1, sock2) = UnixStream::pair().unwrap();
        insert(self.niri(), sock1);
        let client = Client::new(sock2);
        let id = client.id;

        let fd = client.event_loop.as_fd().try_clone_to_owned().unwrap();
        let source = Generic::new(fd, Interest::READ, Mode::Level);
        self.handle
            .insert_source(source, move |_, _, state: &mut State| {
                state.client(id).dispatch();
                Ok(PostAction::Continue)
            })
            .unwrap();

        self.state.clients.push(client);
        self.roundtrip(id);
        id
    }

    pub fn client(&mut self, id: ClientId) -> &mut Client {
        self.state.client(id)
    }

    pub fn roundtrip(&mut self, id: ClientId) {
        let client = self.state.client(id);
        let data = client.send_sync();
        while !data.done.load(Ordering::Relaxed) {
            self.dispatch();
        }
    }

    /// Roundtrip twice in a row.
    ///
    /// For some reason, when running tests on many threads at once, a single roundtrip is
    /// sometimes not sufficient to get the configure events to the client.
    ///
    /// I suspect that this is because these configure events are sent from the niri loop callback,
    /// so they arrive after the sync done event and don't get processed in that client dispatch
    /// cycle. I'm not sure why this would be dependent on multithreading. But if this is indeed
    /// the issue, then a double roundtrip fixes it.
    pub fn double_roundtrip(&mut self, id: ClientId) {
        self.roundtrip(id);
        self.roundtrip(id);
    }
}

impl State {
    pub fn client(&mut self, id: ClientId) -> &mut Client {
        self.clients.iter_mut().find(|c| c.id == id).unwrap()
    }
}

#[cfg(feature = "agent")]
#[test]
fn wayland_clients_see_only_their_seat() {
    let mut fixture = Fixture::new();
    let user = fixture.add_client();
    let agent = fixture.add_client_with(|niri, client| {
        niri.insert_agent_client(NewClient {
            client,
            restricted: true,
            credentials_unknown: false,
        });
    });

    let names = |fixture: &mut Fixture, id| {
        fixture.roundtrip(id);
        let mut names: Vec<_> = fixture
            .client(id)
            .state
            .seats
            .values()
            .map(|seat| seat.name.clone())
            .collect();
        names.sort();
        names
    };
    assert_eq!(names(&mut fixture, user), ["headless"]);
    assert_eq!(names(&mut fixture, agent), ["niri-agent"]);
}

#[test]
fn destroying_a_pending_lock_cancels_it() {
    use crate::niri::LockState;
    let mut f = Fixture::new();
    f.add_output(1, (1920, 1080));
    let id = f.add_client();
    f.roundtrip(id);
    let client = f.client(id);
    let lock = client
        .state
        .lock_manager
        .as_ref()
        .unwrap()
        .lock(&client.qh, ());
    f.roundtrip(id);
    assert!(matches!(
        f.niri().lock_state,
        LockState::WaitingForSurfaces { .. }
    ));
    lock.destroy();
    f.roundtrip(id);
    assert!(matches!(f.niri().lock_state, LockState::Unlocked));
}
