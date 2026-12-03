//! Controlled save/runtime restart with two project classic client profiles.
//! This is not executable signal-handler or original-client acceptance.
mod common;

use common::{read_until, PASSWORD};
use seihai_core::net::{login_gserver, random_key, walk_message_for, GserverSession};
use seihai_core::protocol::{ClientVersion, SessionState};
use std::path::{Path, PathBuf};
use std::sync::{mpsc, Arc};
use std::time::Duration;

const LIMIT: Duration = Duration::from_secs(10);
type Client = (
    GserverSession,
    mpsc::Receiver<std::io::Result<Vec<u8>>>,
    SessionState,
);

struct OwnedServer {
    addr: String,
    stop: Option<tokio::sync::oneshot::Sender<()>>,
    thread: Option<std::thread::JoinHandle<usize>>,
}
impl OwnedServer {
    fn start(world: &Path) -> Self {
        let (mut server, warnings) = seihai_gserver::load_world(world).unwrap();
        assert!(warnings.is_empty(), "{warnings:?}");
        seihai_gserver::load_secure_identity(&mut server).unwrap();
        let server = Arc::new(server);
        let (address, receive) = mpsc::channel();
        let (stop, stopped) = tokio::sync::oneshot::channel();
        let thread = std::thread::spawn(move || {
            let runtime = tokio::runtime::Runtime::new().unwrap();
            runtime.block_on(async move {
                let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
                address
                    .send(listener.local_addr().unwrap().to_string())
                    .unwrap();
                tokio::select! {
                    result = seihai_gserver::server::serve(server.clone(), listener) => {
                        panic!("server ended before controlled stop: {result:?}");
                    }
                    _ = stopped => server.world.save_all().await,
                }
            })
            // Dropping this owned runtime stops its listener/connection tasks.
        });
        Self {
            addr: receive.recv_timeout(LIMIT).unwrap(),
            stop: Some(stop),
            thread: Some(thread),
        }
    }
    fn stop(mut self) -> usize {
        self.stop.take().unwrap().send(()).unwrap();
        self.thread.take().unwrap().join().unwrap()
    }
}
impl Drop for OwnedServer {
    fn drop(&mut self) {
        if let Some(stop) = self.stop.take() {
            let _ = stop.send(());
        }
        if let Some(thread) = self.thread.take() {
            let _ = thread.join();
        }
    }
}

fn join(addr: &str, version: ClientVersion, account: &str) -> Client {
    let mut session = login_gserver(addr, version, random_key(), account, PASSWORD, false).unwrap();
    let receive = session.conn.spawn_reader().unwrap();
    let mut state = SessionState::for_version(version);
    read_until(&receive, &mut state, LIMIT, |s| {
        s.board.is_some() && s.own_rupees.is_some()
    })
    .unwrap();
    (session, receive, state)
}
fn peer(client: &mut Client, name: &str, x: f32, y: f32) {
    read_until(&client.1, &mut client.2, LIMIT, |s| {
        s.others.len() == 1
            && s.others[0].nick.as_deref() == Some(name)
            && s.others[0].x == x
            && s.others[0].y == y
    })
    .unwrap_or_else(|error| {
        panic!(
            "waiting for sole peer {name} at ({x}, {y}): {error}; peers: {:?}",
            client.2.others
        )
    });
    assert!(client.2.ignored.is_empty(), "{:?}", client.2.ignored);
}

#[test]
fn two_classic_clients_recover_saved_state_and_reconnect_without_duplicate_peers() {
    struct Fixture(PathBuf);
    impl Drop for Fixture {
        fn drop(&mut self) {
            let _ = std::fs::remove_dir_all(&self.0);
        }
    }
    let root = std::env::temp_dir().join(format!("seihai-classic-restart-{}", std::process::id()));
    std::fs::create_dir(&root).unwrap();
    let fixture = Fixture(root);
    std::fs::create_dir(fixture.0.join("config")).unwrap();
    std::fs::create_dir(fixture.0.join("levels")).unwrap();
    std::fs::write(
        fixture.0.join("config/server.txt"),
        "create_accounts = true\nheartbeat = 1\n",
    )
    .unwrap();
    std::fs::write(fixture.0.join("config/allowedversions.txt"), "*\n").unwrap();
    std::fs::write(
        fixture.0.join("levels/onlinestartlocal.nw"),
        "GLEVNW01\nCHEST 10 12 redrupee -1\nCHEST 20 22 redrupee -1\n",
    )
    .unwrap();
    let first = OwnedServer::start(&fixture.0);
    let mut amy = join(&first.addr, ClientVersion::V205, "amy");
    let mut ben = join(&first.addr, ClientVersion::V231, "ben");
    peer(&mut amy, "ben", 30.0, 30.5);
    peer(&mut ben, "amy", 30.0, 30.5);
    amy.0
        .conn
        .send_messages(&[walk_message_for(ClientVersion::V205, 12.5, 14.0, 2)])
        .unwrap();
    amy.0.conn.send_open_chest(10, 12).unwrap();
    ben.0
        .conn
        .send_messages(&[walk_message_for(ClientVersion::V231, 24.0, 26.5, 2)])
        .unwrap();
    ben.0.conn.send_open_chest(20, 22).unwrap();
    peer(&mut amy, "ben", 24.0, 26.5);
    peer(&mut ben, "amy", 12.5, 14.0);
    for client in [&mut amy, &mut ben] {
        read_until(&client.1, &mut client.2, LIMIT, |s| {
            s.own_rupees == Some(30)
        })
        .unwrap();
    }
    // Both remain connected until the controlled save, as in main's stop path.
    assert_eq!(first.stop(), 2);
    drop((amy, ben));
    let store = seihai_gserver::accounts::Store::new(fixture.0.join("accounts"));
    for (name, x, y, chest) in [("amy", 12.5, 14.0, "10 12"), ("ben", 24.0, 26.5, "20 22")] {
        let account = store.load(name).unwrap().unwrap();
        assert_eq!((account.x, account.y), (x, y));
        let saved =
            std::fs::read_to_string(fixture.0.join(format!("accounts/{name}.txt"))).unwrap();
        assert!(saved.lines().any(|l| l == "RUPEES 30"));
        assert!(saved
            .lines()
            .any(|l| l == format!("CHEST onlinestartlocal.nw {chest}")));
    }
    let second = OwnedServer::start(&fixture.0);
    let mut amy = join(&second.addr, ClientVersion::V205, "amy");
    assert!(amy.2.others.is_empty());
    let mut ben = join(&second.addr, ClientVersion::V231, "ben");
    peer(&mut amy, "ben", 24.0, 26.5);
    peer(&mut ben, "amy", 12.5, 14.0);
    assert_eq!(amy.2.own_rupees, Some(30));
    assert_eq!(ben.2.own_rupees, Some(30));
    assert_eq!(amy.2.opened_chests, [(10, 12)]);
    assert_eq!(ben.2.opened_chests, [(20, 22)]);
    drop(ben);
    read_until(&amy.1, &mut amy.2, LIMIT, |s| s.others.is_empty()).unwrap();
    let mut ben = join(&second.addr, ClientVersion::V231, "ben");
    peer(&mut amy, "ben", 24.0, 26.5);
    peer(&mut ben, "amy", 12.5, 14.0);
    assert_eq!(ben.2.own_rupees, Some(30));
    assert_eq!(second.stop(), 2);
    drop((amy, ben));
}
