//! The world task (stage 2).
//!
//! One tokio task owns every level and player. Connection tasks send it
//! [`WorldIn`] events and get message bodies back through their [`Outbox`];
//! the world never sees a codec. See `docs/ARCHITECTURE.md`, "The world task".
//!
//! Done:
//! 1. The world owns who is online: [`World::join`] takes the account and
//!    returns the player id, or the refusal ("Account already in use.",
//!    "The server is full."). [`World::left`] frees the id.
//! 2. The world holds the levels: a join names the level the account is
//!    in, and the world answers with it, read from `<world>/levels/` the
//!    first time (`levels.rs`), or the stage 1 board when there is no such
//!    file. The connection builds the burst from it (`burst::login_burst`),
//!    since the burst's frames depend on the client's generation.
//! 3. Other players (`others.rs`): `PLO_OTHERPLPROPS` (8) to the players in
//!    the same level on join (with 50 = 1, both ways), on each prop change,
//!    and on logout (50 = 0, then 51). Only props in each receiver's
//!    `props.other` set.
//! 4. Links (`PLI_LEVELWARP` 0, `PLI_LEVELWARPMOD` 30): the player moves to
//!    the link's arrival in the new level, which goes out with
//!    `burst::level_answer` (no board, links, signs or mod time when the
//!    client's mod time is current). The old level sees the player leave
//!    (50 = 0) and the player sees its players leave; the new level meets
//!    the player as on a join. A level that is not there gets no answer.
//! 5. Gmaps (`gmaps.rs`): for a build that plays them, a level that is a
//!    cell of a `.gmap` in `levels/` is played as one. The login and links
//!    into it say `PLO_PLAYERWARP2` (49); `PLI_ADJACENTLEVEL` (35) gets the
//!    neighbour (`burst::gmap_level`); own props 43/44 with a new cell move
//!    the player into that cell's level, as a link does. Players see the
//!    players of their own cell only.
//! 6. Accounts, chests, flags and floor items: on logout the player's
//!    level, position, counted props, opened chests and flags go back to
//!    the account file (the [`Saver`]); a stop (Ctrl-C, SIGTERM) saves
//!    everyone online the same way ([`World::save_all`]). `PLI_OPENCHEST` (20) gives the
//!    chest's item and every level then shows it opened for that account;
//!    `PLI_FLAGSET`/`PLI_FLAGDEL` (18/19) keep the flags; a
//!    `client.gs1_<flag>` (a GS1 flag write compiled to GS2,
//!    [`GS1_FLAG_PREFIX`]) is kept as `<flag>` and sent straight back as
//!    `PLO_FLAGSET`/`PLO_FLAGDEL` (28/31). `PLI_ITEMADD`
//!    (12) items lie in the level for the others and late arrivals,
//!    `PLI_ITEMTAKE` (32) gives one to the first taker only and
//!    `PLI_ITEMDEL` (13) clears it.
//!
//! Prop changes are batched on the [`TICK`] (2.8, issue #20): each
//! player's changes are merged until the tick, latest value per prop, and
//! each receiver then gets every change in its level in one body, so one
//! frame. Before a join or a leave the batch goes out first, so a client
//! never hears of a move after the mover left.
//!
//! The NPC-server (stage 5, `PROTOCOL.md`): the world feeds the link's
//! [`Hub`] (joins, props, level changes, leaves, reloaded level files) and
//! applies what the NPC-server sends ([`WorldIn::FromNpc`]):
//! - `NPC_ADDED`, `NPC_PROPS`, `NPC_DELETED`: server NPCs live in their
//!   level's NPC list next to the level file's, under ids this server gives
//!   them, so players in the level and later arrivals get them as
//!   `PLO_NPCPROPS` (3) like level NPCs; a deleted one goes as
//!   `PLO_NPCDEL` (29). When the link closes they all go.
//! - `SET_PLAYER_PROPS`: the player's own props (`PLO_PLAYERPROPS` 9),
//!   the others in the level, and `PLAYER_PROPS` back to the link. A move
//!   resets the anti-cheat's walk, as a warp does.
//! - `WARP_PLAYER`: a warp the teleport and warp checks do not question,
//!   with `PLO_PLAYERWARP` (14, or 49 on a gmap) before the level.
//! - `ADD_WEAPON`: the player keeps the weapon. `PLO_DEFAULTWEAPON` (43)
//!   for a default weapon, the world's weapon as `PLO_NPCWEAPONADD` (33)
//!   (`weapons.rs`), else 33 with the name alone.
//! - `SERVER_FLAG`: kept, and sent to everyone as `PLO_FLAGSET` (28) or
//!   `PLO_FLAGDEL` (31); a login gets the whole set.
//! - `PM`: `PLO_PRIVATEMESSAGE` (37) from [`NPC_SERVER_ID`].
//! - `NPC_SHAPE`: kept on the server NPC; no client message carries it.
//! - `PLAY_SOUND`, `STOP_SOUND`, `STOP_MIDI`: no build in the profile table
//!   reads a server sound. They are logged once and dropped.
//! - `NPC_TRIGGER_ACTION`: the project bridge sends 48 with server player 0
//!   and no named NPC to every same-level player whose profile reads it.
//!   Half-tile coordinates above 223, an empty action, comma/LF in its name
//!   or LF/NUL in parameters are refused; NUL action bytes are refused too.
//!   A scratch-codec common transport envelope refuses oversized actions
//!   before enqueueing; real connection state is untouched. Commas and CR remain.
//!   The NPC-server already ran the action, so it is never echoed to it.
//!   Client-origin 38 still uses the existing player relay and NPC link path.
//! - `SEND_TO_NC` (`0x4D`): the text as `PLO_RC_CHAT` (74) to every logged-in
//!   NPC Control session. `SEND_TO_RC` (`0x4E`): the same packet, on the RC
//!   chat path (`to_rcs`), to every logged-in Remote Control session. An
//!   empty text is still sent. This is every session of that kind. A finer
//!   NC-versus-RC-rights rule is still unresolved, and this is not that check.
//!
//! Every message goes out only to builds whose profile lists its id.
//!
//! To do: the anti-cheat checks of stage 7 that guard these (movement,
//! warps, items and counted props), see `docs/PLAN.md`.

use crate::anticheat::{AntiCheat, Kind, Score, Walk, HURT_RANGE, LINK_SLACK};
use crate::baddies::Baddy;

/// Baddies clients may put in one level (`PLI_BADDYADD`).
pub const MAX_PUT_BADDIES: usize = 50;
use crate::coords::{GlobalPos, LocalPos};
use crate::gmaps::{
    needs_gmap_file_before_warp, plays_gmaps, Gmaps, Place, GMAPLEVELX, GMAPLEVELY,
};
use crate::levels::Level;
use crate::npclink::Hub;
use crate::npcs::Npc;
use crate::others::{self, Change, Props};
use crate::profile::ClientProfile;
use crate::wire::gchar;
use crate::wire::ids::{
    PLO_BADDYPROPS, PLO_FLAGDEL, PLO_FLAGSET, PLO_HURTPLAYER, PLO_ISLEADER, PLO_ITEMADD,
    PLO_ITEMDEL, PLO_NPCDEL, PLO_NPCWEAPONADD, PLO_OTHERPLPROPS, PLO_PLAYERWARP,
    PLO_PRIVATEMESSAGE, PLO_SETACTIVELEVEL,
};
use seihai_core::protocol::{parse_player_props_with, ClientVersion, EncryptionGen};
use seihai_npcserver::link::Message;
use std::collections::{BTreeMap, HashMap, HashSet};
use std::path::PathBuf;
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};
use tokio::sync::{mpsc, oneshot, watch};

/// `name=value` as name and value; a bare `name` has an empty value.
fn split_flag(text: &str) -> (String, String) {
    match text.split_once('=') {
        Some((n, v)) => (n.trim().to_string(), v.to_string()),
        None => (text.trim().to_string(), String::new()),
    }
}

/// The prefix Seihai's GS1-to-GS2 compiler puts on a player flag a GS1
/// script writes by its plain name (`set gotkey;`). A GS2 client sends only
/// `client.` flags to the server (seihai-core#30), so the compiled script
/// writes `client.gs1_gotkey` and the server keeps it as `gotkey`.
pub const GS1_FLAG_PREFIX: &str = "client.gs1_";

/// The plain flag name a lowered GS1 flag stands for, if `name` is one.
fn gs1_flag(name: &str) -> Option<&str> {
    let plain = name.strip_prefix(GS1_FLAG_PREFIX)?;
    (!plain.is_empty()).then_some(plain)
}

/// The world tick. Real 2.x clients send walk props every 100 ms and expect
/// replies within a frame.
pub const TICK: Duration = Duration::from_millis(50);

/// One level's tick batch for one build: the body, and each mover's id
/// with where its message sits in the body.
type Batch = (Vec<u8>, Vec<(u16, usize, usize)>);

/// Player ids are GSHORTs, which hold 14 bits; 0 is not a player.
const ID_LIMIT: u16 = 1 << 14;
/// Prop 0, the nickname.
const NICKNAME: u8 = 0;
/// The head image (player prop 11).
const HEAD: u8 = 11;
/// The chat bubble (player prop 12).
const CURCHAT: u8 = 12;

/// The id the NPC-server's PMs come from. Never given to a player.
pub const NPC_SERVER_ID: u16 = ID_LIMIT - 1;

/// How often the world looks for level files that changed on disk.
pub const LEVEL_CHECK: Duration = Duration::from_secs(1);

/// A server NPC: the level it is in and this server's id for it.
#[derive(Debug, Clone)]
struct ServerNpc {
    /// Lower-case level name, the key of [`WorldTask::npcs`].
    level: String,
    id: u32,
    /// `NPC_SHAPE`: kind, width and height in pixels. Kept for blocking.
    #[allow(dead_code)]
    shape: Option<(u8, u16, u16)>,
}

/// What a connection tells the world.
#[derive(Debug)]
pub enum WorldIn {
    /// A login passed the allow-list and the account check. The world
    /// answers with the player id or the reason to refuse.
    Joined {
        who: Joining,
        outbox: Outbox,
        reply: oneshot::Sender<Result<Joined, Refused>>,
    },
    /// `PLI_PLAYERPROPS` (2), as sent.
    Props {
        player: u16,
        raw: Vec<u8>,
        colors_tail: Option<Vec<u8>>,
    },
    /// `PLI_TRIGGERACTION` (38), as sent.
    TriggerAction { player: u16, raw: Vec<u8> },
    /// `PLI_LEVELWARP` (0) or `PLI_LEVELWARPMOD` (30).
    LevelWarp(Warp),
    /// An item on the floor: `PLI_ITEMADD` (12), `PLI_ITEMDEL` (13) or
    /// `PLI_ITEMTAKE` (32), with the position in half tiles.
    Item {
        player: u16,
        op: ItemOp,
        x2: u8,
        y2: u8,
        item: u8,
    },
    /// `PLI_OPENCHEST` (20): the chest at tile `x`, `y` of the player's level.
    OpenChest { player: u16, x: u8, y: u8 },
    /// `PLI_FLAGSET` (18, `name` or `name=value`) and `PLI_FLAGDEL` (19,
    /// `name`, `set` false).
    Flag {
        player: u16,
        text: String,
        set: bool,
    },
    /// `PLI_ADJACENTLEVEL` (35): a gmap neighbour the client wants, with
    /// the mod time of its copy (0 for none).
    Adjacent {
        player: u16,
        level: String,
        mod_time: u64,
    },
    /// The connection closed.
    Left { player: u16 },
    /// `PLI_NPCPROPS` (3): `GINT3 id`, then the props a client script
    /// changed.
    NpcProps { player: u16, raw: Vec<u8> },
    /// `PLI_BADDYPROPS` (15): a baddy id, then the props that changed.
    BaddyProps { player: u16, raw: Vec<u8> },
    /// `PLI_BADDYADD` (17), as sent.
    BaddyAdd { player: u16, raw: Vec<u8> },
    /// `PLI_BADDYHURT` (16): a follower's hit on a baddy, for the leader.
    BaddyHurt { player: u16, raw: Vec<u8> },
    /// `PLI_HURTPLAYER` (26): `GSHORT victim`, dx, dy, power.
    HurtPlayer { player: u16, raw: Vec<u8> },
    /// `PLI_CLAIMPKER` (14): `GSHORT killer`, from the player who died.
    ClaimPker { player: u16, raw: Vec<u8> },
    /// `PLI_BOARDMODIFY`, as sent.
    BoardModify { player: u16, raw: Vec<u8> },
    /// `PLI_HORSEADD` (7) or, with `add` false, `PLI_HORSEDEL` (8), as sent.
    Horse {
        player: u16,
        add: bool,
        raw: Vec<u8>,
    },
    /// `PLI_TOALL` (6), as sent: a message to everyone online.
    ToAll { player: u16, raw: Vec<u8> },
    /// `PLI_PUTNPC`, read, with the script file's text.
    PutNpc {
        player: u16,
        put: crate::putnpc::Put,
        script: String,
    },
    /// `PLI_NPCDEL`: the NPC's id.
    NpcDel { player: u16, npc: u32 },
    /// The game rules (`rules.rs`).
    SetRules(crate::rules::Rules),
    /// A message passed on to the others in the player's level as `out`,
    /// with the player's id first when `named` (bombs, shots, blasts).
    /// `PLI_SHOOT` (40) or, with `two`, `PLI_SHOOT2` (48), as sent
    /// (`shoot.rs`).
    Shoot {
        player: u16,
        two: bool,
        raw: Vec<u8>,
    },
    /// NPC Control reading or changing the world's classes and weapons.
    NcStore {
        op: crate::nc::StoreOp,
        reply: oneshot::Sender<crate::nc::StoreAnswer>,
    },
    /// `PLI_NPCWEAPONDEL`: the weapon is taken off the account.
    NpcWeaponDel { player: u16, name: String },
    Relay {
        player: u16,
        out: u8,
        named: bool,
        raw: Vec<u8>,
    },
    /// The server is stopping: save everyone online, then answer.
    SaveAll { reply: oneshot::Sender<usize> },
    /// An RC logged in (`rc.rs`, slice 2): the world lists it and answers
    /// with its id, `None` when no id is free.
    RcJoined {
        account: String,
        nick: Option<Vec<u8>>,
        outbox: Outbox,
        reply: oneshot::Sender<Option<u16>>,
    },
    /// What an RC sent: a nickname, chat, a player action.
    Rc { rc: u16, ev: crate::rc::RcEvent },
    /// An RC's link closed.
    RcLeft { rc: u16 },
    /// What the world holds of the player online with `account` (lower
    /// case), as it would go back to the file now; `None` when offline.
    Snapshot {
        account: String,
        reply: oneshot::Sender<Option<Leaving>>,
    },
    /// The other players in each of these players' levels, for the 3D side
    /// (`graal3d`): 2D players are shown on 3D screens.
    LevelRoster {
        players: Vec<u16>,
        reply: oneshot::Sender<Roster>,
    },
    /// A 3D client linked (or unlinked) for the player (`graal3d`).
    ThreeD { player: u16, linked: bool },
    /// Files sent to a player unasked, as answers to its own requests
    /// (the 3D side's `graal3d_pushterrain`).
    PushFiles {
        player: u16,
        files: Vec<crate::files::Found>,
    },
    /// An RC's props set (76) on the player online with `account`: the
    /// props go to the player as the NPC-server's do, and the flags
    /// replace the world's. Answers whether the player was online.
    RcPropsSet {
        set: crate::rcprops::Set,
        reply: oneshot::Sender<bool>,
    },
    /// The server flags as `name=value` (or a bare `name`), for an RC.
    ServerFlags { reply: oneshot::Sender<Vec<String>> },
    /// An RC's server flags set (69): the list replaces the world's.
    SetServerFlags {
        flags: Vec<String>,
        reply: oneshot::Sender<()>,
    },
    /// A message from the NPC-server (`0x40` to `0x4E`), from the link.
    FromNpc(Message),
    /// `PLI_WEAPONADD`.
    WeaponAdd { player: u16, raw: Vec<u8> },
    /// A weapon by name, for a 3D client's getweapon (`graal3d`).
    GiveWeapon { player: u16, name: Vec<u8> },
    /// `PLI_TOWEAPON`.
    ToWeapon { player: u16, raw: Vec<u8> },
    /// `PLI_UPDATESCRIPT`.
    UpdateScript { player: u16, raw: Vec<u8> },
    /// `PLI_UPDATECLASS`.
    UpdateClass { player: u16, raw: Vec<u8> },
    /// `PLI_PRIVATEMESSAGE`.
    PrivateMessage { player: u16, raw: Vec<u8> },
    /// `PLI_REQUESTUPDATEBOARD`.
    RequestBoard { player: u16, raw: Vec<u8> },
    /// The NPC-server link closed: its NPCs go.
    NpcGone,
}

/// Frame bodies for one player. Each item is a run of frames the
/// connection task writes back to back, with nothing of its own in
/// between: a gen-2 level answer is two frames (the raw-data header, then
/// the board), and a client takes whatever frame follows the header as the
/// board.
pub type Outbox = mpsc::UnboundedSender<Vec<Vec<u8>>>;

/// A link request: the player walked into a link to `level`.
///
/// `at` is always **level-local** tiles for the destination level (or its
/// gmap cell). Callers must not pass gmap-global coordinates; use
/// [`crate::coords::LocalPos`] and convert with [`LocalPos::to_global`] only
/// for anti-cheat / hurt math.
#[derive(Debug, Clone)]
pub struct Warp {
    pub player: u16,
    pub level: String,
    /// Arrival in level-local tiles (never gmap-global).
    pub at: crate::coords::LocalPos,
    /// `PLI_LEVELWARPMOD`: the mod time of the client's cached copy.
    pub mod_time: Option<u64>,
}

/// A login the world is asked to let in.
#[derive(Debug, Clone)]
pub struct Joining {
    pub account: String,
    /// The account's name as written, for the NPC-server.
    pub name: String,
    /// The level the account was in, or the start level.
    pub level: String,
    /// The client's build: what it reads of other players.
    pub version: ClientVersion,
    /// The connection's generation, which shapes the level frames.
    pub gen: EncryptionGen,
    /// The player's props from the account, in the 2.22 encoding
    /// (`burst::own_props(ClientVersion::V222, ..)`).
    pub props: Vec<u8>,
    /// Chests the account opened: level (lower case), x, y.
    pub chests: Vec<(String, u8, u8)>,
    /// The account's player flags (`name` or `name=value`).
    pub flags: Vec<String>,
    /// Players the account killed so far.
    pub kills: u32,
    /// The account's deaths so far.
    pub deaths: u32,
    /// A staff account, for the anti-cheat's `staff exempt`.
    pub staff: bool,
    /// The weapons the account holds (`WEAPON` lines).
    pub weapons: Vec<String>,
    /// A NewWorld beta's own last three COLORS bytes from the account
    /// (pullover, pants, border), `GCHAR`-coded; `props` has the five.
    pub colors_tail: Option<Vec<u8>>,
    /// The machine ids from the login line, banned with the account when
    /// the anti-cheat bans it.
    pub machines: Vec<String>,
    /// The IPv4 address the client connected from, sent to others as
    /// prop 30 (1.28 beta 2 peer UDP, #132).
    pub ip: Option<std::net::Ipv4Addr>,
}

/// The world's answer to a login it lets in.
#[derive(Debug, Clone)]
pub struct Joined {
    pub id: u16,
    /// The level the player starts in.
    pub level: Arc<Level>,
    /// The gmap that level is a cell of, for a build that plays gmaps.
    pub gmap: Option<Place>,
    /// The player leads the level: the burst says so (`PLO_ISLEADER`).
    pub leader: bool,
}

/// Where the world finds its levels, and what it sends without one.
#[derive(Debug, Clone)]
pub struct LevelSource {
    /// `<world>/levels/`.
    pub dir: PathBuf,
    /// The tile of the stage 1 board.
    pub blank_tile: u16,
    /// The mod time the stage 1 board gets (the server's start).
    pub blank_mod_time: u64,
}

/// Why the world turned a login away.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Refused {
    /// The account is online on another connection.
    InUse,
    /// `max_players` are online.
    Full,
}

impl Refused {
    /// The text for `PLO_DISCMESSAGE`.
    pub fn text(self) -> &'static str {
        match self {
            Refused::InUse => "Account already in use.",
            Refused::Full => "The server is full.",
        }
    }
}

/// The connection tasks' handle on the world.
pub struct World {
    tx: mpsc::UnboundedSender<WorldIn>,
    online: watch::Receiver<Vec<String>>,
    /// Player id to lower-case account, for an RC asking by id.
    ids: watch::Receiver<BTreeMap<u16, String>>,
    /// The task, until [`World::start`] spawns it.
    task: Mutex<Option<WorldTask>>,
}

impl World {
    /// A world for at most `max_players`. Nothing runs until
    /// [`World::start`], so this can be made outside a tokio runtime.
    pub fn new(max_players: usize, levels: LevelSource) -> Self {
        let (gmaps, warnings) = Gmaps::load(&levels.dir);
        for w in warnings {
            eprintln!("levels: {w}");
        }
        let (tx, rx) = mpsc::unbounded_channel();
        let (online_tx, online) = watch::channel(Vec::new());
        let (ids_tx, ids) = watch::channel(BTreeMap::new());
        World {
            tx,
            online,
            ids,
            task: Mutex::new(Some(WorldTask {
                rx,
                online: online_tx,
                ids: ids_tx,
                max_players,
                levels,
                gmaps,
                loaded: HashMap::new(),
                players: BTreeMap::new(),
                by_account: HashMap::new(),
                last_id: 0,
                saver: None,
                anticheat: None,
                floor: HashMap::new(),
                boards: HashMap::new(),
                horses: HashMap::new(),
                rules: crate::rules::Rules::default(),
                npcs: HashMap::new(),
                last_npc: 0,
                put: HashSet::new(),
                baddies: HashMap::new(),
                leaders: HashMap::new(),
                pending: BTreeMap::new(),
                rcs: BTreeMap::new(),
                npc: None,
                server_npcs: HashMap::new(),
                server_flags: BTreeMap::new(),
                flags_file: None,
                weapons: crate::weapons::Weapons::default(),
                classes: crate::classes::Classes::default(),
                board_rules: None,
                noted: HashSet::new(),
                board_refused: HashSet::new(),
                reload_objects: HashSet::new(),
            })),
        }
    }

    /// Where logged-out players' state goes (the account files). Call
    /// before [`World::start`]; later calls do nothing.
    pub fn set_saver(&self, saver: Saver) {
        if let Some(t) = self.task.lock().unwrap().as_mut() {
            t.saver = Some(saver);
        }
    }

    /// The NPC-server link: the world feeds it, and its messages come to
    /// the world. Call before [`World::start`]; later calls do nothing.
    pub fn set_npc(&self, hub: Arc<Hub>) {
        if let Some(t) = self.task.lock().unwrap().as_mut() {
            hub.attach_world(self.tx.downgrade());
            t.npc = Some(hub);
        }
    }

    /// `PLI_ITEMADD`, `PLI_ITEMDEL` or `PLI_ITEMTAKE` (`item` is 0 for a
    /// delete).
    pub fn item(&self, player: u16, op: ItemOp, x2: u8, y2: u8, item: u8) {
        let _ = self.tx.send(WorldIn::Item {
            player,
            op,
            x2,
            y2,
            item,
        });
    }

    /// The anti-cheat checks to run. Call before [`World::start`]; later
    /// calls do nothing.
    pub fn set_anticheat(&self, ac: Arc<AntiCheat>) {
        if let Some(t) = self.task.lock().unwrap().as_mut() {
            t.anticheat = Some(ac);
        }
    }

    /// `PLI_OPENCHEST`.
    pub fn open_chest(&self, player: u16, x: u8, y: u8) {
        let _ = self.tx.send(WorldIn::OpenChest { player, x, y });
    }

    /// `PLI_FLAGSET` (`set`) or `PLI_FLAGDEL`.
    pub fn flag(&self, player: u16, text: String, set: bool) {
        let _ = self.tx.send(WorldIn::Flag { player, text, set });
    }

    /// Spawn the world task on the current runtime. Later calls do nothing.
    pub fn start(&self) {
        if let Some(task) = self.task.lock().unwrap().take() {
            tokio::spawn(task.run());
        }
    }

    /// Register a logged-in account. `None` when the world task is gone
    /// (the server is shutting down).
    pub async fn join(&self, who: Joining, outbox: Outbox) -> Option<Result<Joined, Refused>> {
        let (reply, answer) = oneshot::channel();
        self.tx.send(WorldIn::Joined { who, outbox, reply }).ok()?;
        answer.await.ok()
    }

    /// `PLI_TRIGGERACTION` (38), as the client sent it.
    pub fn trigger_action(&self, player: u16, raw: &[u8]) {
        let _ = self.tx.send(WorldIn::TriggerAction {
            player,
            raw: raw.to_vec(),
        });
    }

    /// A player's prop update, as the client sent it.
    /// `colors_tail` is the colour bytes a NewWorld beta sent past the
    /// classic five (`others::colors_to_five`).
    pub fn props(&self, player: u16, raw: &[u8], colors_tail: Option<Vec<u8>>) {
        let _ = self.tx.send(WorldIn::Props {
            player,
            raw: raw.to_vec(),
            colors_tail,
        });
    }

    /// `PLI_BADDYPROPS`, as sent.
    /// `PLI_BADDYADD` (17), as sent: a baddy the client puts.
    pub fn baddy_add(&self, player: u16, raw: &[u8]) {
        let _ = self.tx.send(WorldIn::BaddyAdd {
            player,
            raw: raw.to_vec(),
        });
    }

    pub fn baddy_props(&self, player: u16, raw: &[u8]) {
        let _ = self.tx.send(WorldIn::BaddyProps {
            player,
            raw: raw.to_vec(),
        });
    }

    /// Pass `raw` on to the others in the player's level as `out`: a bomb
    /// (`PLI_BOMBADD` 4 to `PLO_BOMBADD` 11, `PLI_BOMBDEL` 5 to
    /// `PLO_BOMBDEL` 12), a shot (`PLI_ARROWADD` 9 to `PLO_ARROWADD` 19),
    /// fire (`PLI_FIRESPY` 10 to `PLO_FIRESPY` 20) or a blast
    /// (`PLI_EXPLOSION` 27 to `PLO_EXPLOSION` 36). Every one but the bomb
    /// removal goes with the sender's id first (`GSHORT`), as GServer-v2
    /// beta4 passes them on in the lab (2026-11-05).
    pub fn relay(&self, player: u16, out: u8, named: bool, raw: &[u8]) {
        let _ = self.tx.send(WorldIn::Relay {
            player,
            out,
            named,
            raw: raw.to_vec(),
        });
    }

    /// NPC Control's class and weapon requests (`nc.rs`). `Done(false)`
    /// when the world task is gone.
    pub async fn nc_store(&self, op: crate::nc::StoreOp) -> crate::nc::StoreAnswer {
        let (reply, answer) = oneshot::channel();
        if self.tx.send(WorldIn::NcStore { op, reply }).is_err() {
            return crate::nc::StoreAnswer::Done(false);
        }
        answer.await.unwrap_or(crate::nc::StoreAnswer::Done(false))
    }

    /// A shot, as sent (`shoot.rs`).
    pub fn shoot(&self, player: u16, two: bool, raw: &[u8]) {
        let _ = self.tx.send(WorldIn::Shoot {
            player,
            two,
            raw: raw.to_vec(),
        });
    }

    /// `PLI_NPCWEAPONDEL`: the rest is the weapon's name.
    pub fn npc_weapon_del(&self, player: u16, raw: &[u8]) {
        let name = latin1_text(raw).trim().to_string();
        if !name.is_empty() {
            let _ = self.tx.send(WorldIn::NpcWeaponDel { player, name });
        }
    }

    /// `PLI_BOARDMODIFY` (1), as sent.
    pub fn board_modify(&self, player: u16, raw: &[u8]) {
        let _ = self.tx.send(WorldIn::BoardModify {
            player,
            raw: raw.to_vec(),
        });
    }

    /// `PLI_HORSEADD` (`add`) or `PLI_HORSEDEL`, as sent (`horses.rs`).
    pub fn horse(&self, player: u16, add: bool, raw: &[u8]) {
        let _ = self.tx.send(WorldIn::Horse {
            player,
            add,
            raw: raw.to_vec(),
        });
    }

    /// `PLI_TOALL`, as sent: passed to everyone else online as
    /// `PLO_TOALL` (13), the sender's id first. Both 1999 servers do so.
    pub fn toall(&self, player: u16, raw: &[u8]) {
        let _ = self.tx.send(WorldIn::ToAll {
            player,
            raw: raw.to_vec(),
        });
    }

    /// `PLI_PUTNPC`, read, with the script file's text (`putnpc.rs`).
    pub fn put_npc(&self, player: u16, put: crate::putnpc::Put, script: String) {
        let _ = self.tx.send(WorldIn::PutNpc {
            player,
            put,
            script,
        });
    }

    /// `PLI_NPCDEL` (`putnpc.rs`).
    pub fn npc_del(&self, player: u16, npc: u32) {
        let _ = self.tx.send(WorldIn::NpcDel { player, npc });
    }

    /// The game rules and their times (`rules.rs`). The world starts with
    /// the defaults.
    pub fn set_rules(&self, rules: crate::rules::Rules) {
        let _ = self.tx.send(WorldIn::SetRules(rules));
    }

    /// `PLI_HURTPLAYER`, as sent.
    pub fn hurt_player(&self, player: u16, raw: &[u8]) {
        let _ = self.tx.send(WorldIn::HurtPlayer {
            player,
            raw: raw.to_vec(),
        });
    }

    /// `PLI_CLAIMPKER`, as sent.
    pub fn claim_pker(&self, player: u16, raw: &[u8]) {
        let _ = self.tx.send(WorldIn::ClaimPker {
            player,
            raw: raw.to_vec(),
        });
    }

    /// `PLI_BADDYHURT`, as sent.
    pub fn baddy_hurt(&self, player: u16, raw: &[u8]) {
        let _ = self.tx.send(WorldIn::BaddyHurt {
            player,
            raw: raw.to_vec(),
        });
    }

    /// `PLI_NPCPROPS`, as sent.
    pub fn npc_props(&self, player: u16, raw: &[u8]) {
        let _ = self.tx.send(WorldIn::NpcProps {
            player,
            raw: raw.to_vec(),
        });
    }

    /// A link request.
    pub fn warp(&self, w: Warp) {
        let _ = self.tx.send(WorldIn::LevelWarp(w));
    }

    /// A gmap neighbour request.
    pub fn adjacent(&self, player: u16, level: String, mod_time: u64) {
        let _ = self.tx.send(WorldIn::Adjacent {
            player,
            level,
            mod_time,
        });
    }

    /// The player's connection closed.
    pub fn left(&self, player: u16) {
        let _ = self.tx.send(WorldIn::Left { player });
    }

    /// Write every online player's state to their account, as a logout
    /// would, and return how many were saved. The players stay online;
    /// the server calls this when it stops, before the connections drop.
    pub async fn save_all(&self) -> usize {
        let (reply, answer) = oneshot::channel();
        if self.tx.send(WorldIn::SaveAll { reply }).is_err() {
            return 0;
        }
        answer.await.unwrap_or(0)
    }

    /// List an RC that logged in. Its id, or `None` when no id is free or
    /// the world task is gone.
    pub async fn rc_join(
        &self,
        account: String,
        nick: Option<Vec<u8>>,
        outbox: Outbox,
    ) -> Option<u16> {
        let (reply, answer) = oneshot::channel();
        self.tx
            .send(WorldIn::RcJoined {
                account,
                nick,
                outbox,
                reply,
            })
            .ok()?;
        answer.await.ok().flatten()
    }

    /// What an RC sent.
    pub fn rc_event(&self, rc: u16, ev: crate::rc::RcEvent) {
        let _ = self.tx.send(WorldIn::Rc { rc, ev });
    }

    /// An RC's link closed.
    pub fn rc_left(&self, rc: u16) {
        let _ = self.tx.send(WorldIn::RcLeft { rc });
    }

    /// Accounts online now, lower-case and sorted. Updated by the world
    /// task after each join and leave.
    pub fn online_accounts(&self) -> Vec<String> {
        self.online.borrow().clone()
    }

    /// The account (lower case) of the player with `id`, if one is online.
    pub fn account_of(&self, id: u16) -> Option<String> {
        self.ids.borrow().get(&id).cloned()
    }

    /// [`WorldIn::Snapshot`], from a blocking thread (not a runtime one).
    pub fn snapshot_blocking(&self, account: &str) -> Option<Leaving> {
        let (reply, answer) = oneshot::channel();
        self.tx
            .send(WorldIn::Snapshot {
                account: account.to_ascii_lowercase(),
                reply,
            })
            .ok()?;
        answer.blocking_recv().ok().flatten()
    }

    /// [`WorldIn::ThreeD`].
    pub fn three_d(&self, player: u16, linked: bool) {
        let _ = self.tx.send(WorldIn::ThreeD { player, linked });
    }

    /// [`WorldIn::PushFiles`].
    pub fn push_files(&self, player: u16, files: Vec<crate::files::Found>) {
        let _ = self.tx.send(WorldIn::PushFiles { player, files });
    }

    /// [`WorldIn::LevelRoster`]: the answer comes on the receiver.
    pub fn level_roster(
        &self,
        players: Vec<u16>,
    ) -> oneshot::Receiver<Vec<(u16, Vec<LevelPlayer>)>> {
        let (reply, answer) = oneshot::channel();
        let _ = self.tx.send(WorldIn::LevelRoster { players, reply });
        answer
    }

    /// [`WorldIn::ServerFlags`], from a blocking thread.
    pub fn server_flags_blocking(&self) -> Vec<String> {
        let (reply, answer) = oneshot::channel();
        if self.tx.send(WorldIn::ServerFlags { reply }).is_err() {
            return Vec::new();
        }
        answer.blocking_recv().unwrap_or_default()
    }

    /// [`WorldIn::SetServerFlags`], from a blocking thread. Returns once
    /// the world has them.
    pub fn set_server_flags_blocking(&self, flags: Vec<String>) {
        let (reply, answer) = oneshot::channel();
        if self
            .tx
            .send(WorldIn::SetServerFlags { flags, reply })
            .is_ok()
        {
            let _ = answer.blocking_recv();
        }
    }

    /// The world's weapon folder (`weapons/`): read now, and new weapons
    /// a player takes from an NPC are written there. Call before
    /// [`World::start`]; later calls do nothing.
    pub fn set_weapons_dir(&self, dir: PathBuf) {
        if let Some(t) = self.task.lock().unwrap().as_mut() {
            t.weapons = crate::weapons::Weapons::load(&dir);
        }
    }

    /// The world's board rules (`config/boardrules.txt`, `board.rs`), for
    /// the anti-cheat's board check. A line that does not read is logged
    /// and left out; no file means no check. Call before [`World::start`].
    pub fn set_board_rules_file(&self, path: PathBuf) {
        let Some((rules, warnings)) = crate::board::BoardRules::load(&path) else {
            return;
        };
        for w in warnings {
            eprintln!("{w}");
        }
        if let Some(t) = self.task.lock().unwrap().as_mut() {
            t.board_rules = Some(rules);
        }
    }

    /// `PLI_WEAPONADD` (33), as sent.
    pub fn weapon_add(&self, player: u16, raw: &[u8]) {
        let _ = self.tx.send(WorldIn::WeaponAdd {
            player,
            raw: raw.to_vec(),
        });
    }

    /// A weapon by name: a 3D client's getweapon (`graal3d`).
    pub fn give_weapon(&self, player: u16, name: &[u8]) {
        let _ = self.tx.send(WorldIn::GiveWeapon {
            player,
            name: name.to_vec(),
        });
    }

    /// `PLI_TOWEAPON` (25), as sent.
    pub fn weapon_upload(&self, player: u16, raw: &[u8]) {
        let _ = self.tx.send(WorldIn::ToWeapon {
            player,
            raw: raw.to_vec(),
        });
    }

    /// `PLI_UPDATESCRIPT` (158), as sent.
    pub fn update_script(&self, player: u16, raw: &[u8]) {
        let _ = self.tx.send(WorldIn::UpdateScript {
            player,
            raw: raw.to_vec(),
        });
    }

    /// `PLI_UPDATECLASS` (161), as sent.
    pub fn update_class(&self, player: u16, raw: &[u8]) {
        let _ = self.tx.send(WorldIn::UpdateClass {
            player,
            raw: raw.to_vec(),
        });
    }

    /// The world's class folder (`scripts/`): read now. Call before
    /// [`World::start`]; later calls do nothing.
    pub fn set_scripts_dir(&self, dir: PathBuf) {
        if let Some(t) = self.task.lock().unwrap().as_mut() {
            t.classes = crate::classes::Classes::load(&dir);
        }
    }

    /// `PLI_PRIVATEMESSAGE` (28), as sent.
    pub fn private_message(&self, player: u16, raw: &[u8]) {
        let _ = self.tx.send(WorldIn::PrivateMessage {
            player,
            raw: raw.to_vec(),
        });
    }

    /// `PLI_REQUESTUPDATEBOARD` (130), as sent.
    pub fn request_board(&self, player: u16, raw: &[u8]) {
        let _ = self.tx.send(WorldIn::RequestBoard {
            player,
            raw: raw.to_vec(),
        });
    }

    /// Where the server flags are kept (`config/serverflags.txt`, one
    /// `name=value` a line): read now, written on every change. Call
    /// before [`World::start`]; later calls do nothing.
    pub fn set_server_flags_file(&self, path: PathBuf) {
        if let Some(t) = self.task.lock().unwrap().as_mut() {
            if let Ok(text) = std::fs::read_to_string(&path) {
                for l in text.lines().map(str::trim).filter(|l| !l.is_empty()) {
                    // Clients and scripts read server flags as server.x
                    // (serverr.x read-only); a bare name is sent as it is.
                    if !l.starts_with("server.") && !l.starts_with("serverr.") {
                        eprintln!(
                            "{}: {l:?} has no server. prefix; clients see it under that bare name",
                            path.display()
                        );
                    }
                    let (n, v) = split_flag(l);
                    t.server_flags.insert(n, v);
                }
            }
            t.flags_file = Some(path);
        }
    }

    /// [`WorldIn::RcPropsSet`], from a blocking thread. Whether the player
    /// was online and got it.
    pub fn rc_props_set_blocking(&self, set: crate::rcprops::Set) -> bool {
        let (reply, answer) = oneshot::channel();
        if self.tx.send(WorldIn::RcPropsSet { set, reply }).is_err() {
            return false;
        }
        answer.blocking_recv().unwrap_or(false)
    }

    /// The id of the player online with `account`, without case.
    pub fn id_of(&self, account: &str) -> Option<u16> {
        self.ids
            .borrow()
            .iter()
            .find(|(_, a)| a.eq_ignore_ascii_case(account))
            .map(|(&id, _)| id)
    }
}

/// One RC as the world lists it.
/// An RC's nickname as players see it: the account in capitals, whatever
/// nickname the RC set, as GServer-v2 beta4 lists a real RC2 (lab run
/// 2026-11-12: account `xrc` listed and named on PMs as `XRC`).
fn rc_player_nick(account: &str) -> Vec<u8> {
    crate::wire::latin1(&account.to_uppercase())
}

struct OnlineRc {
    /// The account name as the account file has it.
    account: String,
    /// Its name in the list and on RC chat, a `GSTRING`
    /// (`rc::rc_nick`).
    nick: Vec<u8>,
    outbox: Outbox,
}

/// Each asked-for player and the others in its level.
pub type Roster = Vec<(u16, Vec<LevelPlayer>)>;

/// A player in another player's level, as the 3D side shows it.
#[derive(Debug, Clone, PartialEq)]
pub struct LevelPlayer {
    pub id: u16,
    /// Lower case.
    pub account: String,
    pub nick: Vec<u8>,
    pub chat: Vec<u8>,
    /// Tiles.
    pub x: f32,
    pub y: f32,
}

/// One player as the world holds them.
struct Online {
    /// Lower-case account name.
    account: String,
    version: ClientVersion,
    /// What this player's writes depend on, resolved at login.
    profile: ClientProfile,
    gen: EncryptionGen,
    /// Lower-case name of the level the player is in.
    level: String,
    /// The gmap the player plays that level as a cell of.
    gmap: Option<Place>,
    /// A 3D client is linked for this player (`graal3d`). Its client runs
    /// no GS1 level NPCs or baddies, so it leads a level only when no 2D
    /// player is there (lab, 2026-11-26).
    three_d: bool,
    /// The levels (lower-case) this connection was sent in full as the
    /// player's own gmap level; walking back into one sends its name.
    entered: HashSet<String>,
    props: Props,
    /// Chests this account has opened: level (lower case), x, y.
    opened: HashSet<(String, u8, u8)>,
    /// Player flags by name; the value is empty for a bare flag.
    flags: BTreeMap<String, String>,
    /// Players killed, the account's count included.
    kills: u32,
    /// Deaths, the account's count included.
    deaths: u32,
    /// When the player's alignment next rises (`alignment_time`).
    ap_at: Option<Instant>,
    /// When the player-killer flag (status bit 0x20) a build before 1.3
    /// set with prop 25 runs out (`rules = 1999`).
    pk_until: Option<Instant>,
    /// The weapons the player holds, as the account file names them.
    weapons: Vec<String>,
    /// A staff account: skips the checks the admin made `staff exempt`.
    staff: bool,
    /// The machine ids from the login line, for an anti-cheat ban.
    machines: Vec<String>,
    /// The anti-cheat's view: the last accepted position in gmap
    /// coordinates, and recent violations.
    walk: Walk,
    score: Score,
    /// The spot the player warped from, until their first position after
    /// the warp: a queued props message may still name it.
    stale: Option<(f32, f32)>,
    outbox: Outbox,
}

impl Online {
    /// What goes back to the account file.
    fn leaving(&self) -> Leaving {
        let mut chests: Vec<_> = self.opened.iter().cloned().collect();
        chests.sort();
        Leaving {
            account: self.account.clone(),
            level: self.level.clone(),
            x: self.props.x(),
            y: self.props.y(),
            props: self.props.values().clone(),
            kills: self.kills,
            deaths: self.deaths,
            weapons: self.weapons.clone(),
            chests,
            flags: self
                .flags
                .iter()
                .map(|(n, v)| {
                    if v.is_empty() {
                        n.clone()
                    } else {
                        format!("{n}={v}")
                    }
                })
                .collect(),
        }
    }

    /// The position in gmap-global tiles (level-local off a gmap).
    fn global(&self) -> GlobalPos {
        let cell = self.gmap.as_ref().map_or((0, 0), |g| g.cell);
        LocalPos::new(self.props.x().unwrap_or(0.0), self.props.y().unwrap_or(0.0)).to_global(cell)
    }
}

/// What the world knows of a player who logged out, for the account file.
#[derive(Debug, Clone, Default)]
pub struct Leaving {
    /// Lower-case account name.
    pub account: String,
    /// The level the player was in (its name in lower case).
    pub level: String,
    pub x: Option<f32>,
    pub y: Option<f32>,
    /// Own props in the 2.22 encoding, by id (no position).
    pub props: BTreeMap<u8, Vec<u8>>,
    pub chests: Vec<(String, u8, u8)>,
    pub flags: Vec<String>,
    /// Players killed, the account's count included.
    pub kills: u32,
    /// Deaths, the account's count included.
    pub deaths: u32,
    /// The weapons the player holds.
    pub weapons: Vec<String>,
}

impl Leaving {
    /// Put the player's state into their account: level, position, the
    /// counted props (hearts, rupees, arrows, bombs, glove), opened chests
    /// and flags. The password and the rest are left as they are.
    pub fn apply_to(&self, a: &mut crate::accounts::Account) {
        if !self.level.is_empty() {
            a.level = self.level.clone();
        }
        if let Some(x) = self.x {
            a.x = x;
        }
        if let Some(y) = self.y {
            a.y = y;
        }
        let byte = |id: u8| match self.props.get(&id).map(Vec::as_slice) {
            Some([v, ..]) => Some(v.wrapping_sub(0x20)),
            _ => None,
        };
        if let Some(v) = byte(1) {
            a.max_hp = v;
        }
        if let Some(v) = byte(2) {
            a.hp = f32::from(v) / 2.0;
        }
        // Prop 3 holds 2,097,151 at most, so a count at that cap may be a
        // bigger one cut short for the client: keep the account's then,
        // or a session would save the cap over it (#163).
        if let Some(v) = self.props.get(&3) {
            let r = seihai_core::protocol::read_gint3(v).map_or(0, |r| r as u32);
            if !(r == crate::burst::MAX_GRALATS_3 && a.rupees > r) {
                a.rupees = r;
            }
        }
        if let Some(v) = byte(4) {
            a.arrows = v;
        }
        if let Some(v) = byte(5) {
            a.bombs = v;
        }
        if let Some(v) = byte(6) {
            a.glove = v;
        }
        if let Some(v) = byte(ALIGNMENT) {
            a.alignment = v.min(100);
        }
        // COLORS: the classic five, and a NewWorld beta's last three when
        // the world holds 8 (`Props::apply_colors`).
        if let Some(v) = self.props.get(&COLORS_PROP) {
            let c: Vec<u8> = v.iter().map(|b| b.wrapping_sub(0x20)).collect();
            if let Some(five) = c.get(..5) {
                a.colors.copy_from_slice(five);
                a.colors_nw = c.get(5..8).and_then(|t| t.try_into().ok());
            }
        }
        a.kills = self.kills;
        a.deaths = self.deaths;
        a.chests = self.chests.clone();
        a.flags = self.flags.clone();
        a.weapons = self.weapons.clone();
    }
}

/// What a player did with an item on the floor.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ItemOp {
    /// `PLI_ITEMADD` (12): rolled from a bush or laid (1.38 on).
    Add,
    /// `PLI_ITEMDEL` (13): gone from the floor (taken by a build before
    /// 1.38, which gives itself the item).
    Del,
    /// `PLI_ITEMTAKE` (32): taken; the server gives the item.
    Take,
}

/// An item lying in a level.
#[derive(Debug, Clone)]
struct FloorItem {
    x2: u8,
    y2: u8,
    item: u8,
    /// When the clients have dropped it, with some slack for a late take.
    until: Instant,
}

/// How long an item lies: the clients' 164 ticks of 50 ms, and 2 s more
/// for a take that crosses the timeout on the wire.
fn item_life() -> Duration {
    TICK * seihai_core::items::ITEM_LIFE as u32 + Duration::from_secs(2)
}

/// Where the world hands a player's state when they log out.
pub type Saver = Box<dyn Fn(Leaving) + Send>;

/// The world's own state, owned by its task.
pub struct WorldTask {
    rx: mpsc::UnboundedReceiver<WorldIn>,
    online: watch::Sender<Vec<String>>,
    ids: watch::Sender<BTreeMap<u16, String>>,
    max_players: usize,
    levels: LevelSource,
    gmaps: Gmaps,
    /// Levels read so far, by lower-case name.
    loaded: HashMap<String, Arc<Level>>,
    players: BTreeMap<u16, Online>,
    /// Lower-case account name to player id.
    by_account: HashMap<String, u16>,
    last_id: u16,
    /// Prop changes since the last tick, merged per player.
    pending: BTreeMap<u16, Change>,
    saver: Option<Saver>,
    /// The anti-cheat policy and log; no checks without it.
    anticheat: Option<Arc<AntiCheat>>,
    /// Items lying in each level (lower-case name).
    floor: HashMap<String, Vec<FloorItem>>,
    /// Tile changes to each level's board (lower-case name), `board.rs`.
    boards: HashMap<String, crate::board::Changes>,
    /// Horses left in each level (lower-case name), `horses.rs`.
    horses: HashMap<String, crate::horses::Horses>,
    /// The game rules and their times.
    rules: crate::rules::Rules,
    /// The NPCs of each level read so far (lower-case name).
    npcs: HashMap<String, Vec<Npc>>,
    last_npc: u32,
    /// The NPCs clients put (`putnpc.rs`), by id.
    put: HashSet<u32>,
    /// The baddies of each level read so far (lower-case name).
    baddies: HashMap<String, Vec<Baddy>>,
    /// Who leads each level (lower-case name): their client runs its
    /// baddies. An entry whose player has left the level is stale.
    leaders: HashMap<String, u16>,
    /// The RCs logged in, by id. Their ids come from the players' space.
    rcs: BTreeMap<u16, OnlineRc>,
    /// The NPC-server link, fed from here.
    npc: Option<Arc<Hub>>,
    /// Server NPCs by the NPC-server's id.
    server_npcs: HashMap<u32, ServerNpc>,
    /// Server flags (`server.` names) by name; the value may be empty.
    server_flags: BTreeMap<String, String>,
    /// Where the server flags are kept, if anywhere.
    flags_file: Option<PathBuf>,
    /// The world's weapons (`weapons/`).
    weapons: crate::weapons::Weapons,
    /// The world's classes (`scripts/`).
    classes: crate::classes::Classes,
    /// The world's board rules (`config/boardrules.txt`), for the board
    /// check; `None` without the file.
    board_rules: Option<crate::board::BoardRules>,
    /// Link messages already logged as not passed on.
    noted: HashSet<&'static str>,
    /// Players and levels already logged for a board change past
    /// `board::MAX_CHANGES`.
    board_refused: HashSet<(u16, String)>,
    /// Levels whose file changed while players were in them: their NPCs
    /// and baddies are read again once the level is empty.
    reload_objects: HashSet<String>,
}

impl WorldTask {
    /// Handle events until every [`World`] handle is gone.
    pub async fn run(mut self) {
        let mut tick = tokio::time::interval(TICK);
        tick.set_missed_tick_behavior(tokio::time::MissedTickBehavior::Delay);
        let mut check = tokio::time::interval(LEVEL_CHECK);
        check.set_missed_tick_behavior(tokio::time::MissedTickBehavior::Delay);
        loop {
            tokio::select! {
                ev = self.rx.recv() => match ev {
                    Some(ev) => self.handle(ev),
                    None => break,
                },
                _ = tick.tick() => {
                    self.flush();
                    let now = Instant::now();
                    self.baddy_timers(now);
                    self.board_timers(now);
                    self.horse_timers(now);
                    self.alignment_timers(now);
                    self.pk_timers(now);
                }
                _ = check.tick() => self.check_levels(),
            }
        }
    }

    fn handle(&mut self, ev: WorldIn) {
        // Who is in which level changes below: what moved so far goes out
        // to the receivers it was meant for, first.
        if !matches!(ev, WorldIn::Props { .. }) {
            self.flush();
        }
        match ev {
            WorldIn::Joined { who, outbox, reply } => {
                let key = who.account.to_ascii_lowercase();
                let answer = self.join(&key, who.version, who.gen, outbox).map(|id| {
                    let level = self.level(&who.level);
                    let gmap = self.gmap_of(who.version, &level.name);
                    if let Some(p) = self.players.get_mut(&id) {
                        p.level = level.name.to_ascii_lowercase();
                        p.props.apply_colors(
                            &who.props,
                            ClientVersion::V222,
                            who.colors_tail.as_deref(),
                        );
                        // Original 1.28 introductions carry nickname and
                        // level (#132); own_props does not emit prop 20.
                        p.props.set_level(&level.name);
                        if let Some(ip) = who.ip {
                            p.props.set_ipaddr(ip);
                        }
                        p.gmap = gmap.clone();
                        if gmap.is_some() {
                            p.entered.insert(p.level.clone());
                        }
                        p.opened = who.chests.iter().cloned().collect();
                        p.kills = who.kills;
                        p.deaths = who.deaths;
                        p.ap_at = (!self.rules.alignment_time.is_zero())
                            .then(|| Instant::now() + self.rules.alignment_time);
                        p.weapons = who.weapons.clone();
                        p.staff = who.staff;
                        p.machines = who.machines.clone();
                        p.flags = who.flags.iter().map(|f| split_flag(f)).collect();
                        let g = p.global();
                        p.walk = Walk::at(g.x, g.y, Instant::now());
                    }
                    let key = level.name.to_ascii_lowercase();
                    let leader = self
                        .leader_of(&key)
                        .is_none_or(|l| l == id || self.leads_3d(l));
                    if leader {
                        self.leaders.insert(key, id);
                    }
                    let level = self.view(id, &level);
                    Joined {
                        id,
                        level,
                        gmap,
                        leader,
                    }
                });
                let new_id = answer.as_ref().ok().map(|j| j.id);
                let level_name = answer.as_ref().ok().map(|j| j.level.name.clone());
                match (reply.send(answer), new_id) {
                    (Ok(()), Some(id)) => {
                        if let (Some(hub), Some(level)) = (&self.npc, &level_name) {
                            hub.joined(id, &who.name, level, &with_id(&who.props, id));
                        }
                        self.send_server_flags(id);
                        self.send_weapons(id);
                        self.meet(id);
                    }
                    // The connection closed while it waited: the id goes
                    // straight back, before anyone heard of it.
                    (Err(_), Some(id)) => {
                        if let Some(p) = self.players.remove(&id) {
                            self.by_account.remove(&p.account);
                            self.publish();
                        }
                    }
                    _ => {}
                }
            }
            WorldIn::Left { player } => self.leave(player),
            WorldIn::ThreeD { player, linked } => {
                let Some(p) = self.players.get_mut(&player) else {
                    return;
                };
                p.three_d = linked;
                let level = p.level.clone();
                if linked && self.leader_of(&level) == Some(player) {
                    self.lead_from_2d(&level);
                }
            }
            WorldIn::PushFiles { player, files } => {
                if let Some(p) = self.players.get(&player) {
                    for f in files {
                        let frames = crate::files::offer(
                            p.profile,
                            f.name.as_bytes(),
                            &f.name,
                            Some(&f),
                            None,
                            None,
                        );
                        if !frames.is_empty() {
                            let _ = p.outbox.send(frames);
                        }
                    }
                }
            }
            WorldIn::LevelRoster { players, reply } => {
                let out = players
                    .into_iter()
                    .filter_map(|id| {
                        let me = self.players.get(&id)?;
                        let others = self
                            .players
                            .iter()
                            .filter(|(o, p)| **o != id && p.level == me.level)
                            .map(|(o, p)| LevelPlayer {
                                id: *o,
                                account: p.account.clone(),
                                nick: p
                                    .props
                                    .values()
                                    .get(&0)
                                    .and_then(|r| gstring(r))
                                    .map_or_else(Vec::new, <[u8]>::to_vec),
                                chat: p
                                    .props
                                    .values()
                                    .get(&CURCHAT)
                                    .and_then(|r| gstring(r))
                                    .map_or_else(Vec::new, <[u8]>::to_vec),
                                x: p.props.x().unwrap_or(0.0),
                                y: p.props.y().unwrap_or(0.0),
                            })
                            .collect();
                        Some((id, others))
                    })
                    .collect();
                let _ = reply.send(out);
            }
            WorldIn::Snapshot { account, reply } => {
                let l = self
                    .by_account
                    .get(&account)
                    .and_then(|id| self.players.get(id))
                    .map(Online::leaving);
                let _ = reply.send(l);
            }
            WorldIn::ServerFlags { reply } => {
                let _ = reply.send(
                    self.server_flags
                        .iter()
                        .map(|(n, v)| flag_text(n, v))
                        .collect(),
                );
            }
            WorldIn::SetServerFlags { flags, reply } => {
                self.set_server_flags(&flags);
                let _ = reply.send(());
            }
            WorldIn::RcPropsSet { set, reply } => {
                let id = self
                    .by_account
                    .get(&set.account.to_ascii_lowercase())
                    .copied();
                if let Some(id) = id {
                    self.rc_props_set(id, &set);
                }
                let _ = reply.send(id.is_some());
            }
            WorldIn::SaveAll { reply } => {
                let mut n = 0;
                if let Some(save) = &self.saver {
                    for p in self.players.values() {
                        save(p.leaving());
                        n += 1;
                    }
                }
                let _ = reply.send(n);
            }
            WorldIn::Props {
                player,
                raw,
                colors_tail,
            } => self.props(player, &raw, colors_tail.as_deref()),
            WorldIn::TriggerAction { player, raw } => self.trigger_action(player, &raw),
            WorldIn::NpcProps { player, raw } => self.npc_props(player, &raw),
            WorldIn::BaddyProps { player, raw } => self.baddy_props(player, &raw),
            WorldIn::BaddyAdd { player, raw } => self.baddy_add(player, &raw),
            WorldIn::BaddyHurt { player, raw } => self.baddy_hurt(player, &raw),
            WorldIn::HurtPlayer { player, raw } => self.hurt_player(player, &raw),
            WorldIn::ClaimPker { player, raw } => self.claim_pker(player, &raw),
            WorldIn::Relay {
                player,
                out,
                named,
                raw,
            } => self.relay(player, out, named, &raw),
            WorldIn::Shoot { player, two, raw } => self.shoot(player, two, &raw),
            WorldIn::NcStore { op, reply } => {
                let _ = reply.send(self.nc_store(op));
            }
            WorldIn::NpcWeaponDel { player, name } => {
                if let Some(p) = self.players.get_mut(&player) {
                    p.weapons.retain(|w| !w.eq_ignore_ascii_case(&name));
                }
            }
            WorldIn::LevelWarp(w) => self.warp(w),
            WorldIn::BoardModify { player, raw } => self.board_modify(player, &raw),
            WorldIn::Horse { player, add, raw } => self.horse(player, add, &raw),
            WorldIn::ToAll { player, raw } => self.toall(player, &raw),
            WorldIn::PutNpc {
                player,
                put,
                script,
            } => self.put_npc(player, &put, &script),
            WorldIn::NpcDel { player, npc } => self.npc_del(player, npc),
            WorldIn::SetRules(r) => self.rules = r,
            WorldIn::OpenChest { player, x, y } => self.open_chest(player, x, y),
            WorldIn::Item {
                player,
                op,
                x2,
                y2,
                item,
            } => self.item(player, op, x2, y2, item),
            WorldIn::Flag { player, text, set } => {
                if let Some(p) = self.players.get_mut(&player) {
                    let (name, value) = split_flag(&text);
                    let lowered = gs1_flag(&name).map(str::to_string);
                    let name = lowered.clone().unwrap_or(name);
                    if !name.is_empty() {
                        if set {
                            p.flags.insert(name.clone(), value.clone());
                        } else {
                            p.flags.remove(&name);
                        }
                        // A lowered GS1 flag is the plain flag for every
                        // script that reads it, so the client is told the
                        // plain name at once, as after a relogin.
                        if lowered.is_some() {
                            let (id, text) = if set {
                                (PLO_FLAGSET, flag_text(&name, &value))
                            } else {
                                (PLO_FLAGDEL, name)
                            };
                            if p.profile.reads(id) {
                                let m = crate::wire::msg(id, &crate::wire::latin1(&text));
                                let _ = p.outbox.send(vec![m]);
                            }
                        }
                    }
                }
            }
            WorldIn::Adjacent {
                player,
                level,
                mod_time,
            } => self.adjacent(player, &level, mod_time),
            WorldIn::RcJoined {
                account,
                nick,
                outbox,
                reply,
            } => {
                let id = self.take_id();
                if let Some(id) = id {
                    let nick = crate::rc::rc_nick(&account, nick.as_deref());
                    self.rcs.insert(
                        id,
                        OnlineRc {
                            account,
                            nick,
                            outbox,
                        },
                    );
                }
                if reply.send(id).is_ok() {
                    if let Some(id) = id {
                        self.rc_in(id);
                    }
                } else if let Some(id) = id {
                    self.rcs.remove(&id);
                }
            }
            WorldIn::Rc { rc, ev } => self.rc_event(rc, ev),
            WorldIn::RcLeft { rc } => {
                if self.rcs.remove(&rc).is_some() {
                    self.to_rcs(None, Some(crate::rc::delplayer(rc)));
                    // Off the players' lists, as a player who logs out.
                    for p in self.players.values() {
                        let gone = &Change::default();
                        if let Some(m) = others::message(p.profile, rc, gone, &others::LOGGED_OUT) {
                            let _ = p.outbox.send(vec![m]);
                        }
                    }
                }
            }
            WorldIn::FromNpc(m) => self.apply_npc(m),
            WorldIn::WeaponAdd { player, raw } => self.weapon_add(player, &raw),
            WorldIn::GiveWeapon { player, name } => self.add_weapon(player, &name),
            WorldIn::ToWeapon { player, raw } => self.weapon_upload(player, &raw),
            WorldIn::UpdateScript { player, raw } => self.update_script(player, &raw),
            WorldIn::UpdateClass { player, raw } => self.update_class(player, &raw),
            WorldIn::PrivateMessage { player, raw } => self.player_pm(player, &raw),
            WorldIn::RequestBoard { player, raw } => self.request_board(player, &raw),
            WorldIn::NpcGone => self.npc_gone(),
        }
    }

    /// What RC `rc` sent. A player id that is not online (or is an RC) is
    /// passed over, as the fork did; the RC gets nothing back.
    fn rc_event(&mut self, rc: u16, ev: crate::rc::RcEvent) {
        use crate::rc::RcEvent;
        let Some(r) = self.rcs.get_mut(&rc) else {
            return;
        };
        match ev {
            RcEvent::Nick(nick) => {
                r.nick = crate::rc::rc_nick(&r.account, Some(&nick));
                let entry = self.rc_entry(rc);
                self.to_rcs(Some(rc), entry);
            }
            RcEvent::Chat(text) => {
                let line = crate::rc::chat_line(&r.nick, &text);
                self.to_rcs(None, Some(line));
            }
            RcEvent::Pm { to, text } => {
                let nick = rc_player_nick(&r.account);
                let account = crate::wire::latin1(&r.account);
                let mut done = HashSet::new();
                for id in to {
                    let Some(p) = self.players.get(&id).filter(|_| done.insert(id)) else {
                        continue;
                    };
                    let m = others::private_message(p.profile, rc, &nick, &account, &text);
                    if !m.is_empty() {
                        let _ = p.outbox.send(vec![m]);
                    }
                }
            }
            RcEvent::AdminAll(text) => {
                let m = crate::rc::admin_message(&r.account, &text);
                for p in self.players.values() {
                    if p.profile.reads(crate::rc::PLO_RC_ADMINMESSAGE) {
                        let _ = p.outbox.send(vec![m.clone()]);
                    }
                }
            }
            RcEvent::AdminTo(id, text) => {
                let m = crate::rc::admin_message(&r.account, &text);
                if let Some(p) = self.players.get(&id) {
                    if p.profile.reads(crate::rc::PLO_RC_ADMINMESSAGE) {
                        let _ = p.outbox.send(vec![m]);
                    }
                }
            }
            // The connection carries these out.
            RcEvent::Account(_)
            | RcEvent::Files(_)
            | RcEvent::Server(_)
            | RcEvent::NpcServerQuery(_) => {}
            RcEvent::Kick(id) => {
                // The connection says why and closes; its leave lists the
                // player out for every RC.
                if let Some(p) = self.players.get(&id) {
                    let _ = p.outbox.send(Vec::new());
                }
            }
            RcEvent::Warp { id, level, x2, y2 } => {
                // As an NPC-server warp: no warp check; a level change
                // lists the player again for every RC (`meet`).
                // RC half-tiles are level-local for the destination.
                self.warp_to(
                    Warp {
                        player: id,
                        level: latin1_text(&level),
                        at: LocalPos::new(f32::from(x2) / 2.0, f32::from(y2) / 2.0),
                        mod_time: None,
                    },
                    true,
                );
            }
        }
    }

    /// RC `id` is in: it gets the list (the NPC-Server at
    /// [`NPC_SERVER_ID`], every player and every other RC), the other RCs
    /// get its entry, and every RC hears of it on RC chat.
    fn rc_in(&self, id: u16) {
        let Some(me) = self.rcs.get(&id) else {
            return;
        };
        let mut list = crate::rc::npcserver_entry(NPC_SERVER_ID);
        for p in self.players.keys().filter_map(|&p| self.player_entry(p)) {
            list.extend(p);
        }
        for &other in self.rcs.keys().filter(|&&r| r != id) {
            list.extend(self.rc_entry(other).unwrap_or_default());
        }
        let _ = me.outbox.send(vec![list]);
        self.to_rcs(Some(id), self.rc_entry(id));
        self.rc_to_players(id);
        let line = crate::wire::latin1(&format!("New RC: {}", me.account));
        self.to_rcs(None, Some(crate::wire::msg(crate::rc::PLO_RC_CHAT, &line)));
    }

    /// Player `id`'s entry in an RC's list (`PLO_ADDPLAYER`).
    fn player_entry(&self, id: u16) -> Option<Vec<u8>> {
        let p = self.players.get(&id)?;
        let level = self.loaded.get(&p.level).map_or(&p.level, |l| &l.name);
        let nick = p
            .props
            .values()
            .get(&0)
            .cloned()
            .unwrap_or_else(|| vec![0x20]);
        Some(crate::rc::addplayer(
            id,
            &crate::wire::latin1(&p.account),
            &crate::wire::latin1(level),
            &nick,
        ))
    }

    /// RC `id`'s entry in another RC's list.
    fn rc_entry(&self, id: u16) -> Option<Vec<u8>> {
        let r = self.rcs.get(&id)?;
        Some(crate::rc::addplayer(
            id,
            &crate::wire::latin1(&r.account),
            crate::rc::RC_LEVEL,
            &r.nick,
        ))
    }

    /// RC `rc` as an entry in `to`'s player list (`others::rc_entry`).
    fn rc_for_player(&self, rc: u16, to: ClientVersion) -> Option<Vec<u8>> {
        let r = self.rcs.get(&rc)?;
        others::rc_entry(
            to,
            rc,
            &rc_player_nick(&r.account),
            &crate::wire::latin1(&r.account),
        )
    }

    /// RC `rc`'s entry to every player.
    fn rc_to_players(&self, rc: u16) {
        for p in self.players.values() {
            if let Some(m) = self.rc_for_player(rc, p.version) {
                let _ = p.outbox.send(vec![m]);
            }
        }
    }

    /// `SEND_TO_NC`: the text to every logged-in NPC Control session, as
    /// the console line those clients already read (`PLO_RC_CHAT`, 74).
    /// An empty text is still sent. This is every such session, not a
    /// rights check.
    fn send_to_nc(&self, text: &[u8]) {
        if let Some(hub) = &self.npc {
            hub.nc_console(text);
        }
    }

    /// `SEND_TO_RC`: the text on the RC chat path (`to_rcs`, `PLO_RC_CHAT`
    /// 74) to every logged-in Remote Control session. An empty text is
    /// still sent: this path does not drop an empty body. This is every
    /// such session, not a rights check.
    fn send_to_rc(&self, text: &[u8]) {
        self.to_rcs(None, Some(crate::wire::msg(crate::rc::PLO_RC_CHAT, text)));
    }

    /// `body` to every RC but `except`.
    fn to_rcs(&self, except: Option<u16>, body: Option<Vec<u8>>) {
        let Some(body) = body else {
            return;
        };
        for (&id, r) in &self.rcs {
            if Some(id) != except {
                let _ = r.outbox.send(vec![body.clone()]);
            }
        }
    }

    /// `level` as player `id` sees it: the chests the account opened go as
    /// opened.
    fn view(&self, id: u16, level: &Arc<Level>) -> Arc<Level> {
        let Some(p) = self.players.get(&id) else {
            return level.clone();
        };
        let key = level.name.to_ascii_lowercase();
        let is_open = |c: &seihai_core::assets::Chest| {
            let (x, y) = (c.x.clamp(0, 63) as u8, c.y.clamp(0, 63) as u8);
            p.opened.contains(&(key.clone(), x, y))
        };
        if !level.chests.iter().any(is_open) {
            return level.clone();
        }
        let mut l = (**level).clone();
        for c in &mut l.chests {
            c.opened = is_open(c);
        }
        Arc::new(l)
    }

    /// A chest opened (`PLI_OPENCHEST`): the account keeps it as opened,
    /// and its item counts where this server has the prop for it (rupees,
    /// bombs, darts, hearts). The client draws the chest open itself; the
    /// player gets their new props.
    fn open_chest(&mut self, id: u16, x: u8, y: u8) {
        let Some(p) = self.players.get(&id) else {
            return;
        };
        let Some(level) = self.loaded.get(&p.level).cloned() else {
            return;
        };
        let Some(chest) = level
            .chests
            .iter()
            .find(|c| c.x == i32::from(x) && c.y == i32::from(y))
        else {
            return;
        };
        let Some(item) = crate::levels::chest_item(chest) else {
            return;
        };
        let Some(p) = self.players.get_mut(&id) else {
            return;
        };
        if !p.opened.insert((p.level.clone(), x, y)) {
            return;
        }
        let changed = others::give_item(&mut p.props, item);
        if let Some(m) = others::own_message(p.profile, &changed) {
            let _ = p.outbox.send(vec![m]);
        }
    }

    /// An item put down, removed or taken in the player's level. Adds and
    /// removals go to the others in the level (`PLO_ITEMADD` 22,
    /// `PLO_ITEMDEL` 23); a take of an item that is still there gives it to
    /// the taker, and a take of one that is gone (someone else was first,
    /// or it timed out) gives nothing.
    fn item(&mut self, id: u16, op: ItemOp, x2: u8, y2: u8, item: u8) {
        let Some(level) = self.players.get(&id).map(|p| p.level.clone()) else {
            return;
        };
        let now = Instant::now();
        let items = self.floor.entry(level.clone()).or_default();
        items.retain(|i| i.until > now);
        let at = |i: &FloorItem| i.x2 == x2 && i.y2 == y2;
        let tell = match op {
            ItemOp::Add => {
                if !seihai_core::items::is_floor_item(item) {
                    return;
                }
                items.retain(|i| !at(i));
                items.push(FloorItem {
                    x2,
                    y2,
                    item,
                    until: now + item_life(),
                });
                crate::wire::msg(PLO_ITEMADD, &[gchar(x2), gchar(y2), gchar(item)])
            }
            ItemOp::Del | ItemOp::Take => {
                let Some(n) = items
                    .iter()
                    .position(|i| at(i) && (op == ItemOp::Del || i.item == item))
                else {
                    return;
                };
                let taken = items.remove(n);
                // A build before 1.38 takes an item with a delete and
                // gives it to itself: the server counts it the same, so
                // the raise that follows is not a cheat. Nothing is sent.
                let self_giving = op == ItemOp::Del
                    && self.players.get(&id).is_some_and(|p| {
                        !p.profile
                            .core
                            .protocol
                            .pli
                            .contains(crate::wire::ids::PLI_ITEMTAKE)
                    });
                if self_giving {
                    if let Some(p) = self.players.get_mut(&id) {
                        others::give_item(&mut p.props, taken.item);
                    }
                }
                if op == ItemOp::Take {
                    if let Some(p) = self.players.get_mut(&id) {
                        let changed = others::give_item(&mut p.props, item);
                        if let Some(m) = others::own_message(p.profile, &changed) {
                            let _ = p.outbox.send(vec![m]);
                        }
                    }
                }
                crate::wire::msg(PLO_ITEMDEL, &[gchar(x2), gchar(y2)])
            }
        };
        if self.floor.get(&level).is_some_and(Vec::is_empty) {
            self.floor.remove(&level);
        }
        let id_of = if op == ItemOp::Add {
            PLO_ITEMADD
        } else {
            PLO_ITEMDEL
        };
        for (&other, p) in &self.players {
            if other != id && p.level == level && p.profile.reads(id_of) {
                let _ = p.outbox.send(vec![tell.clone()]);
            }
        }
    }

    /// Where `level` is on a gmap, for a build that plays gmaps.
    fn gmap_of(&self, version: ClientVersion, level: &str) -> Option<Place> {
        plays_gmaps(version)
            .then(|| self.gmaps.find(level))
            .flatten()
    }

    /// A gmap neighbour the client asked for. It must be a cell of the gmap
    /// the player is on and its file must be there; otherwise there is no
    /// answer. A copy with the level's mod time gets the name alone.
    fn adjacent(&mut self, id: u16, name: &str, mod_time: u64) {
        let Some(gmap) = self.players.get(&id).and_then(|p| p.gmap.clone()) else {
            return;
        };
        if self.gmaps.find(name).is_none_or(|g| g.gmap != gmap.gmap) {
            return;
        }
        let level = match self.find_level(name) {
            Ok(l) => l,
            Err(e) => {
                eprintln!("player {id} neighbour {name}: {e}; not answered");
                return;
            }
        };
        if let Some(p) = self.players.get(&id) {
            let full = mod_time != level.mod_time;
            let level = self.view(id, &level);
            let f = crate::burst::gmap_level(p.profile, &level, &gmap.gmap, full);
            let _ = p.outbox.send(vec![f]);
            // Its tile changes, under its cell (`board.rs`).
            let key = level.name.to_ascii_lowercase();
            let place = self.gmaps.find(&key);
            if let (Some(form), Some(c)) =
                (board_form(p, &key, place.as_ref()), self.boards.get(&key))
            {
                let msgs = c.messages(form);
                if !msgs.is_empty() {
                    let _ = p.outbox.send(msgs);
                }
            }
        }
    }

    /// The player walked across a seam: their props named a new cell. The
    /// level there becomes theirs; a cell with no level leaves them where
    /// they are.
    fn cross(&mut self, id: u16, cell: (u8, u8)) {
        let Some(p) = self.players.get(&id) else {
            return;
        };
        let Some(gmap) = p.gmap.clone() else {
            return;
        };
        if cell == gmap.cell {
            return;
        }
        let Some(name) = self.gmaps.level_at(&gmap.gmap, cell).map(str::to_string) else {
            return;
        };
        let level = self.level(&name);
        let key = level.name.to_ascii_lowercase();
        let Some(p) = self.players.get_mut(&id) else {
            return;
        };
        let old = std::mem::replace(&mut p.level, key.clone());
        p.props.set_level(&level.name);
        p.gmap = Some(Place {
            gmap: gmap.gmap.clone(),
            cell,
        });
        let full = p.entered.insert(key.clone());
        if old == key {
            return;
        }
        self.part(id, &old);
        if let Some(hub) = &self.npc {
            hub.level(id, &level.name);
        }
        if let Some(p) = self.players.get(&id) {
            let level = self.view(id, &level);
            let f = crate::burst::gmap_level(p.profile, &level, &gmap.gmap, full);
            let _ = p.outbox.send(vec![f]);
        }
        self.tell_level(&old, id, &Change::default(), &others::LEFT_LEVEL);
        self.hand_off(&old);
        self.meet(id);
    }

    /// The level called `name`, read on first use. A name that does not
    /// pass the check, or a file that is missing or does not read, gets the
    /// stage 1 board under the name asked for; that is not kept, so the
    /// file is read once it is there.
    fn level(&mut self, name: &str) -> Arc<Level> {
        match self.find_level(name) {
            Ok(l) => l,
            Err(e) => {
                eprintln!("level {name}: {e}; sending a blank board");
                Arc::new(Level::blank(
                    name,
                    self.levels.blank_tile,
                    self.levels.blank_mod_time,
                ))
            }
        }
    }

    /// The level called `name`, read on first use and kept.
    fn find_level(&mut self, name: &str) -> std::io::Result<Arc<Level>> {
        let key = name.to_ascii_lowercase();
        if let Some(l) = self.loaded.get(&key) {
            return Ok(l.clone());
        }
        let l = Arc::new(Level::load(&self.levels.dir, name)?);
        self.level_objects(&l);
        self.loaded.insert(key, l.clone());
        self.loaded.insert(l.name.to_ascii_lowercase(), l.clone());
        Ok(l)
    }

    /// The NPCs and baddies of a level file, with fresh NPC ids. Server
    /// NPCs already in the level stay, after the file's.
    fn level_objects(&mut self, l: &Level) {
        let key = l.name.to_ascii_lowercase();
        let mut npcs: Vec<Npc> = l
            .npcs
            .iter()
            .map(|n| {
                self.last_npc += 1;
                let npc = Npc::from_level(self.last_npc, n);
                // Builds that run only GS2 get no script for this NPC;
                // the GS1 builds still get the text.
                if let Some(e) = npc
                    .script
                    .as_ref()
                    .and_then(|s| s.prepared().compile_errors())
                {
                    eprintln!(
                        "level {}: npc {} at {},{}: no GS2 bytecode: {e}",
                        l.name, npc.id, n.x, n.y
                    );
                }
                npc
            })
            .collect();
        let server: HashSet<u32> = self.server_npcs.values().map(|s| s.id).collect();
        if let Some(old) = self.npcs.remove(&key) {
            npcs.extend(old.into_iter().filter(|n| server.contains(&n.id)));
        }
        self.npcs.insert(key.clone(), npcs);
        let rules = self.rules.clone();
        let baddies = l
            .baddies
            .iter()
            .filter_map({
                let mut n = 0u8;
                move |b| {
                    n = n.checked_add(1)?;
                    Baddy::from_level(n, b, |k| rules.baddy_start_mode(k))
                }
            })
            .collect();
        self.baddies.insert(key, baddies);
    }

    /// Level files that changed on disk since they were read: each is read
    /// again for the players who enter it from now on, and the NPC-server
    /// is told (`LEVEL_RELOADED`). Its NPCs and baddies are read again at
    /// once if nobody is in it, else when the last player leaves, since the
    /// clients there hold the old ids. A file that is gone or does not read
    /// keeps the copy the world has.
    fn check_levels(&mut self) {
        let mut seen = HashSet::new();
        let mut changed = Vec::new();
        for l in self.loaded.values() {
            if !seen.insert(l.name.clone()) {
                continue;
            }
            let mtime = std::fs::metadata(self.levels.dir.join(&l.name))
                .and_then(|m| m.modified())
                .ok()
                .and_then(|t| t.duration_since(std::time::UNIX_EPOCH).ok())
                .map(|d| d.as_secs());
            if mtime.is_some_and(|t| t != l.mod_time) {
                changed.push(l.clone());
            }
        }
        for old in changed {
            let new = match Level::load(&self.levels.dir, &old.name) {
                Ok(l) => Arc::new(l),
                Err(e) => {
                    eprintln!("level {}: changed on disk but {e}; kept", old.name);
                    continue;
                }
            };
            for l in self.loaded.values_mut() {
                if Arc::ptr_eq(l, &old) {
                    *l = new.clone();
                }
            }
            let key = new.name.to_ascii_lowercase();
            if self.players.values().any(|p| p.level == key) {
                self.reload_objects.insert(key);
            } else {
                self.level_objects(&new);
            }
            if let Some(hub) = &self.npc {
                hub.level_reloaded(&new.name);
            }
        }
    }

    /// A link request. The level must exist: a link to a missing level
    /// gets no answer, so the client gives up its warp and stays where it
    /// is. Otherwise the player moves to the arrival, the others in the old
    /// level see them leave (50 = 0), and the level goes out
    /// ([`crate::burst::level_answer`]); then the players there and the
    /// newcomer see each other.
    fn warp(&mut self, w: Warp) {
        self.warp_to(w, false);
    }

    /// A warp: a link the player took, or (`server`) one the NPC-server
    /// sent, which the warp check does not question and which tells the
    /// client where to go (`PLO_PLAYERWARP`, or `PLO_PLAYERWARP2` on a
    /// gmap). A server warp inside the level sends only that.
    fn warp_to(&mut self, w: Warp, server: bool) {
        if !self.players.contains_key(&w.player) {
            return;
        }
        if server {
            // Not a step: no check, no stale spot.
        } else if let Some(what) = self.unlinked(&w) {
            if self.report(w.player, Kind::Warp, what) {
                return;
            }
        }
        let level = match self.find_level(&w.level) {
            Ok(l) => l,
            Err(e) => {
                eprintln!("player {} warp to {}: {e}; not answered", w.player, w.level);
                return;
            }
        };
        let key = level.name.to_ascii_lowercase();
        let Some(p) = self.players.get_mut(&w.player) else {
            return;
        };
        let gmap = plays_gmaps(p.version)
            .then(|| self.gmaps.find(&level.name))
            .flatten();
        let old = std::mem::replace(&mut p.level, key.clone());
        p.props.set_level(&level.name);
        // The client may still send the spot it warped from once, with
        // props it had queued: that position is not a step in the new level.
        p.stale = p.props.x().zip(p.props.y());
        let moved = p.props.moved(w.at.x, w.at.y);
        // Walk tracks gmap-global tiles; `w.at` is level-local.
        let cell = gmap.as_ref().map_or((0, 0), |g| g.cell);
        let g = w.at.to_global(cell);
        p.walk = Walk::at(g.x, g.y, Instant::now());
        let cached = w.mod_time == Some(level.mod_time);
        p.gmap = gmap.clone();
        if gmap.is_some() {
            p.entered.insert(key.clone());
        }
        if old != key {
            self.part(w.player, &old);
            if let Some(hub) = &self.npc {
                hub.level(w.player, &level.name);
            }
        }
        let level = self.view(w.player, &level);
        let Some(p) = self.players.get(&w.player) else {
            return;
        };
        let same = server && old == key;
        match &gmap {
            // A link into a gmap cell says where on the gmap, then the
            // level as a gmap level (Seihai's beta4 lab notes, "Warps").
            // Pre-3.0 clients need the .gmap file on the wire before 49
            // (Graal_analysis protocol/gmap-file-on-warp.md).
            Some(g) => {
                let mut frames = Vec::new();
                if needs_gmap_file_before_warp(p.version) {
                    if let Some(file) = self.gmaps.file_frames(p.version, &g.gmap) {
                        frames.extend(file);
                    }
                }
                let mut f = crate::wire::msg(
                    crate::wire::ids::PLO_PLAYERWARP2,
                    &crate::burst::warp2(w.at, g),
                );
                if !same {
                    f.extend(crate::burst::gmap_level(
                        p.version, &level, &g.gmap, !cached,
                    ));
                }
                frames.push(f);
                let _ = p.outbox.send(frames);
            }
            None => {
                // A server warp says where first, as the login burst does.
                let mut warp = Vec::new();
                if server && p.profile.reads(PLO_PLAYERWARP) {
                    let mut b = vec![
                        gchar((w.at.x * 2.0).clamp(0.0, 223.0) as u8),
                        gchar((w.at.y * 2.0).clamp(0.0, 223.0) as u8),
                    ];
                    b.extend(crate::wire::latin1(&level.name));
                    warp = crate::wire::msg(PLO_PLAYERWARP, &b);
                }
                if same {
                    if !warp.is_empty() {
                        let _ = p.outbox.send(vec![warp]);
                    }
                } else {
                    let mut answer = crate::burst::level_answer(p.profile, p.gen, &level, cached);
                    if let Some(first) = answer.first_mut() {
                        warp.extend(std::mem::take(first));
                        *first = warp;
                    }
                    let _ = p.outbox.send(answer);
                }
            }
        }
        if old == key {
            self.tell_level(&key, w.player, &moved, &[]);
            if !same {
                self.enter_again(w.player);
            }
        } else {
            self.tell_level(&old, w.player, &Change::default(), &others::LEFT_LEVEL);
            self.hand_off(&old);
            self.meet(w.player);
        }
    }

    /// Why a warp is not through a link the player stands on, if it is not:
    /// the level they are in must have a link to `w.level`, the player
    /// must be on it (give or take [`LINK_SLACK`] tiles) and the arrival
    /// must be the link's.
    ///
    /// A dead player (0 hearts) is let through: a real 2.22 that dies
    /// warps itself to the start spot to respawn, through no link (lab run
    /// 2026-11-12, `docs/lab/anticheat-2026-11-12.md`).
    fn unlinked(&self, w: &Warp) -> Option<String> {
        let p = self.players.get(&w.player)?;
        if p.props
            .values()
            .get(&2)
            .is_some_and(|v| counted_value(2, Some(v)) == 0)
        {
            return None;
        }
        let (px, py) = (p.props.x().unwrap_or(0.0), p.props.y().unwrap_or(0.0));
        let what = || format!("to {} {} {} from {px} {py}", w.level, w.at.x, w.at.y);
        let Some(level) = self.loaded.get(&p.level) else {
            return Some(what());
        };
        // The player's middle, as the clients take links and items.
        // Link rectangles and arrivals are level-local, like `w.at`.
        let (mx, my) = (px + 1.5, py + 2.0);
        let near = |at: i32, len: i32, m: f32| {
            m >= at as f32 - LINK_SLACK && m <= (at + len) as f32 + LINK_SLACK
        };
        let arrives = |want: Option<f32>, got: f32| want.is_none_or(|v| (v - got).abs() <= 1.0);
        let ok = level.links.iter().any(|l| {
            l.dest.trim().eq_ignore_ascii_case(w.level.trim())
                && near(l.x, l.width, mx)
                && near(l.y, l.height, my)
                && arrives(l.new_x, w.at.x)
                && arrives(l.new_y, w.at.y)
        });
        (!ok).then(what)
    }

    /// A violation by player `id`: logged, and the player kicked, as the
    /// policy says. Returns whether to correct it.
    fn report(&mut self, id: u16, kind: Kind, what: String) -> bool {
        let Some(ac) = self.anticheat.clone() else {
            return false;
        };
        let Some(p) = self.players.get_mut(&id) else {
            return false;
        };
        let v = p.score.report(&ac.policy, kind, Instant::now(), p.staff);
        if v.log {
            let what = format!("{what}{}", v.suffix());
            ac.log(&p.account, p.version.label(), &p.level, kind, &what);
        }
        let who = crate::anticheat::Offender {
            account: &p.account,
            machines: &p.machines,
            staff: p.staff,
        };
        if ac.enforce(&who, kind, &v) {
            // An empty item: the connection closes.
            let _ = p.outbox.send(Vec::new());
        }
        v.correct
    }

    /// Player `id` is leaving `old`: everyone still there leaves the
    /// player's view (`JOINLEAVELVL` 0), before the new level comes.
    fn part(&self, id: u16, old: &str) {
        let Some(me) = self.players.get(&id) else {
            return;
        };
        for (&other, p) in &self.players {
            if other != id && p.level == old {
                let none = Change::default();
                if let Some(m) = others::message(me.profile, other, &none, &others::LEFT_LEVEL) {
                    let _ = me.outbox.send(vec![m]);
                }
            }
        }
    }

    fn join(
        &mut self,
        key: &str,
        version: ClientVersion,
        gen: EncryptionGen,
        outbox: Outbox,
    ) -> Result<u16, Refused> {
        if self.by_account.contains_key(key) {
            return Err(Refused::InUse);
        }
        if self.players.len() >= self.max_players {
            return Err(Refused::Full);
        }
        let id = self.take_id().ok_or(Refused::Full)?;
        self.by_account.insert(key.to_string(), id);
        self.players.insert(
            id,
            Online {
                account: key.to_string(),
                version,
                profile: ClientProfile::of(version),
                gen,
                level: String::new(),
                gmap: None,
                three_d: false,
                entered: HashSet::new(),
                props: Props::default(),
                opened: HashSet::new(),
                flags: BTreeMap::new(),
                kills: 0,
                deaths: 0,
                ap_at: None,
                pk_until: None,
                weapons: Vec::new(),
                staff: false,
                machines: Vec::new(),
                walk: Walk::at(0.0, 0.0, Instant::now()),
                score: Score::default(),
                stale: None,
                outbox,
            },
        );
        self.publish();
        Ok(id)
    }

    fn leave(&mut self, id: u16) {
        self.board_refused.retain(|(p, _)| *p != id);
        if let Some(p) = self.players.remove(&id) {
            if let Some(hub) = &self.npc {
                hub.left(id);
            }
            if let Some(save) = &self.saver {
                save(p.leaving());
            }
            self.by_account.remove(&p.account);
            self.publish();
            self.tell_level(&p.level, id, &Change::default(), &others::LOGGED_OUT);
            self.hand_off(&p.level);
            self.to_rcs(None, Some(crate::rc::delplayer(id)));
        }
    }

    /// A player is in: they and the others in their level see each other.
    fn meet(&mut self, id: u16) {
        self.enter(id, false);
    }

    /// A player in a level warped into it again and was sent the level
    /// once more (a respawn): the client starts the level afresh, so it is
    /// sent what a new arrival gets, its lead included. Without the lead a
    /// real 1.39 stopped running the level's baddies and NPCs for good
    /// (lab round 3, 2026-11-14). The others already know the player.
    fn enter_again(&mut self, id: u16) {
        self.enter(id, true);
    }

    fn enter(&mut self, id: u16, again: bool) {
        let Some(me) = self.players.get(&id) else {
            return;
        };
        let mine = me.props.all();
        // The level's NPCs, as they are now. A gmap client takes them
        // under the gmap's name, with the level's cell (beta4 lab
        // capture, 2026-11-05); the level is made active again after.
        let npcs: Vec<_> = self
            .npcs
            .get(&me.level)
            .into_iter()
            .flatten()
            .filter_map(|n| n.message_on(me.profile, me.gmap.as_ref().map(|g| g.cell)))
            .collect();
        if !npcs.is_empty() {
            let name = self.loaded.get(&me.level).map_or(&me.level, |l| &l.name);
            for m in under_gmap(me.gmap.as_ref(), name, npcs) {
                let _ = me.outbox.send(vec![m]);
            }
        }
        // The level's tile changes (`board.rs`).
        if let Some(form) = board_form(me, &me.level, me.gmap.as_ref()) {
            for m in self
                .boards
                .get(&me.level)
                .map(|c| c.messages(form))
                .unwrap_or_default()
            {
                let _ = me.outbox.send(vec![m]);
            }
        }
        // The level's leader, if it has none, and its baddies.
        match self.leader_of(&me.level) {
            Some(l) if l != id && self.leads_3d(l) && !me.three_d => {
                self.leaders.insert(me.level.clone(), id);
                let _ = me.outbox.send(vec![crate::wire::msg(PLO_ISLEADER, b"")]);
            }
            None => {
                self.leaders.insert(me.level.clone(), id);
                let _ = me.outbox.send(vec![crate::wire::msg(PLO_ISLEADER, b"")]);
            }
            Some(l) if again && l == id => {
                let _ = me.outbox.send(vec![crate::wire::msg(PLO_ISLEADER, b"")]);
            }
            Some(_) => {}
        }
        if me.profile.reads(PLO_BADDYPROPS) {
            let msgs: Vec<_> = self
                .baddies
                .get(&me.level)
                .into_iter()
                .flatten()
                .map(|b| b.message(me.version))
                .collect();
            if !msgs.is_empty() {
                let name = self.loaded.get(&me.level).map_or(&me.level, |l| &l.name);
                for m in under_gmap(me.gmap.as_ref(), name, msgs) {
                    let _ = me.outbox.send(vec![m]);
                }
            }
        }
        // The horses left there (`horses.rs`).
        if me.profile.reads(crate::horses::PLO_HORSEADD) {
            let msgs = self
                .horses
                .get(&me.level)
                .map(|h| h.messages())
                .unwrap_or_default();
            if !msgs.is_empty() {
                let name = self.loaded.get(&me.level).map_or(&me.level, |l| &l.name);
                for m in under_gmap(me.gmap.as_ref(), name, msgs) {
                    let _ = me.outbox.send(vec![m]);
                }
            }
        }
        // The items lying there.
        if me.profile.reads(PLO_ITEMADD) {
            let now = Instant::now();
            for i in self.floor.get(&me.level).into_iter().flatten() {
                if i.until > now {
                    let m =
                        crate::wire::msg(PLO_ITEMADD, &[gchar(i.x2), gchar(i.y2), gchar(i.item)]);
                    let _ = me.outbox.send(vec![m]);
                }
            }
        }
        for (&other, p) in &self.players {
            if other == id || p.level != me.level {
                continue;
            }
            if let Some(m) = others::message(me.profile, other, &p.props.all(), &others::JOINED) {
                let _ = me.outbox.send(vec![m]);
            }
            if again {
                continue;
            }
            if let Some(m) = others::message(p.profile, id, &mine, &others::JOINED) {
                let _ = p.outbox.send(vec![m]);
            }
        }
        if again {
            return;
        }
        // The RCs online, in the player's list (again at each level:
        // an entry with no level is not dropped by a level change).
        for &rc in self.rcs.keys() {
            if let Some(m) = self.rc_for_player(rc, me.version) {
                let _ = me.outbox.send(vec![m]);
            }
        }
        // The RCs list the player in the new level.
        self.to_rcs(None, self.player_entry(id));
    }

    /// Who leads `level`, if they are still in it.
    fn leader_of(&self, level: &str) -> Option<u16> {
        let id = *self.leaders.get(level)?;
        self.players
            .get(&id)
            .is_some_and(|p| p.level == level)
            .then_some(id)
    }

    /// Whether `id` is a 3D player (a 2D player there should lead).
    fn leads_3d(&self, id: u16) -> bool {
        self.players.get(&id).is_some_and(|p| p.three_d)
    }

    /// A 3D player leads `level`: the first 2D player there (one off a
    /// gmap last) leads it now and is told so. With none, nothing changes.
    fn lead_from_2d(&mut self, level: &str) {
        let next = self
            .players
            .iter()
            .filter(|(_, p)| p.level == level && !p.three_d)
            .min_by_key(|(&id, p)| (p.gmap.is_some(), id))
            .map(|(&id, p)| (id, p.outbox.clone()));
        if let Some((id, outbox)) = next {
            self.leaders.insert(level.to_string(), id);
            let _ = outbox.send(vec![crate::wire::msg(PLO_ISLEADER, b"")]);
        }
    }

    /// The leader may have left `level`: the next player still there (the
    /// lowest id, one off a gmap first) leads it now and is told so.
    fn hand_off(&mut self, level: &str) {
        if self.leader_of(level).is_some() {
            return;
        }
        self.leaders.remove(level);
        // The last player left a level whose file changed: its NPCs and
        // baddies are read again now.
        if !self.players.values().any(|p| p.level == level) && self.reload_objects.remove(level) {
            if let Some(l) = self.loaded.get(level).cloned() {
                self.level_objects(&l);
            }
        }
        // A player who plays the level as a gmap cell comes last: real
        // 2.22 on a gmap draws the baddies and runs them, but sends none
        // of their changes (Wine lab, 2026-11-05).
        let next = self
            .players
            .iter()
            .filter(|(_, p)| p.level == level)
            .min_by_key(|(&id, p)| (p.three_d, p.gmap.is_some(), id))
            .map(|(&id, p)| (id, p.outbox.clone()));
        if let Some((id, outbox)) = next {
            self.leaders.insert(level.to_string(), id);
            let _ = outbox.send(vec![crate::wire::msg(PLO_ISLEADER, b"")]);
        }
    }

    /// A baddy change from a client (the leader's AI, or a follower's hit):
    /// kept, and passed on to the others in the level.
    fn baddy_props(&mut self, id: u16, raw: &[u8]) {
        let Some(p) = self.players.get(&id) else {
            return;
        };
        // The 1999 servers take a baddy change only from the level's
        // leader, whose client runs them.
        if self.rules.era == crate::rules::Era::Y1999 && self.leader_of(&p.level) != Some(id) {
            return;
        }
        let respawn = self.rules.baddy_respawn;
        let Some((bid, rest)) = crate::baddies::id_of(raw) else {
            return;
        };
        let Some(b) = self
            .baddies
            .get_mut(&p.level)
            .and_then(|l| l.iter_mut().find(|b| b.id == bid))
        else {
            return;
        };
        let changed = b.update(rest, Instant::now(), respawn);
        if changed.is_empty() {
            return;
        }
        for (&other, o) in &self.players {
            if other != id && o.level == p.level && o.profile.reads(PLO_BADDYPROPS) {
                let _ = o
                    .outbox
                    .send(vec![crate::baddies::message(bid, &changed, o.version)]);
            }
        }
    }

    /// A baddy a client puts in its level: the next free id, and the whole
    /// baddy to everyone there, the sender too. At most [`MAX_PUT_BADDIES`]
    /// put baddies a level; ids stop at 223.
    fn baddy_add(&mut self, id: u16, raw: &[u8]) {
        let Some(p) = self.players.get(&id) else {
            return;
        };
        let level = p.level.clone();
        let rules = self.rules.clone();
        let list = self.baddies.entry(level.clone()).or_default();
        if list.iter().filter(|b| b.put).count() >= MAX_PUT_BADDIES {
            return;
        }
        let Some(bid) = list
            .iter()
            .map(|b| b.id)
            .max()
            .unwrap_or(0)
            .checked_add(1)
            .filter(|&n| n <= 223)
        else {
            return;
        };
        let Some(b) = Baddy::put(bid, raw, |k| rules.baddy_start_mode(k)) else {
            return;
        };
        for o in self.players.values() {
            if o.level == level && o.profile.reads(PLO_BADDYPROPS) {
                let _ = o.outbox.send(vec![b.message(o.version)]);
            }
        }
        list.push(b);
    }

    /// A hit on a baddy of the player's level, for the leader to apply.
    fn baddy_hurt(&mut self, id: u16, raw: &[u8]) {
        let Some(p) = self.players.get(&id) else {
            return;
        };
        let Some((bid, _)) = crate::baddies::id_of(raw) else {
            return;
        };
        let known = self
            .baddies
            .get(&p.level)
            .is_some_and(|l| l.iter().any(|b| b.id == bid));
        // The 1999 servers pass a hit on only when the level has two
        // players or more.
        if self.rules.hurt_needs_two()
            && self.players.values().filter(|o| o.level == p.level).count() < 2
        {
            return;
        }
        let leader = self.leader_of(&p.level).and_then(|l| self.players.get(&l));
        if let (true, Some(l), Some(m)) = (known, leader, crate::baddies::hurt_message(raw)) {
            let _ = l.outbox.send(vec![m]);
        }
    }

    /// A new non-empty chat line goes to the NPC-server as `PM_TO_NPC`.
    /// An empty line only clears the bubble, and a repeat of the same
    /// text is not a change.
    fn chat_to_npc(&self, id: u16, change: &Change) {
        if !change.has(CURCHAT) {
            return;
        }
        let Some(text) = self
            .players
            .get(&id)
            .and_then(|p| p.props.values().get(&CURCHAT))
            .and_then(|raw| gstring(raw))
            .filter(|t| !t.is_empty())
        else {
            return;
        };
        if let Some(hub) = &self.npc {
            hub.pm_to_npc(id, text);
        }
    }

    /// `PLI_TRIGGERACTION` (38). The body is a GINT3 npc id, two `GCHAR`
    /// half-tile coordinates, then the action and an optional `,parameter`.
    /// The others in the level who read 48 get the body with this player's
    /// id as a `GSHORT` in front. The NPC-server gets the action name (the
    /// text before the comma), the level, and the half-tile point.
    fn trigger_action(&mut self, id: u16, raw: &[u8]) {
        let Some((x, y, action)) = trigger_parts(raw) else {
            return;
        };
        self.relay(id, crate::wire::ids::PLO_TRIGGERACTION, true, raw);
        if action.is_empty() {
            return;
        }
        let Some(key) = self.players.get(&id).map(|p| p.level.clone()) else {
            return;
        };
        let level = self.loaded.get(&key).map(|l| l.name.clone()).unwrap_or(key);
        if action == b"serverside" {
            if let Some(why) = self.serverside_trigger_lost(raw) {
                eprintln!(
                    "player {id}: WARNING serverside trigger {} {why}; dropped",
                    String::from_utf8_lossy(raw.get(5..).unwrap_or_default())
                );
            }
        }
        if let Some(hub) = &self.npc {
            hub.trigger_action(id, &level, x, y, &action);
        }
    }

    /// Why a `serverside,<weapon>,...` trigger reaches no script, if it
    /// does not: no NPC-server, no such weapon, or a weapon whose script
    /// has nothing before its `//#CLIENTSIDE` line. (A real 5.12 lab run,
    /// 2026-11-26, lost such triggers without a word.)
    fn serverside_trigger_lost(&self, raw: &[u8]) -> Option<String> {
        let rest = raw.get(5..)?.strip_prefix(b"serverside,")?;
        let name = String::from_utf8_lossy(rest.split(|b| *b == b',').next().unwrap_or_default())
            .trim()
            .to_string();
        if !self.npc.as_ref().is_some_and(|h| h.connected()) {
            return Some("(no NPC-server is connected to run it)".into());
        }
        let Some(w) = self.weapons.get(&name) else {
            return Some(format!(
                "(no server weapon {name:?}; a weapon3d script file runs on the client only)"
            ));
        };
        if !crate::weapons::has_serverside(&w.source) {
            return Some(format!("(weapon {name:?} has no serverside script)"));
        }
        None
    }

    /// A bomb, shot or blast, passed on to the others in the level whose
    /// build reads `out`.
    fn relay(&self, id: u16, out: u8, named: bool, raw: &[u8]) {
        let Some(p) = self.players.get(&id) else {
            return;
        };
        let mut payload = Vec::with_capacity(raw.len() + 2);
        if named {
            crate::wire::gshort(id, &mut payload);
        }
        payload.extend_from_slice(raw);
        let m = crate::wire::msg(out, &payload);
        for (&other, o) in &self.players {
            if other != id && o.level == p.level && o.profile.reads(out) {
                let _ = o.outbox.send(vec![m.clone()]);
            }
        }
    }

    /// NPC Control's class and weapon requests, on the world's stores.
    fn nc_store(&mut self, op: crate::nc::StoreOp) -> crate::nc::StoreAnswer {
        use crate::nc::{StoreAnswer, StoreOp};
        match op {
            StoreOp::ClassNames => {
                StoreAnswer::Names(self.classes.names().map(str::to_string).collect())
            }
            StoreOp::WeaponNames => {
                StoreAnswer::Names(self.weapons.names().map(str::to_string).collect())
            }
            StoreOp::ClassGet(n) => {
                StoreAnswer::Class(self.classes.get(&n).map(|c| c.source.clone()))
            }
            StoreOp::WeaponGet(n) => StoreAnswer::Weapon(
                self.weapons
                    .get(&n)
                    .map(|w| (w.image.clone(), w.source.clone())),
            ),
            StoreOp::ClassSet(n, source) => match self.classes.set(&n, &source) {
                Ok(()) => StoreAnswer::Done(true),
                Err(e) => {
                    eprintln!("class {n}: not saved: {e}");
                    StoreAnswer::Done(false)
                }
            },
            StoreOp::ClassDelete(n) => StoreAnswer::Done(self.classes.remove(&n)),
            StoreOp::WeaponSet {
                name,
                image,
                script,
            } => {
                if name.trim().is_empty() {
                    return StoreAnswer::Done(false);
                }
                let w = crate::weapons::Weapon::new(name.trim(), image.trim(), &script);
                match self.weapons.set(w) {
                    Ok(()) => StoreAnswer::Done(true),
                    Err(e) => {
                        eprintln!("weapon {name}: not saved: {e}");
                        StoreAnswer::Done(false)
                    }
                }
            }
            StoreOp::WeaponDelete(n) => StoreAnswer::Done(self.weapons.remove(&n)),
        }
    }

    /// A shot to the others in the level, in the form each reads
    /// (`shoot.rs`). A body too short to read goes nowhere.
    fn shoot(&self, id: u16, two: bool, raw: &[u8]) {
        let Some(p) = self.players.get(&id) else {
            return;
        };
        let min = if two {
            crate::shoot::MIN_SHOOT2
        } else {
            crate::shoot::MIN_SHOOT
        };
        if raw.len() < min {
            return;
        }
        let cell = p.gmap.as_ref().map_or((0, 0), |g| g.cell);
        let (same, other) = if two {
            (crate::wire::ids::PLO_SHOOT2, crate::wire::ids::PLO_SHOOT)
        } else {
            (crate::wire::ids::PLO_SHOOT, crate::wire::ids::PLO_SHOOT2)
        };
        let mut converted: Option<Option<Vec<u8>>> = None;
        for (&o_id, o) in &self.players {
            if o_id == id || o.level != p.level {
                continue;
            }
            let (out, body) = if o.profile.reads(same) {
                (same, raw.to_vec())
            } else if o.profile.reads(other) {
                let c = converted.get_or_insert_with(|| {
                    if two {
                        crate::shoot::shoot2_to_shoot(raw)
                    } else {
                        crate::shoot::shoot_to_shoot2(raw, (cell.0 as i32, cell.1 as i32))
                    }
                });
                match c {
                    Some(b) => (other, b.clone()),
                    None => continue,
                }
            } else {
                continue;
            };
            let mut m = Vec::with_capacity(body.len() + 2);
            crate::wire::gshort(id, &mut m);
            m.extend(body);
            let _ = o.outbox.send(vec![crate::wire::msg(out, &m)]);
        }
    }

    /// A hit on another player in the level: the victim gets
    /// `PLO_HURTPLAYER` (40) with the attacker's id, the hit as sent, and
    /// `ff ff ff` after it, as GServer-v2 beta4 sends it in the lab
    /// (2026-11-05). The victim's client decides whether it takes it. A
    /// hit from farther than [`HURT_RANGE`] tiles is a `hurt` violation.
    fn hurt_player(&mut self, id: u16, raw: &[u8]) {
        let (Some(p), Some(hit)) = (self.players.get(&id), raw.get(2..5)) else {
            return;
        };
        let Some(victim) = seihai_core::protocol::read_gshort(&raw[..2]) else {
            return;
        };
        if victim == id {
            return;
        }
        let Some(v) = self.players.get(&victim) else {
            return;
        };
        if v.level != p.level || !v.profile.reads(PLO_HURTPLAYER) {
            return;
        }
        let (a, b) = (p.global(), v.global());
        let d = (a.x - b.x).hypot(a.y - b.y);
        if d > HURT_RANGE {
            let what = format!("hit {} from {d:.1} tiles", v.account);
            if self.report(id, Kind::Hurt, what) {
                return;
            }
        }
        let Some(v) = self.players.get(&victim) else {
            return;
        };
        let mut m = Vec::with_capacity(8);
        crate::wire::gshort(id, &mut m);
        m.extend_from_slice(hit);
        m.extend_from_slice(&[0xFF, 0xFF, 0xFF]);
        let _ = v.outbox.send(vec![crate::wire::msg(PLO_HURTPLAYER, &m)]);
    }

    /// A player died and names their killer: `GCHAR` id from a build up
    /// to 1.35, else `GSHORT`. What it costs the killer is the rules'
    /// ([`crate::rules::Rules::kill`]); a kill that counts goes on the
    /// killer's count, and they and the others in their level are told
    /// their new alignment (prop 32).
    fn claim_pker(&mut self, id: u16, raw: &[u8]) {
        let Some(victim) = self.players.get(&id) else {
            return;
        };
        let killer = if victim.profile.server.one_byte_id {
            raw.first().map(|b| u16::from(b.wrapping_sub(0x20)))
        } else {
            raw.get(..2).and_then(seihai_core::protocol::read_gshort)
        };
        let Some(killer) = killer else {
            return;
        };
        let victim_ap = ap_of(&victim.props);
        if killer == id {
            return;
        }
        let Some(k) = self.players.get_mut(&killer) else {
            return;
        };
        let Some(kill) = self.rules.kill(ap_of(&k.props), victim_ap) else {
            return;
        };
        k.kills = k.kills.saturating_add(1);
        self.set_alignment(killer, kill.ap);
    }

    /// Set a player's alignment (prop 32): they and the others in their
    /// level are told.
    fn set_alignment(&mut self, id: u16, ap: u8) {
        let Some(p) = self.players.get_mut(&id) else {
            return;
        };
        let change = p
            .props
            .apply(&[gchar(ALIGNMENT), gchar(ap.min(100))], ClientVersion::V222);
        if let Some(m) = others::own_message(p.profile, &[(ALIGNMENT, vec![gchar(ap.min(100))])]) {
            let _ = p.outbox.send(vec![m]);
        }
        let level = p.level.clone();
        self.tell_level(&level, id, &change, &[]);
    }

    /// Alignment rises by one for each `alignment_time` online, up to
    /// 100, as on both 1999 servers (20 minutes there).
    fn alignment_timers(&mut self, now: Instant) {
        let every = self.rules.alignment_time;
        if every.is_zero() {
            return;
        }
        let due: Vec<u16> = self
            .players
            .iter_mut()
            .filter(|(_, p)| p.ap_at.is_some_and(|t| t <= now))
            .map(|(&id, p)| {
                p.ap_at = Some(now + every);
                id
            })
            .collect();
        for id in due {
            let Some(p) = self.players.get(&id) else {
                continue;
            };
            let ap = ap_of(&p.props);
            if ap < 100 {
                self.set_alignment(id, ap + 1);
            }
        }
    }

    /// A horse left in, or taken from, the player's level (`horses.rs`).
    fn horse(&mut self, id: u16, add: bool, raw: &[u8]) {
        let Some(p) = self.players.get(&id) else {
            return;
        };
        let level = p.level.clone();
        if add {
            let until = Instant::now() + self.rules.horse_life;
            if let Some(h) = crate::horses::Horse::parse(raw, until) {
                self.horses.entry(level).or_default().add(h);
            }
        } else if let Some((x2, y2)) = crate::horses::spot(raw) {
            if let Some(hs) = self.horses.get_mut(&level) {
                hs.remove(x2, y2);
            }
        }
        self.horses.retain(|_, h| !h.is_empty());
    }

    /// Horses whose time is up leave, and the level is told.
    fn horse_timers(&mut self, now: Instant) {
        let mut gone = Vec::new();
        for (level, hs) in &mut self.horses {
            let msgs = hs.expire(now);
            if !msgs.is_empty() {
                gone.push((level.clone(), msgs));
            }
        }
        self.horses.retain(|_, h| !h.is_empty());
        for (level, msgs) in gone {
            for o in self.players.values() {
                if o.level == level && o.profile.reads(crate::horses::PLO_HORSEDEL) {
                    let _ = o.outbox.send(msgs.clone());
                }
            }
        }
    }

    /// `PLI_TOALL`: everyone else online gets `PLO_TOALL` (13), the
    /// sender's id first, then the text as sent.
    fn toall(&mut self, id: u16, raw: &[u8]) {
        if !self.players.contains_key(&id) {
            return;
        }
        for (&other, o) in &self.players {
            if other == id || !o.profile.reads(PLO_TOALL) {
                continue;
            }
            let mut p = Vec::with_capacity(raw.len() + 2);
            others::put_id(o.profile, id, &mut p);
            p.extend_from_slice(raw);
            let _ = o.outbox.send(vec![crate::wire::msg(PLO_TOALL, &p)]);
        }
    }

    /// A block of tiles a player changed in their level: kept, and sent
    /// to the others there (`board.rs`).
    fn board_modify(&mut self, id: u16, raw: &[u8]) {
        let Some(p) = self.players.get(&id) else {
            return;
        };
        let Some(block) = crate::board::Block::parse(raw) else {
            return;
        };
        let level = p.level.clone();
        let file = self
            .loaded
            .get(&level)
            .map(|l| l.board.clone())
            .unwrap_or_default();
        if !self.board_check(id, &level, &block, &file) {
            return;
        }
        let kept = self.boards.entry(level.clone()).or_default().add(
            block.clone(),
            &file,
            Instant::now(),
            self.rules.bush_regrowth(crate::rules::roll()),
        );
        if !kept {
            // Once per player and level, so a client that keeps sending
            // does not fill the log.
            if self.board_refused.insert((id, level.clone())) {
                eprintln!(
                    "player {id}: board change in {level} refused, {} changes kept already",
                    crate::board::MAX_CHANGES
                );
            }
            return;
        }
        let place = self.gmaps.find(&level);
        for (&other, o) in &self.players {
            if other == id {
                continue;
            }
            if let Some(form) = board_form(o, &level, place.as_ref()) {
                let _ = o.outbox.send(vec![block.message_as(form)]);
            }
        }
    }

    /// The board check (`anticheat.board`): `false` when the block
    /// matches none of the world's board rules and the policy corrects
    /// it. The player is then sent the level's tiles there again, so its
    /// own board goes back too.
    fn board_check(
        &mut self,
        id: u16,
        level: &str,
        block: &crate::board::Block,
        file: &[u16],
    ) -> bool {
        if self.anticheat.is_none() {
            return true;
        }
        let Some(rules) = &self.board_rules else {
            return true;
        };
        let now = self
            .boards
            .get(level)
            .map(|c| c.board(file))
            .unwrap_or_else(|| {
                let mut b = file.to_vec();
                b.resize(64 * 64, 0);
                b
            });
        if rules.allows(block, &now).is_some() {
            return true;
        }
        let what = format!(
            "{}x{} block at {} {} in {level} matches no board rule",
            block.w, block.h, block.x, block.y
        );
        if !self.report(id, Kind::Board, what) {
            return true;
        }
        if let Some(p) = self.players.get(&id) {
            let place = self.gmaps.find(level);
            if let Some(form) = board_form(p, level, place.as_ref()) {
                let back = block.read_from(&now);
                let _ = p.outbox.send(vec![back.message_as(form)]);
            }
        }
        false
    }

    /// Changes whose time is up grow back for everyone in the level.
    fn board_timers(&mut self, now: Instant) {
        let mut back = Vec::new();
        for (level, c) in &mut self.boards {
            let msgs = c.expire(now);
            if !msgs.is_empty() {
                back.push((level.clone(), msgs));
            }
        }
        self.boards.retain(|_, c| !c.is_empty());
        for (level, blocks) in back {
            let place = self.gmaps.find(&level);
            for o in self.players.values() {
                if let Some(form) = board_form(o, &level, place.as_ref()) {
                    let msgs = blocks.iter().map(|b| b.message_as(form)).collect();
                    let _ = o.outbox.send(msgs);
                }
            }
        }
    }

    /// Deaths that are over, and dead baddies that are back.
    fn baddy_timers(&mut self, now: Instant) {
        // (level, baddy, the props that changed, or none for the whole baddy)
        type Due = (String, u8, Option<Vec<(u8, Vec<u8>)>>);
        let mut out: Vec<Due> = Vec::new();
        let respawn = self.rules.baddy_respawn;
        for (level, list) in self.baddies.iter_mut() {
            for b in list.iter_mut() {
                if b.dead_at.is_some_and(|t| t <= now) {
                    out.push((level.clone(), b.id, Some(b.die(now, respawn))));
                } else if b.back_at.is_some_and(|t| t <= now) && !b.put {
                    b.respawn();
                    out.push((level.clone(), b.id, None));
                }
            }
            // A put baddy is gone once its minute dead is over.
            list.retain(|b| !(b.put && b.back_at.is_some_and(|t| t <= now)));
        }
        for (level, bid, changed) in out {
            let Some(b) = self
                .baddies
                .get(&level)
                .and_then(|l| l.iter().find(|b| b.id == bid))
            else {
                continue;
            };
            for o in self.players.values() {
                if o.level == level && o.profile.reads(PLO_BADDYPROPS) {
                    let m = match &changed {
                        Some(c) => crate::baddies::message(bid, c, o.version),
                        None => b.message(o.version),
                    };
                    let _ = o.outbox.send(vec![m]);
                }
            }
        }
    }

    /// A client's update of an NPC in its level: kept, and passed on to the
    /// others there. An NPC of another level, or none, is ignored.
    fn npc_props(&mut self, id: u16, raw: &[u8]) {
        let Some(p) = self.players.get(&id) else {
            return;
        };
        let (Some(head), Some(rest)) = (raw.get(..3), raw.get(3..)) else {
            return;
        };
        let npc_id = head
            .iter()
            .fold(0u32, |a, b| a << 7 | u32::from(b.wrapping_sub(0x20) & 0x7F));
        let Some(npc) = self
            .npcs
            .get_mut(&p.level)
            .and_then(|l| l.iter_mut().find(|n| n.id == npc_id))
        else {
            return;
        };
        let changed = npc.update(rest, p.profile);
        if changed.is_empty() {
            return;
        }
        let name = self.loaded.get(&p.level).map_or(&p.level, |l| &l.name);
        for (&other, o) in &self.players {
            if other != id && o.level == p.level {
                if let Some(m) = crate::npcs::message(npc_id, &changed, o.profile) {
                    for m in under_gmap(o.gmap.as_ref(), name, vec![m]) {
                        let _ = o.outbox.send(vec![m]);
                    }
                }
            }
        }
    }

    /// A player's own prop update, passed on to the others in the level.
    fn props(&mut self, id: u16, raw: &[u8], colors_tail: Option<&[u8]>) {
        let Some(p) = self.players.get_mut(&id) else {
            return;
        };
        let counted: Vec<(u8, Option<Vec<u8>>)> = COUNTED
            .iter()
            .map(|&i| (i, p.props.values().get(&i).cloned()))
            .collect();
        if let Some(hub) = &self.npc {
            hub.props(id, raw, p.profile.server.prop10_bow);
        }
        let before: Vec<(u8, Option<Vec<u8>>)> = [GMAPLEVELX, GMAPLEVELY]
            .iter()
            .map(|&i| (i, p.props.values().get(&i).cloned()))
            .collect();
        let (was_cell, (ox, oy)) = (
            p.gmap.as_ref().map(|g| g.cell),
            (p.props.x().unwrap_or(0.0), p.props.y().unwrap_or(0.0)),
        );
        let was_dead = status_of(&p.props) & DEAD != 0;
        let (hearts_before, carry_before) = (
            p.props.values().get(&HEARTS).cloned(),
            p.props.values().get(&CARRY).cloned(),
        );
        let pk_on = self.rules.pk_flag(p.version) && status_of(&p.props) & PK_FLAG != 0;
        let mut change = p.props.apply_colors(raw, p.version, colors_tail);
        // Under the flag a living player's own hearts are not taken
        // (GServer 1.28 beta 2 and 1.3; `rules = 1999`, builds before 1.3).
        if pk_on && change.has(HEARTS) && hearts_of(hearts_before.as_ref()) > 0 {
            p.props.restore(&mut change, &[(HEARTS, hearts_before)]);
        }
        // Read from the message itself: the same time sent again starts
        // the flag again.
        let pk_time = self
            .rules
            .pk_flag(p.version)
            .then(|| {
                parse_player_props_with(raw, others::bow_prop10(p.version))
                    .into_iter()
                    .rfind(|q| q.id == PK_TIME)
                    .and_then(|q| seihai_core::protocol::read_gshort(&q.raw))
            })
            .flatten();
        let died = !was_dead && change.byte(STATUS).is_some_and(|s| s & DEAD != 0);
        if died {
            p.deaths = p.deaths.saturating_add(1);
        }
        let stale = std::mem::take(&mut p.stale).filter(|&(sx, sy)| {
            let (x, y) = (p.props.x().unwrap_or(0.0), p.props.y().unwrap_or(0.0));
            Props::moves(&change) && (x - sx).abs() <= 0.5 && (y - sy).abs() <= 0.5
        });
        if stale.is_some() {
            // Not passed on, not checked; the next position is.
            p.props.put_back(&mut change, ox, oy, &[]);
            p.stale = None;
        } else if !Props::moves(&change) {
            p.stale = stale;
        }
        if Props::moves(&change) && self.anticheat.is_some() {
            let cell = was_cell.map_or((0, 0), |c| {
                (
                    change.byte(GMAPLEVELX).unwrap_or(c.0),
                    change.byte(GMAPLEVELY).unwrap_or(c.1),
                )
            });
            let local = LocalPos::new(p.props.x().unwrap_or(0.0), p.props.y().unwrap_or(0.0));
            let g = local.to_global(cell);
            if let Some((kind, d)) = p.walk.step(g.x, g.y, Instant::now()) {
                let what = format!("{d:.1} tiles to {} {}", g.x, g.y);
                if self.report(id, kind, what) {
                    let Some(p) = self.players.get_mut(&id) else {
                        return;
                    };
                    p.props.put_back(&mut change, ox, oy, &before);
                    let mut back = others::own_position(ox, oy);
                    for (i, v) in &before {
                        if let Some(v) = v {
                            back.push((*i, v.clone()));
                        }
                    }
                    if let Some(m) = others::own_message(p.profile, &back) {
                        let _ = p.outbox.send(vec![m]);
                    }
                } else if let Some(p) = self.players.get_mut(&id) {
                    p.walk.accept(g.x, g.y);
                }
            }
        }
        let Some(p) = self.players.get_mut(&id) else {
            return;
        };
        let cell = p.gmap.as_ref().map(|g| {
            (
                g.cell,
                (
                    change.byte(GMAPLEVELX).unwrap_or(g.cell.0),
                    change.byte(GMAPLEVELY).unwrap_or(g.cell.1),
                ),
            )
        });
        if let Some((_, now)) = cell.filter(|(was, now)| was != now) {
            let before = p.level.clone();
            // The player changes level: what moved so far goes out to the
            // level it was meant for, first.
            self.flush();
            self.cross(id, now);
            // Into a new level: the players there met the player with
            // every prop, so this change is not said again.
            if self.players.get(&id).is_some_and(|p| p.level != before) {
                self.chat_to_npc(id, &change);
                return;
            }
        }
        if !self.players.contains_key(&id) {
            return;
        }
        if self.rules.era == crate::rules::Era::Y1999 {
            if let Some(p) = self.players.get_mut(&id) {
                let told = p.props.limit_1999(&mut change);
                if let Some(m) = others::own_message(p.profile, &told) {
                    let _ = p.outbox.send(vec![m]);
                }
            }
        }
        self.check_counted(id, &mut change, &counted);
        if change.has(NICKNAME) {
            self.to_rcs(None, self.player_entry(id));
        }
        // On the 1999 servers a new nickname or head reaches every player
        // online, not only the level (`docs/ORIGINAL-SERVERS.md`).
        if self.rules.era == crate::rules::Era::Y1999 && (change.has(NICKNAME) || change.has(HEAD))
        {
            let only = Props::only(&change, &[NICKNAME, HEAD]);
            if let Some(level) = self.players.get(&id).map(|p| p.level.clone()) {
                for (&o, op) in &self.players {
                    if o != id && op.level != level {
                        if let Some(m) = others::message(op.profile, id, &only, &[]) {
                            let _ = op.outbox.send(vec![m]);
                        }
                    }
                }
            }
        }
        self.chat_to_npc(id, &change);
        if !change.is_empty() {
            self.pending.entry(id).or_default().merge(change);
        }
        if died && self.rules.dead_leader_hands_off() {
            self.dead_leader(id);
        }
        if let Some(t) = pk_time {
            self.pk_flag(id, t);
        }
        if self.rules.one_carrier() {
            self.one_carrier(id, carry_before);
        }
    }

    /// Prop 25 from a build before 1.3 under `rules = 1999`: the
    /// player-killer time, in seconds. Any time but 0 sets status bit 0x20
    /// for that long; the player and the level are told.
    fn pk_flag(&mut self, id: u16, secs: u16) {
        if secs == 0 {
            return;
        }
        let Some(p) = self.players.get_mut(&id) else {
            return;
        };
        p.pk_until = Some(Instant::now() + Duration::from_secs(u64::from(secs)));
        let status = status_of(&p.props) | PK_FLAG;
        self.set_status(id, status);
    }

    /// Player-killer flags whose time ran out are taken off.
    fn pk_timers(&mut self, now: Instant) {
        let due: Vec<u16> = self
            .players
            .iter_mut()
            .filter(|(_, p)| p.pk_until.is_some_and(|t| t <= now))
            .map(|(&id, p)| {
                p.pk_until = None;
                id
            })
            .collect();
        for id in due {
            if let Some(p) = self.players.get(&id) {
                let status = status_of(&p.props) & !PK_FLAG;
                self.set_status(id, status);
            }
        }
    }

    /// Set a player's status (prop 18): they and the others in their level
    /// are told.
    fn set_status(&mut self, id: u16, status: u8) {
        let Some(p) = self.players.get_mut(&id) else {
            return;
        };
        let change = p
            .props
            .apply(&[gchar(STATUS), gchar(status)], ClientVersion::V222);
        if let Some(m) = others::own_message(p.profile, &[(STATUS, vec![gchar(status)])]) {
            let _ = p.outbox.send(vec![m]);
        }
        let level = p.level.clone();
        self.tell_level(&level, id, &change, &[]);
    }

    /// A player claiming an NPC (prop 24) that another player in the level
    /// already carries is refused, as on the 1999 servers: the claim is
    /// undone, the sprite keeps only its direction, and the player is told
    /// both.
    fn one_carrier(&mut self, id: u16, before: Option<Vec<u8>>) {
        let Some(p) = self.players.get(&id) else {
            return;
        };
        let Some(npc) = p.props.values().get(&CARRY).cloned() else {
            return;
        };
        if Some(&npc) == before.as_ref()
            || seihai_core::protocol::read_gint3(&npc).unwrap_or(0) == 0
        {
            return;
        }
        let taken = self.players.iter().any(|(&o, op)| {
            o != id && op.level == p.level && op.props.values().get(&CARRY) == Some(&npc)
        });
        if !taken {
            return;
        }
        let Some(p) = self.players.get_mut(&id) else {
            return;
        };
        let sprite = p
            .props
            .values()
            .get(&SPRITE)
            .and_then(|v| v.first())
            .map_or(2, |b| b.wrapping_sub(0x20))
            & 3;
        let carry = before.unwrap_or_else(|| vec![0x20; 3]);
        let mut raw = vec![gchar(SPRITE), gchar(sprite), gchar(CARRY)];
        raw.extend_from_slice(&carry);
        let change = p.props.apply(&raw, ClientVersion::V222);
        if let Some(m) =
            others::own_message(p.profile, &[(SPRITE, vec![gchar(sprite)]), (CARRY, carry)])
        {
            let _ = p.outbox.send(vec![m]);
        }
        if !change.is_empty() {
            self.pending.entry(id).or_default().merge(change);
        }
    }

    /// A leader who died stops running the level's baddies: the next
    /// player there leads, and the dead one comes last (1999 rules).
    fn dead_leader(&mut self, id: u16) {
        let Some(level) = self.players.get(&id).map(|p| p.level.clone()) else {
            return;
        };
        if self.leader_of(&level) != Some(id) {
            return;
        }
        let next = self
            .players
            .iter()
            .filter(|(&o, p)| o != id && p.level == level)
            .min_by_key(|(&o, p)| (p.three_d, p.gmap.is_some(), o))
            .map(|(&o, p)| (o, p.outbox.clone()));
        if let Some((o, outbox)) = next {
            self.leaders.insert(level, o);
            let _ = outbox.send(vec![crate::wire::msg(PLO_ISLEADER, b"")]);
        }
    }

    /// The items check (`anticheat.items`): a counted prop the client
    /// raised past what the server gave. `before` holds the values before
    /// the update. Hearts may come back up to the max after a death (the
    /// client's own respawn). A correction puts the server's values back,
    /// tells the player, and keeps them out of `change`.
    fn check_counted(&mut self, id: u16, change: &mut Change, before: &[(u8, Option<Vec<u8>>)]) {
        if self.anticheat.is_none() {
            return;
        }
        let Some(p) = self.players.get(&id) else {
            return;
        };
        let now = p.props.values();
        let old = |i: u8| {
            before
                .iter()
                .find(|(k, _)| *k == i)
                .and_then(|(_, v)| v.as_ref())
        };
        let max_half = counted_value(1, old(1)).saturating_mul(2);
        let raised: Vec<(u8, u32, u32)> = COUNTED
            .iter()
            .filter_map(|&i| {
                let (was, is) = (counted_value(i, old(i)), counted_value(i, now.get(&i)));
                // Unknown before (nothing from the account yet): nothing
                // to compare with.
                old(i)?;
                let respawn = i == 2 && was == 0 && is <= max_half;
                (is > was && !respawn).then_some((i, was, is))
            })
            .collect();
        if raised.is_empty() {
            return;
        }
        let what = raised
            .iter()
            .map(|(i, was, is)| format!("{} {was} to {is}", counted_name(*i)))
            .collect::<Vec<_>>()
            .join(", ");
        if !self.report(id, Kind::Items, what) {
            return;
        }
        let Some(p) = self.players.get_mut(&id) else {
            return;
        };
        let back: Vec<(u8, Option<Vec<u8>>)> = raised
            .iter()
            .map(|(i, _, _)| (*i, old(*i).cloned()))
            .collect();
        p.props.restore(change, &back);
        let own: Vec<(u8, Vec<u8>)> = back
            .into_iter()
            .filter_map(|(i, v)| v.map(|v| (i, v)))
            .collect();
        if let Some(m) = others::own_message(p.profile, &own) {
            let _ = p.outbox.send(vec![m]);
        }
    }

    /// The tick: every receiver gets the batched changes of the others in
    /// its level, in one body. The messages depend only on the receiver's
    /// build, so each level's batch is written once per build there and
    /// each receiver gets a copy without its own message.
    fn flush(&mut self) {
        if self.pending.is_empty() {
            return;
        }
        let pending = std::mem::take(&mut self.pending);
        let mut by_level: HashMap<&str, Vec<(u16, &Change)>> = HashMap::new();
        for (id, change) in &pending {
            if let Some(p) = self.players.get(id) {
                by_level.entry(&p.level).or_default().push((*id, change));
            }
        }
        // (level, build) to the batch body and where each mover's message
        // sits in it.
        let mut written: HashMap<(&str, ClientVersion), Batch> = HashMap::new();
        for (&rid, r) in &self.players {
            let Some(moved) = by_level.get(r.level.as_str()) else {
                continue;
            };
            let (all, spans) = written
                .entry((r.level.as_str(), r.version))
                .or_insert_with(|| {
                    let mut body = Vec::new();
                    let mut spans = Vec::new();
                    for &(id, change) in moved {
                        if let Some(m) = others::message(r.profile, id, change, &[]) {
                            spans.push((id, body.len(), body.len() + m.len()));
                            body.extend(m);
                        }
                    }
                    (body, spans)
                });
            let body = match spans.iter().find(|s| s.0 == rid) {
                Some(&(_, from, to)) => [&all[..from], &all[to..]].concat(),
                None => all.clone(),
            };
            if !body.is_empty() {
                let _ = r.outbox.send(vec![body]);
            }
        }
    }

    /// `change` about player `id` to everyone else in `level`.
    fn tell_level(&self, level: &str, id: u16, change: &Change, tail: &[(u8, &[u8])]) {
        for (&other, p) in &self.players {
            if other != id && p.level == level {
                if let Some(m) = others::message(p.profile, id, change, tail) {
                    let _ = p.outbox.send(vec![m]);
                }
            }
        }
    }

    /// A message from the NPC-server. See the module notes for what each
    /// becomes.
    fn apply_npc(&mut self, m: Message) {
        match m {
            Message::NpcAdded {
                npc_id,
                level,
                props,
            } => self.npc_added(npc_id, &latin1_text(&level), &props),
            Message::NpcProps { npc_id, props } => self.server_npc_props(npc_id, &props),
            Message::NpcDeleted { npc_id } => self.npc_deleted(npc_id),
            Message::SetPlayerProps { player_id, props } => {
                self.set_player_props(player_id, &props)
            }
            Message::WarpPlayer {
                player_id,
                level,
                x,
                y,
            } => {
                // NPC-server / setlevel2 half-tiles are level-local.
                self.warp_to(
                    Warp {
                        player: player_id,
                        level: latin1_text(&level),
                        at: LocalPos::new(f32::from(x) / 2.0, f32::from(y) / 2.0),
                        mod_time: None,
                    },
                    true,
                )
            }
            Message::AddWeapon { player_id, weapon } => self.add_weapon(player_id, &weapon),
            Message::ServerFlag { name, set, value } => {
                self.server_flag(latin1_text(&name), set, latin1_text(&value))
            }
            Message::Pm { player_id, text } => self.npc_pm(player_id, &text),
            Message::NpcShape { npc_id, kind, w, h } => {
                if let Some(n) = self.server_npcs.get_mut(&npc_id) {
                    n.shape = Some((kind, w, h));
                }
            }
            Message::PlaySound { .. } => {
                self.note("PLAY_SOUND", "no client build reads a server sound")
            }
            Message::StopSound { .. } => {
                self.note("STOP_SOUND", "no client build reads a server sound")
            }
            Message::StopMidi { .. } => {
                self.note("STOP_MIDI", "no client build reads a server sound")
            }
            Message::NpcTriggerAction {
                level,
                x,
                y,
                action,
                params,
            } => self.npc_trigger_action(&level, x, y, &action, &params),
            Message::SendToNc { text } => self.send_to_nc(&text),
            Message::SendToRc { text } => self.send_to_rc(&text),
            other => eprintln!("npcserver: message 0x{:02x} is not the world's", other.id()),
        }
    }

    /// Bridge a script action through the existing project client-action format.
    /// Player zero denotes the server and NPC zero means no named origin NPC.
    fn npc_trigger_action(&mut self, level: &[u8], x: u16, y: u16, action: &[u8], params: &[u8]) {
        // Validate before using the client helper, whose coordinate clamp must
        // not silently move a script's action to another point.
        if x > 223
            || y > 223
            || action.is_empty()
            || action.contains(&b',')
            || action.contains(&b'\n')
            || params.contains(&b'\n')
            || action.contains(&0)
            || params.contains(&0)
        {
            self.note(
                "NPC_TRIGGER_ACTION",
                "action is outside the client bridge's representable domain",
            );
            return;
        }
        let client = seihai_core::net::trigger_action_message(
            f32::from(x) / 2.0,
            f32::from(y) / 2.0,
            &latin1_text(action),
            &latin1_text(params),
        );
        let mut payload = Vec::with_capacity(client.len());
        crate::wire::gshort(0, &mut payload);
        // Reuse the fields, not the client's packet id or newline.
        payload.extend_from_slice(&client[1..client.len() - 1]);
        let message = crate::wire::msg(crate::wire::ids::PLO_TRIGGERACTION, &payload);
        if !crate::codec::Codec::fits_npc_action(&message) {
            self.note(
                "NPC_TRIGGER_ACTION",
                "action does not fit the common client transport envelope",
            );
            return;
        }
        let level = latin1_text(level).to_ascii_lowercase();
        for player in self.players.values() {
            if player.level == level && player.profile.reads(crate::wire::ids::PLO_TRIGGERACTION) {
                let _ = player.outbox.send(vec![message.clone()]);
            }
        }
        // The NPC-server already ran this action on its NPCs. Never echo it.
    }

    /// Log once that a link message is not passed on.
    fn note(&mut self, what: &'static str, why: &str) {
        if self.noted.insert(what) {
            eprintln!("npcserver: {what} is dropped: {why}");
        }
    }

    /// `msgs` to every player in `level` (lower case) but `except`, each
    /// built for the receiver; NPC messages go under the gmap for a player
    /// who plays the level as a gmap cell.
    fn to_level_npc(&self, level: &str, make: impl Fn(&Online) -> Option<Vec<u8>>) {
        let name = self.loaded.get(level).map_or(level, |l| &l.name);
        for o in self.players.values() {
            if o.level != level {
                continue;
            }
            if let Some(m) = make(o) {
                for m in under_gmap(o.gmap.as_ref(), name, vec![m]) {
                    let _ = o.outbox.send(vec![m]);
                }
            }
        }
    }

    /// `NPC_ADDED`: a server NPC in `level`. The level is read if it is
    /// not yet, so its own NPCs keep their place. An id that is in use is
    /// taken down first.
    fn npc_added(&mut self, npc_id: u32, level: &str, props: &[u8]) {
        if self.server_npcs.contains_key(&npc_id) {
            self.npc_deleted(npc_id);
        }
        let key = match self.find_level(level) {
            Ok(l) => l.name.to_ascii_lowercase(),
            Err(_) => level.to_ascii_lowercase(),
        };
        self.last_npc += 1;
        let npc = Npc::from_link(self.last_npc, props);
        self.server_npcs.insert(
            npc_id,
            ServerNpc {
                level: key.clone(),
                id: npc.id,
                shape: None,
            },
        );
        self.to_level_npc(&key, |o| {
            npc.message_on(o.profile, o.gmap.as_ref().map(|g| g.cell))
        });
        self.npcs.entry(key).or_default().push(npc);
    }

    /// `NPC_PROPS`: what changed goes to the players in the level.
    fn server_npc_props(&mut self, npc_id: u32, props: &[u8]) {
        let Some(s) = self.server_npcs.get(&npc_id).cloned() else {
            return;
        };
        let Some(npc) = self
            .npcs
            .get_mut(&s.level)
            .and_then(|l| l.iter_mut().find(|n| n.id == s.id))
        else {
            return;
        };
        let changed = npc.update(props, ClientVersion::V222);
        if changed.is_empty() {
            return;
        }
        self.to_level_npc(&s.level, |o| {
            crate::npcs::message(s.id, &changed, o.profile)
        });
    }

    /// A client's `putnpc`: a new NPC in its level, sent to everyone there
    /// (`putnpc.rs`).
    fn put_npc(&mut self, id: u16, put: &crate::putnpc::Put, script: &str) {
        if !self.rules.put_npcs() {
            return;
        }
        let Some(level) = self.players.get(&id).map(|p| p.level.clone()) else {
            return;
        };
        self.last_npc += 1;
        let npc = Npc::put(self.last_npc, &put.image, script, put.x2, put.y2);
        self.put.insert(npc.id);
        self.to_level_npc(&level, |o| {
            npc.message_on(o.profile, o.gmap.as_ref().map(|g| g.cell))
        });
        self.npcs.entry(level).or_default().push(npc);
    }

    /// A client's `PLI_NPCDEL`: an NPC a client put in the sender's level
    /// goes, and the level is told (`putnpc.rs`).
    fn npc_del(&mut self, id: u16, npc: u32) {
        if !self.rules.put_npcs() || !self.put.contains(&npc) {
            return;
        }
        let Some(level) = self.players.get(&id).map(|p| p.level.clone()) else {
            return;
        };
        let Some(l) = self.npcs.get_mut(&level) else {
            return;
        };
        let before = l.len();
        l.retain(|n| n.id != npc);
        if l.len() == before {
            return;
        }
        self.put.remove(&npc);
        let mut p = Vec::new();
        crate::wire::gint3(npc, &mut p);
        let m = crate::wire::msg(PLO_NPCDEL, &p);
        self.to_level_npc(&level, |o| o.profile.reads(PLO_NPCDEL).then(|| m.clone()));
    }

    /// `NPC_DELETED`: gone from its level, `PLO_NPCDEL` to the players there.
    fn npc_deleted(&mut self, npc_id: u32) {
        let Some(s) = self.server_npcs.remove(&npc_id) else {
            return;
        };
        if let Some(l) = self.npcs.get_mut(&s.level) {
            l.retain(|n| n.id != s.id);
        }
        let mut p = Vec::new();
        crate::wire::gint3(s.id, &mut p);
        let m = crate::wire::msg(PLO_NPCDEL, &p);
        self.to_level_npc(&s.level, |o| o.profile.reads(PLO_NPCDEL).then(|| m.clone()));
    }

    /// The link closed: every server NPC goes.
    fn npc_gone(&mut self) {
        let ids: Vec<u32> = self.server_npcs.keys().copied().collect();
        for id in ids {
            self.npc_deleted(id);
        }
    }

    /// `SET_PLAYER_PROPS` (2.22 encoding): the player's own props, the
    /// others in the level, and `PLAYER_PROPS` to the link. The NPC-server
    /// is a trusted source, so no anti-cheat check refuses it; a move puts
    /// the walk check at the new spot.
    /// An RC's 76 on player `id`: the props it may set go through
    /// [`Self::set_player_props`] (the player and the level see them, as
    /// from the NPC-server), and its flags replace the player's.
    fn rc_props_set(&mut self, id: u16, set: &crate::rcprops::Set) {
        let mut raw = Vec::new();
        for (&prop, v) in &set.props {
            if crate::rcprops::LIVE.contains(&prop) {
                raw.push(gchar(prop));
                raw.extend_from_slice(v);
            }
        }
        if !raw.is_empty() {
            self.set_player_props(id, &raw);
        }
        if let Some(p) = self.players.get_mut(&id) {
            p.flags = set.flags.iter().map(|f| split_flag(f)).collect();
        }
    }

    fn set_player_props(&mut self, id: u16, raw: &[u8]) {
        let Some(p) = self.players.get_mut(&id) else {
            return;
        };
        let was = p.props.x().zip(p.props.y());
        let change = p.props.apply(raw, ClientVersion::V222);
        let mut own: Vec<(u8, Vec<u8>)> = parse_player_props_with(raw, false)
            .into_iter()
            .filter(|q| !matches!(q.id, 14 | 15 | 16 | 50 | 51 | 78 | 79))
            .map(|q| (q.id, q.raw))
            .collect();
        if Props::moves(&change) {
            let (x, y) = (p.props.x().unwrap_or(0.0), p.props.y().unwrap_or(0.0));
            own.extend(others::own_position(x, y));
            p.stale = was;
            // SET_PLAYER_PROPS X/Y are level-local; Walk wants global.
            let g = p.global();
            p.walk = Walk::at(g.x, g.y, Instant::now());
        }
        if let Some(m) = others::own_message(p.profile, &own) {
            let _ = p.outbox.send(vec![m]);
        }
        if change.has(NICKNAME) {
            self.to_rcs(None, self.player_entry(id));
        }
        if !change.is_empty() {
            self.pending.entry(id).or_default().merge(change);
        }
        if let Some(hub) = &self.npc {
            hub.props(id, raw, false);
        }
    }

    /// `ADD_WEAPON`: the player gets the weapon and keeps it. A default
    /// weapon goes as `PLO_DEFAULTWEAPON` (43), one of the world's weapons
    /// as `PLO_NPCWEAPONADD` (33) with its image and script. Any other
    /// name goes as a weapon with that name and nothing else (33), as
    /// before the world had weapons.
    fn add_weapon(&mut self, id: u16, weapon: &[u8]) {
        let name = latin1_text(weapon).trim().to_string();
        let Some(p) = self.players.get_mut(&id) else {
            return;
        };
        if name.is_empty() {
            return;
        }
        if !p.weapons.iter().any(|w| w.eq_ignore_ascii_case(&name)) {
            p.weapons.push(name.clone());
        }
        let plo = &p.profile.core.protocol.plo;
        let m = match crate::weapons::give(&self.weapons, &name, p.profile) {
            Some(m) => m,
            None if crate::weapons::default_id(&name).is_none()
                && self.weapons.get(&name).is_none()
                && plo.contains(PLO_NPCWEAPONADD) =>
            {
                let mut b = Vec::new();
                crate::wire::gstring(weapon, &mut b);
                crate::wire::msg(PLO_NPCWEAPONADD, &b)
            }
            None => return,
        };
        let _ = p.outbox.send(vec![m]);
    }

    /// The weapons a player's account holds, after the login burst. A
    /// name the world has no weapon for is logged and kept in the account.
    fn send_weapons(&mut self, id: u16) {
        let Some(p) = self.players.get(&id) else {
            return;
        };
        let mut out = Vec::new();
        for name in &p.weapons {
            match crate::weapons::give(&self.weapons, name, p.profile) {
                Some(m) => out.push(m),
                None if crate::weapons::default_id(name).is_none()
                    && self.weapons.get(name).is_none() =>
                {
                    eprintln!("player {id}: weapon {name} is not in the world's weapons/");
                }
                None => {}
            }
        }
        if !out.is_empty() {
            let _ = p.outbox.send(vec![out.concat()]);
        }
    }

    /// `PLI_WEAPONADD` (33): type 0 and a default weapon's item id, or
    /// type 1 and the `GINT3` id of the level NPC whose `toweapons` the
    /// player ran. The NPC must be in the player's level and its script
    /// must name the weapon; a weapon the world does not have yet is made
    /// from the NPC's image and script and written to `weapons/`. The
    /// player keeps it, and is sent the world's copy.
    fn weapon_add(&mut self, id: u16, raw: &[u8]) {
        let Some(p) = self.players.get(&id) else {
            return;
        };
        let name = match raw {
            [t, item, ..] if t.wrapping_sub(0x20) == 0 => {
                match crate::weapons::default_name(item.wrapping_sub(0x20)) {
                    Some(n) => n.to_string(),
                    None => {
                        eprintln!(
                            "player {id}: weapon add refused: item {} is no default weapon",
                            item.wrapping_sub(0x20)
                        );
                        return;
                    }
                }
            }
            [_, rest @ ..] => {
                let Some(npc_id) = seihai_core::protocol::read_gint3(rest) else {
                    eprintln!("player {id}: weapon add refused: no NPC id");
                    return;
                };
                let Some(npc) = self
                    .npcs
                    .get(&p.level)
                    .and_then(|l| l.iter().find(|n| n.id == npc_id as u32))
                else {
                    eprintln!(
                        "player {id}: weapon add refused: NPC {npc_id} is not in {}",
                        p.level
                    );
                    return;
                };
                let Some(script) = &npc.script else {
                    eprintln!("player {id}: weapon add refused: NPC {npc_id} has no script");
                    return;
                };
                let source = script.prepared().source().to_string();
                let Some(name) = crate::weapons::toweapons_name(&source).into_iter().next() else {
                    eprintln!("player {id}: weapon add refused: NPC {npc_id} has no toweapons");
                    return;
                };
                if self.weapons.get(&name).is_none() {
                    let image = npc
                        .props
                        .get(&crate::npcs::IMAGE)
                        .and_then(|v| v.get(1..))
                        .map(latin1_text)
                        .unwrap_or_default();
                    self.weapons
                        .add(crate::weapons::Weapon::new(&name, &image, &source));
                }
                name
            }
            _ => return,
        };
        self.add_weapon(id, &crate::wire::latin1(&name));
    }

    /// `PLI_UPDATESCRIPT` (158): the client's cached copy of a weapon did
    /// not match `PLO_WEAPONHASH`, and it asks for the weapon by name. It
    /// gets the bytecode (`PLO_UNKNOWN132`) only for a weapon it holds;
    /// any other name is not answered.
    fn update_script(&mut self, id: u16, raw: &[u8]) {
        let Some(p) = self.players.get(&id) else {
            return;
        };
        let name = latin1_text(raw).trim().to_string();
        if !p.weapons.iter().any(|w| w.eq_ignore_ascii_case(&name)) {
            return;
        }
        if let Some(m) = self
            .weapons
            .get(&name)
            .and_then(|w| w.bytecode_message(p.profile))
        {
            let _ = p.outbox.send(vec![m]);
        }
    }

    /// `PLI_UPDATECLASS` (161): `GINT5` CRC of the client's stored body,
    /// then the class name. Builds that read 133 get the class bytecode
    /// (or an empty class when the world has no such name); a matching
    /// CRC is not answered (`classes.rs`).
    fn update_class(&mut self, id: u16, raw: &[u8]) {
        let Some(p) = self.players.get(&id) else {
            return;
        };
        let Some((crc_bytes, name_bytes)) = raw.split_at_checked(5) else {
            return;
        };
        let crc = crate::wire::read_gint5(crc_bytes) as u32;
        let name = latin1_text(name_bytes).trim().to_string();
        if name.is_empty() {
            return;
        }
        if let Some(m) = self.classes.answer(&name, crc, p.profile) {
            let _ = p.outbox.send(vec![m]);
        }
    }

    /// `PLI_TOWEAPON` (25), which 1.21 to 1.37 send for a weapon they
    /// hold: `GCHAR` length and the name, then the image and script as in
    /// `PLO_NPCWEAPONADD`. Only the name is read. The player keeps the
    /// weapon when the world already has it, or when an NPC in the
    /// player's level gives it with `toweapons` (then the world's copy is
    /// made from that NPC, as for `PLI_WEAPONADD` type 1). A script the
    /// client wrote itself is never kept or passed on. GServer 1.3 adds
    /// the weapon to the account the same way (`docs/ORIGINAL-SERVERS.md`).
    fn weapon_upload(&mut self, id: u16, raw: &[u8]) {
        let Some(p) = self.players.get(&id) else {
            return;
        };
        let Some((&n, rest)) = raw.split_first() else {
            return;
        };
        let Some(name) = rest.get(..usize::from(n.wrapping_sub(0x20))) else {
            return;
        };
        let name = latin1_text(name).trim().to_string();
        if name.is_empty() {
            return;
        }
        if crate::weapons::default_id(&name).is_none() && self.weapons.get(&name).is_none() {
            let giver = self.npcs.get(&p.level).and_then(|l| {
                l.iter().find(|npc| {
                    npc.script.as_ref().is_some_and(|s| {
                        crate::weapons::toweapons_name(s.prepared().source())
                            .iter()
                            .any(|w| w.eq_ignore_ascii_case(&name))
                    })
                })
            });
            let Some(npc) = giver else {
                eprintln!("player {id}: weapon upload {name} refused: no such weapon and no NPC here gives it");
                return;
            };
            let source = npc
                .script
                .as_ref()
                .map(|s| s.prepared().source().to_string())
                .unwrap_or_default();
            let image = npc
                .props
                .get(&crate::npcs::IMAGE)
                .and_then(|v| v.get(1..))
                .map(latin1_text)
                .unwrap_or_default();
            self.weapons
                .add(crate::weapons::Weapon::new(&name, &image, &source));
        }
        let Some(p) = self.players.get_mut(&id) else {
            return;
        };
        if !p.weapons.iter().any(|w| w.eq_ignore_ascii_case(&name)) {
            p.weapons.push(name);
        }
    }

    /// `PLI_PRIVATEMESSAGE` (28) from a player: a count, that many ids
    /// and the text (`GCHAR`s from a build whose player id is one byte,
    /// else `GSHORT`s). Each listed player online gets it in the form
    /// their build reads (`others::private_message`). As on GServer 1.3:
    /// a text over [`MAX_PM`] bytes is refused with an admin message, and
    /// a listed player whose build reads no private messages makes the
    /// server tell the sender so (`PLO_PRIVATEMESSAGE` with that id and
    /// a `"Server message:"`). Ids that are not online are passed over.
    fn player_pm(&mut self, id: u16, raw: &[u8]) {
        let Some(p) = self.players.get(&id) else {
            return;
        };
        let narrow = p.profile.server.one_byte_id;
        let Some((to, text)) = parse_pm(raw, narrow) else {
            return;
        };
        if text.len() > MAX_PM {
            if p.profile.reads(crate::rc::PLO_RC_ADMINMESSAGE) {
                let mut b = b"Server message:".to_vec();
                b.push(0xA7);
                b.extend_from_slice(b"Your message was too long.");
                let _ = p
                    .outbox
                    .send(vec![crate::wire::msg(crate::rc::PLO_RC_ADMINMESSAGE, &b)]);
            }
            return;
        }
        let nick = p
            .props
            .values()
            .get(&0)
            .and_then(|v| v.get(1..))
            .unwrap_or_default()
            .to_vec();
        let account = crate::wire::latin1(&p.account);
        let sender = p.profile;
        let mut back = Vec::new();
        let mut done = HashSet::new();
        for t in to {
            if t == id || !done.insert(t) {
                continue;
            }
            let Some(o) = self.players.get(&t) else {
                continue;
            };
            if o.profile.reads(PLO_PRIVATEMESSAGE) {
                let m = others::private_message(o.profile, id, &nick, &account, text);
                let _ = o.outbox.send(vec![m]);
            } else if let Some(m) = others::server_message(sender, t, OLD_BUILD_PM) {
                back.extend(m);
            }
        }
        if !back.is_empty() {
            if let Some(p) = self.players.get(&id) {
                let _ = p.outbox.send(vec![back]);
            }
        }
    }

    /// `PLI_REQUESTUPDATEBOARD` (130): the level name, its mod time and a
    /// rectangle. No server's answer is known (GServer-v2 sends nothing,
    /// and neither 1999 server has the id), so this one sends the kept
    /// changes of that level that touch the rectangle, the same messages
    /// an arriving player gets (`PLO_BOARDMODIFY`, or 186 on a gmap). A
    /// level the player is not in, or has no changes, gets nothing.
    fn request_board(&mut self, id: u16, raw: &[u8]) {
        let Some(p) = self.players.get(&id) else {
            return;
        };
        let Some(r) = crate::board::UpdateRequest::parse(raw) else {
            return;
        };
        let level = r.level.to_ascii_lowercase();
        let place = self.gmaps.find(&level);
        let Some(form) = board_form(p, &level, place.as_ref()) else {
            return;
        };
        let Some(changes) = self.boards.get(&level) else {
            return;
        };
        let msgs = changes.messages_in(r.rect(), form);
        if !msgs.is_empty() {
            let _ = p.outbox.send(vec![msgs.concat()]);
        }
    }

    /// `SERVER_FLAG`: kept, and set or unset for everyone online.
    fn server_flag(&mut self, name: String, set: bool, value: String) {
        let name = name.trim().to_string();
        if name.is_empty() {
            return;
        }
        let (id, text) = if set {
            self.server_flags.insert(name.clone(), value.clone());
            (PLO_FLAGSET, flag_text(&name, &value))
        } else {
            if self.server_flags.remove(&name).is_none() {
                return;
            }
            (PLO_FLAGDEL, name.clone())
        };
        let m = crate::wire::msg(id, &crate::wire::latin1(&text));
        for p in self.players.values() {
            if p.profile.reads(id) {
                let _ = p.outbox.send(vec![m.clone()]);
            }
        }
        self.save_server_flags();
        if let Some(hub) = &self.npc {
            hub.server_flags(
                self.server_flags
                    .iter()
                    .map(|(n, v)| crate::wire::latin1(&flag_text(n, v)))
                    .collect(),
            );
        }
    }

    /// An RC's whole list: flags gone are unset, new or changed ones set,
    /// each as the NPC-server's `SERVER_FLAG` would.
    fn set_server_flags(&mut self, flags: &[String]) {
        let new: BTreeMap<String, String> = flags
            .iter()
            .map(|f| split_flag(f))
            .filter(|(n, _)| !n.is_empty())
            .collect();
        // An explicit RC retry must also retry a previous failed file save.
        // Equal live values do not need another client/NPC notification.
        if new == self.server_flags {
            self.save_server_flags();
            return;
        }
        let gone: Vec<String> = self
            .server_flags
            .keys()
            .filter(|n| !new.contains_key(*n))
            .cloned()
            .collect();
        for n in gone {
            self.server_flag(n, false, String::new());
        }
        for (n, v) in new {
            if self.server_flags.get(&n) != Some(&v) {
                self.server_flag(n, true, v);
            }
        }
    }

    /// Write the server flags to their file, if they have one.
    fn save_server_flags(&self) {
        let Some(path) = &self.flags_file else {
            return;
        };
        let mut text = String::new();
        for (n, v) in &self.server_flags {
            text.push_str(&flag_text(n, v));
            text.push('\n');
        }
        let tmp = path.with_extension("txt.new");
        let r = path
            .parent()
            .filter(|dir| !dir.as_os_str().is_empty())
            .map_or(Ok(()), std::fs::create_dir_all)
            .and_then(|()| std::fs::write(&tmp, text))
            .and_then(|()| std::fs::rename(&tmp, path));
        if let Err(e) = r {
            eprintln!("{}: {e}", path.display());
        }
    }

    /// The server flags to a player who just logged in.
    fn send_server_flags(&self, id: u16) {
        let Some(p) = self.players.get(&id) else {
            return;
        };
        if self.server_flags.is_empty() || !p.profile.reads(PLO_FLAGSET) {
            return;
        }
        let msgs: Vec<u8> = self
            .server_flags
            .iter()
            .flat_map(|(n, v)| {
                crate::wire::msg(PLO_FLAGSET, &crate::wire::latin1(&flag_text(n, v)))
            })
            .collect();
        let _ = p.outbox.send(vec![msgs]);
    }

    /// `PM`: a private message from [`NPC_SERVER_ID`], named "NPC-Server"
    /// first where the build reads other players' nicknames, as the
    /// listserver's PMs are (`server.rs`).
    fn npc_pm(&self, id: u16, text: &[u8]) {
        let Some(p) = self.players.get(&id) else {
            return;
        };
        let prof = p.profile.core;
        if !prof.protocol.plo.contains(PLO_PRIVATEMESSAGE) {
            return;
        }
        let mut out = Vec::new();
        if prof.protocol.plo.contains(PLO_OTHERPLPROPS) && prof.props.other.contains(0) {
            let mut b = Vec::new();
            others::put_id(p.profile, NPC_SERVER_ID, &mut b);
            b.push(gchar(0));
            crate::wire::gstring(b"NPC-Server", &mut b);
            out.extend(crate::wire::msg(PLO_OTHERPLPROPS, &b));
        }
        let mut b = Vec::new();
        crate::wire::gshort(NPC_SERVER_ID, &mut b);
        let quoted = |t: &[u8]| {
            let mut q = vec![b'"'];
            for &c in t {
                if c == b'"' {
                    q.push(b'"');
                }
                q.push(c);
            }
            q.push(b'"');
            q
        };
        b.extend(quoted(b""));
        b.push(b',');
        b.extend(quoted(b"Private message:"));
        b.push(b',');
        // One line: a newline would end the message.
        let text: Vec<u8> = text
            .iter()
            .map(|&c| if c == b'\n' { b' ' } else { c })
            .collect();
        b.extend(quoted(&text));
        out.extend(crate::wire::msg(PLO_PRIVATEMESSAGE, &b));
        let _ = p.outbox.send(vec![out]);
    }

    /// The next free id after the last one given out, so a freed id is not
    /// handed to someone else straight away.
    fn take_id(&mut self) -> Option<u16> {
        for _ in 1..ID_LIMIT {
            self.last_id = if self.last_id + 1 >= NPC_SERVER_ID {
                1
            } else {
                self.last_id + 1
            };
            if !self.players.contains_key(&self.last_id) && !self.rcs.contains_key(&self.last_id) {
                return Some(self.last_id);
            }
        }
        None
    }

    fn publish(&self) {
        let mut v: Vec<String> = self.by_account.keys().cloned().collect();
        v.sort();
        self.online.send_replace(v);
        self.ids.send_replace(
            self.by_account
                .iter()
                .map(|(a, &id)| (id, a.clone()))
                .collect(),
        );
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use seihai_core::protocol::SessionState;

    #[test]
    fn an_uncached_empty_class_request_gets_the_empty_reply() {
        struct Owned(PathBuf);
        impl Drop for Owned {
            fn drop(&mut self) {
                let _ = std::fs::remove_dir_all(&self.0);
            }
        }
        let root =
            std::env::temp_dir().join(format!("seihai-empty-class-request-{}", std::process::id()));
        std::fs::create_dir(&root).unwrap();
        let owned = Owned(root);
        let scripts = owned.0.join("scripts");
        let mut classes = crate::classes::Classes::load(&scripts);
        classes.set("Empty", "").unwrap();
        classes
            .set("Live", "if (created) {\n  setstring client.classok,1;\n}\n")
            .unwrap();
        assert!(std::fs::read(scripts.join("Empty.txt")).unwrap().is_empty());
        drop(classes);

        let request = |task: &mut WorldTask, player, name: &[u8], crc: u32| {
            let mut raw = Vec::new();
            crate::wire::gint5(u64::from(crc), &mut raw);
            raw.extend_from_slice(name);
            task.handle(WorldIn::UpdateClass { player, raw });
        };
        let drain = |rx: &mut mpsc::UnboundedReceiver<Vec<Vec<u8>>>| {
            let mut frames = Vec::new();
            while let Ok(batch) = rx.try_recv() {
                frames.extend(batch);
            }
            frames
        };
        for (version, reads_class) in [
            (ClientVersion::V404R2, true),
            (ClientVersion::V420R8, true),
            (ClientVersion::V222, false),
            (ClientVersion::V524R4, false),
        ] {
            let world = World::new(5, blank());
            world.set_scripts_dir(scripts.clone());
            let mut task = world.task.lock().unwrap().take().unwrap();
            let (out, mut rx) = outbox();
            let id = task
                .join("viewer", version, version.encryption(), out)
                .unwrap();
            assert_eq!(task.classes.get("Empty").unwrap().checksum(version), 0);
            if !reads_class {
                request(&mut task, id, b"Empty", 0);
                assert!(drain(&mut rx).is_empty(), "{version:?}");
                request(&mut task, id, b"Missing", 0);
                assert!(drain(&mut rx).is_empty(), "{version:?}");
                continue;
            }

            // The existing missing-class response proves this request route.
            request(&mut task, id, b"Missing", 0);
            assert_eq!(
                drain(&mut rx),
                vec![b"\x84\x20\x20\x2a\n\xa5\x27Missing\n".to_vec()],
                "{version:?}"
            );
            let crc = task.classes.get("Live").unwrap().checksum(version);
            assert_ne!(crc, 0);
            request(&mut task, id, b"Live", 0);
            let sent = drain(&mut rx);
            assert_eq!(sent.len(), 1);
            let messages = seihai_core::protocol::split_messages(&sent[0]);
            assert_eq!(messages.len(), 1);
            assert_eq!(messages[0].id, crate::wire::ids::PLO_UNKNOWN133);
            assert!(messages[0].payload.starts_with(b"$Live"));
            assert!(messages[0].payload.len() > 6, "the script is present");
            request(&mut task, id, b"Live", crc);
            assert!(drain(&mut rx).is_empty(), "a nonzero cache hit stays quiet");

            // Zero means uncached, even when the accepted class is empty.
            for _ in 0..2 {
                request(&mut task, id, b"eMpTy", 0);
                assert_eq!(
                    drain(&mut rx),
                    vec![b"\x84\x20\x20\x28\n\xa5\x25Empty\n".to_vec()],
                    "{version:?}"
                );
            }
        }
        assert!(std::fs::read(scripts.join("Empty.txt")).unwrap().is_empty());
    }

    fn flags_retry_after_file_error(clearing: bool) {
        struct Owned(std::path::PathBuf);
        impl Drop for Owned {
            fn drop(&mut self) {
                let _ = std::fs::remove_dir_all(&self.0);
            }
        }
        let root = std::env::temp_dir().join(format!(
            "seihai-server-flags-explicit-retry-{}-{}",
            std::process::id(),
            if clearing { "empty" } else { "changed" }
        ));
        std::fs::create_dir(&root).unwrap();
        let owned = Owned(root);
        std::fs::create_dir(owned.0.join("config")).unwrap();
        let path = owned.0.join("config/serverflags.txt");
        let make = || {
            let world = World::new(5, blank());
            world.set_server_flags_file(path.clone());
            let mut slot = world.task.lock().unwrap();
            slot.take().unwrap()
        };
        let apply = |task: &mut WorldTask, flags: &[String]| {
            // SET and GET use the same documented count/GSTRING payload.
            let packet = crate::rcserver::flags_reply(flags);
            let packet = seihai_core::protocol::split_messages(&packet).remove(0);
            let Some(crate::rcserver::Op::FlagsSet(flags)) =
                crate::rcserver::parse(crate::rcserver::PLI_RC_SERVERFLAGSSET, &packet.payload)
            else {
                panic!("the flag list did not parse");
            };
            let (reply, mut answer) = oneshot::channel();
            task.handle(WorldIn::SetServerFlags { flags, reply });
            answer.try_recv().unwrap();
        };
        let drain = |rx: &mut mpsc::UnboundedReceiver<Vec<Vec<u8>>>| {
            let mut out = Vec::new();
            while let Ok(batch) = rx.try_recv() {
                for frame in batch {
                    out.extend(
                        seihai_core::protocol::split_messages(&frame)
                            .into_iter()
                            .map(|m| (m.id, m.payload)),
                    );
                }
            }
            out
        };
        let mut task = make();
        let (out, mut rx) = outbox();
        task.join("alice", ClientVersion::V222, EncryptionGen::Gen5, out)
            .unwrap();
        let before = vec!["server.door=before".into(), "server.weather=sunny".into()];
        apply(&mut task, &before);
        let original = std::fs::read(&path).unwrap();
        assert_eq!(original, b"server.door=before\nserver.weather=sunny\n");
        assert_eq!(drain(&mut rx).len(), 2);

        let wanted: Vec<String> = if clearing {
            Vec::new()
        } else {
            vec!["server.door=after".into(), "server.weather=sunny".into()]
        };
        let tmp = path.with_extension("txt.new");
        std::fs::create_dir(&tmp).unwrap();
        apply(&mut task, &wanted);
        assert_eq!(std::fs::read(&path).unwrap(), original);
        let live: Vec<_> = task
            .server_flags
            .iter()
            .map(|(n, v)| flag_text(n, v))
            .collect();
        assert_eq!(live, wanted);
        let first = drain(&mut rx);
        if clearing {
            assert_eq!(
                first,
                vec![
                    (PLO_FLAGDEL, b"server.door".to_vec()),
                    (PLO_FLAGDEL, b"server.weather".to_vec()),
                ]
            );
        } else {
            assert_eq!(first, vec![(PLO_FLAGSET, b"server.door=after".to_vec())]);
        }

        // This is an explicit retry of the whole RC request, not a timer.
        std::fs::remove_dir(&tmp).unwrap();
        apply(&mut task, &wanted);
        assert!(
            drain(&mut rx).is_empty(),
            "unchanged live flags are not rebroadcast"
        );
        let expected = if clearing {
            ""
        } else {
            "server.door=after\nserver.weather=sunny\n"
        };
        assert_eq!(std::fs::read_to_string(&path).unwrap(), expected);
        let mut reloaded = make();
        assert_eq!(reloaded.server_flags, task.server_flags);
        let (out, mut replay) = outbox();
        let id = reloaded
            .join("bob", ClientVersion::V222, EncryptionGen::Gen5, out)
            .unwrap();
        reloaded.send_server_flags(id);
        let replayed: Vec<_> = drain(&mut replay)
            .into_iter()
            .map(|(id, p)| {
                assert_eq!(id, PLO_FLAGSET);
                crate::wire::text(&p)
            })
            .collect();
        assert_eq!(replayed, wanted);
        assert_eq!(task.players.len(), 1);
        assert!(!tmp.exists());
    }

    #[test]
    fn an_explicit_rc_flag_retry_saves_unchanged_live_values() {
        flags_retry_after_file_error(false);
    }

    #[test]
    fn an_explicit_empty_rc_flag_retry_does_not_resurrect_old_flags() {
        flags_retry_after_file_error(true);
    }

    #[test]
    fn server_flags_create_their_parent_and_survive_world_reload() {
        struct Owned(std::path::PathBuf);
        impl Drop for Owned {
            fn drop(&mut self) {
                let _ = std::fs::remove_dir_all(&self.0);
            }
        }
        let root = std::env::temp_dir().join(format!(
            "seihai-server-flags-new-world-{}",
            std::process::id()
        ));
        std::fs::create_dir(&root).unwrap();
        let owned = Owned(root);
        let path = owned.0.join("config/serverflags.txt");
        assert!(!path.parent().unwrap().exists());

        let make = || {
            let world = World::new(5, blank());
            world.set_server_flags_file(path.clone());
            let mut slot = world.task.lock().unwrap();
            slot.take().unwrap()
        };
        let mut task = make();
        assert!(task.server_flags.is_empty());
        let (out, mut rx) = outbox();
        let id = task
            .join("alice", ClientVersion::V222, EncryptionGen::Gen5, out)
            .unwrap();
        let set = |task: &mut WorldTask, name: &[u8], value: &[u8]| {
            task.apply_npc(Message::ServerFlag {
                name: name.to_vec(),
                set: true,
                value: value.to_vec(),
            });
        };
        let messages = |rx: &mut mpsc::UnboundedReceiver<Vec<Vec<u8>>>| {
            let mut messages = Vec::new();
            while let Ok(batch) = rx.try_recv() {
                for frame in batch {
                    messages.extend(
                        seihai_core::protocol::split_messages(&frame)
                            .into_iter()
                            .map(|m| (m.id, m.payload)),
                    );
                }
            }
            messages
        };
        set(&mut task, b"server.door", b"open");
        assert_eq!(
            task.server_flags.get("server.door").map(String::as_str),
            Some("open")
        );
        assert_eq!(
            messages(&mut rx),
            vec![(PLO_FLAGSET, b"server.door=open".to_vec())]
        );
        assert_eq!(
            std::fs::read_to_string(&path).unwrap(),
            "server.door=open\n"
        );

        // Existing-directory replacements retain every other stored flag.
        set(&mut task, b"server.weather", b"sunny");
        set(&mut task, b"server.door", b"closed");
        assert_eq!(
            std::fs::read_to_string(&path).unwrap(),
            "server.door=closed\nserver.weather=sunny\n"
        );
        task.apply_npc(Message::ServerFlag {
            name: b"server.weather".to_vec(),
            set: false,
            value: Vec::new(),
        });
        assert_eq!(
            std::fs::read_to_string(&path).unwrap(),
            "server.door=closed\n"
        );
        let mut reloaded = make();
        assert_eq!(reloaded.server_flags, task.server_flags);
        let (out, mut replay) = outbox();
        let fresh_id = reloaded
            .join("bob", ClientVersion::V222, EncryptionGen::Gen5, out)
            .unwrap();
        reloaded.send_server_flags(fresh_id);
        assert_eq!(
            messages(&mut replay),
            vec![(PLO_FLAGSET, b"server.door=closed".to_vec())]
        );

        // An empty final list is still persisted and reloads empty.
        task.apply_npc(Message::ServerFlag {
            name: b"server.door".to_vec(),
            set: false,
            value: Vec::new(),
        });
        assert!(std::fs::read(&path).unwrap().is_empty());
        assert!(make().server_flags.is_empty());
        assert_eq!(task.players.get(&id).unwrap().account, "alice");
        assert!(!path.with_extension("txt.new").exists());
    }

    #[test]
    fn a_serverside_trigger_that_reaches_no_script_says_why() {
        let task = World::new(5, blank()).task.lock().unwrap().take().unwrap();
        let trigger = |w: &str| {
            let mut raw = vec![0x20u8; 5];
            raw.extend_from_slice(format!("serverside,{w},go").as_bytes());
            raw
        };
        // No NPC-server: every serverside trigger is lost.
        let why = task.serverside_trigger_lost(&trigger("Probe")).unwrap();
        assert!(why.contains("NPC-server"), "{why}");
        // Not a serverside trigger at all.
        let mut plain = vec![0x20u8; 5];
        plain.extend_from_slice(b"open,door");
        assert_eq!(task.serverside_trigger_lost(&plain), None);
        let w =
            crate::weapons::Weapon::new("Probe", "", "//#CLIENTSIDE\nfunction onCreated() {}\n");
        assert!(!crate::weapons::has_serverside(&w.source));
    }

    #[test]
    fn nc_delete_retains_live_assets_after_file_error_and_retries_the_original_path() {
        use crate::nc::{StoreAnswer, StoreOp};
        let dir =
            std::env::temp_dir().join(format!("seihai-nc-delete-failure-{}", std::process::id()));
        std::fs::create_dir_all(dir.join("scripts")).unwrap();
        std::fs::create_dir_all(dir.join("weapons")).unwrap();
        let class_path = dir.join("scripts/Fixture.TXT");
        let weapon_path = dir.join("weapons/noncanonical.TXT");
        let class_source = "if (created) { this.on = 1; }";
        let weapon_source =
            "GRAWP001\nREALNAME Bell\nIMAGE bell.png\nSCRIPT\nsay2 ding;\nSCRIPTEND\n";
        std::fs::write(&class_path, class_source).unwrap();
        std::fs::write(&weapon_path, weapon_source).unwrap();
        let mut task = World::new(5, blank()).task.lock().unwrap().take().unwrap();
        task.classes = crate::classes::Classes::load(&dir.join("scripts"));
        task.weapons = crate::weapons::Weapons::load(&dir.join("weapons"));
        for path in [&class_path, &weapon_path] {
            std::fs::rename(path, path.with_extension("saved")).unwrap();
            std::fs::create_dir(path).unwrap();
        }
        assert_eq!(
            task.nc_store(StoreOp::ClassDelete("FIXTURE".into())),
            StoreAnswer::Done(false)
        );
        assert_eq!(
            task.nc_store(StoreOp::WeaponDelete("bell".into())),
            StoreAnswer::Done(false)
        );
        assert_eq!(
            task.nc_store(StoreOp::ClassGet("fixture".into())),
            StoreAnswer::Class(Some(class_source.into()))
        );
        assert_eq!(
            task.nc_store(StoreOp::ClassNames),
            StoreAnswer::Names(vec!["Fixture".into()])
        );
        assert!(
            matches!(task.nc_store(StoreOp::WeaponGet("Bell".into())), StoreAnswer::Weapon(Some((image, source))) if image == "bell.png" && source.contains("say2 ding;"))
        );
        assert_eq!(
            task.nc_store(StoreOp::WeaponNames),
            StoreAnswer::Names(vec!["Bell".into()])
        );
        for path in [&class_path, &weapon_path] {
            std::fs::remove_dir(path).unwrap();
            std::fs::rename(path.with_extension("saved"), path).unwrap();
        }
        assert!(crate::classes::Classes::load(&dir.join("scripts"))
            .get("fixture")
            .is_some());
        assert!(crate::weapons::Weapons::load(&dir.join("weapons"))
            .get("bell")
            .is_some());
        assert_eq!(
            task.nc_store(StoreOp::ClassDelete("fixture".into())),
            StoreAnswer::Done(true)
        );
        assert_eq!(
            task.nc_store(StoreOp::WeaponDelete("BELL".into())),
            StoreAnswer::Done(true)
        );
        assert!(!class_path.exists());
        assert!(!weapon_path.exists());
        assert!(crate::classes::Classes::load(&dir.join("scripts"))
            .get("fixture")
            .is_none());
        assert!(crate::weapons::Weapons::load(&dir.join("weapons"))
            .get("bell")
            .is_none());

        // An externally removed file still converges to a successful delete.
        task.classes.set("gone", class_source).unwrap();
        task.weapons
            .set(crate::weapons::Weapon::new("gone", "bell.png", ""))
            .unwrap();
        std::fs::remove_file(dir.join("scripts/gone.txt")).unwrap();
        std::fs::remove_file(dir.join("weapons").join(crate::weapons::file_name("gone"))).unwrap();
        assert_eq!(
            task.nc_store(StoreOp::ClassDelete("gone".into())),
            StoreAnswer::Done(true)
        );
        assert_eq!(
            task.nc_store(StoreOp::WeaponDelete("gone".into())),
            StoreAnswer::Done(true)
        );
        assert_eq!(
            task.nc_store(StoreOp::ClassNames),
            StoreAnswer::Names(vec![])
        );
        assert_eq!(
            task.nc_store(StoreOp::WeaponNames),
            StoreAnswer::Names(vec![])
        );
        std::fs::remove_dir_all(dir).unwrap();
    }

    #[test]
    fn script_attributes_reach_mirror_and_survive_npcserver_reload() {
        use seihai_core::protocol::npcprops::{NPCPROP_GATTRIB1, NPCPROP_GATTRIB10};
        use seihai_core::scripting::engine::Era;
        use seihai_npcserver::{link, scripts::Scripts};

        let dir =
            std::env::temp_dir().join(format!("seihai-attribute-link-{}", std::process::id()));
        std::fs::create_dir_all(dir.join("npcs")).unwrap();
        let path = dir.join("npcs/bell.txt");
        let original = "GRNPC001\nNAME bell\nTYPE OBJECT\nSTARTLEVEL a.nw\nSTARTX 5\nSTARTY 6\nIMAGE bell.png\nNPCSCRIPT\nif (playerenters) { setcharprop #P1,red=blue; setcharprop #P30,; }\nNPCSCRIPTEND\n";
        std::fs::write(&path, original).unwrap();
        let mut scripts = Scripts::with_world(Era::V217, &dir);
        scripts.open_database().unwrap();
        let mut task = World::new(5, blank()).task.lock().unwrap().take().unwrap();
        for m in scripts.start().messages {
            task.apply_npc(m);
        }
        let server = task.server_npcs.get(&1).unwrap().clone();
        let before = task.npcs[&server.level][0].props.clone();
        let p = seihai_npcserver::world::Player {
            level: b"a.nw".to_vec(),
            ..Default::default()
        };
        let produced = scripts.on_player(1, &p, "playerenters");
        assert!(produced.notes.is_empty(), "{:?}", produced.notes);
        let frame = link::encode_frame(&produced.messages).unwrap();
        for m in link::read_frame(&mut &frame[..]).unwrap() {
            task.apply_npc(m);
        }
        let changed = &task.npcs[&server.level][0].props;
        assert_eq!(
            changed[&NPCPROP_GATTRIB1],
            [vec![gchar(8)], b"red=blue".to_vec()].concat()
        );
        assert_eq!(changed[&(NPCPROP_GATTRIB10 + 20)], vec![gchar(0)]);
        for (id, value) in before {
            assert_eq!(changed[&id], value);
        }
        assert_eq!(std::fs::read_to_string(&path).unwrap(), original);

        let mut fresh = Scripts::with_world(Era::V217, &dir);
        fresh.open_database().unwrap();
        let mut mirror = World::new(5, blank()).task.lock().unwrap().take().unwrap();
        let replay = link::encode_frame(&fresh.start().messages).unwrap();
        for m in link::read_frame(&mut &replay[..]).unwrap() {
            mirror.apply_npc(m);
        }
        let new = &mirror.npcs[&server.level][0].props;
        assert_eq!(new[&NPCPROP_GATTRIB1], changed[&NPCPROP_GATTRIB1]);
        assert_eq!(
            new[&(NPCPROP_GATTRIB10 + 20)],
            changed[&(NPCPROP_GATTRIB10 + 20)]
        );
        std::fs::remove_dir_all(dir).unwrap();
    }

    #[test]
    fn nc_save_failure_retains_assets_and_allows_identical_retry() {
        use crate::nc::{StoreAnswer, StoreOp};
        struct Fixture(PathBuf);
        impl Drop for Fixture {
            fn drop(&mut self) {
                let _ = std::fs::remove_dir_all(&self.0);
            }
        }
        let root =
            std::env::temp_dir().join(format!("seihai-nc-save-failure-{}", std::process::id()));
        std::fs::create_dir(&root).unwrap();
        let fixture = Fixture(root);
        std::fs::create_dir(fixture.0.join("scripts")).unwrap();
        std::fs::create_dir(fixture.0.join("weapons")).unwrap();
        let class_path = fixture.0.join("scripts/Fixture.TXT");
        let weapon_path = fixture.0.join("weapons/noncanonical.TXT");
        let old_class = "if (created) { this.on = 1; }";
        let new_class = "if (created) { this.on = 2; }";
        let old_weapon = "GRAWP001\nREALNAME Bell\nIMAGE bell.png\nSCRIPT\nsay2 old;\nSCRIPTEND\n";
        std::fs::write(&class_path, old_class).unwrap();
        std::fs::write(&weapon_path, old_weapon).unwrap();
        let other_class = fixture.0.join("scripts/Other.txt");
        let other_weapon = fixture.0.join("weapons/other.txt");
        std::fs::write(&other_class, "// retained class").unwrap();
        let retained_weapon =
            "GRAWP001\nREALNAME Other\nIMAGE other.png\nSCRIPT\nsay2 retained;\nSCRIPTEND\n";
        std::fs::write(&other_weapon, retained_weapon).unwrap();
        let mut task = World::new(5, blank()).task.lock().unwrap().take().unwrap();
        task.classes = crate::classes::Classes::load(&fixture.0.join("scripts"));
        task.weapons = crate::weapons::Weapons::load(&fixture.0.join("weapons"));
        let class_request = || StoreOp::ClassSet("FIXTURE".into(), new_class.into());
        let weapon_request = || StoreOp::WeaponSet {
            name: "Bell".into(),
            image: "new.png".into(),
            script: "say2 new;".into(),
        };
        let class_names = task.nc_store(StoreOp::ClassNames);
        let weapon_names = task.nc_store(StoreOp::WeaponNames);
        let old_weapon_answer = task.nc_store(StoreOp::WeaponGet("Bell".into()));
        assert!(
            matches!(&old_weapon_answer, StoreAnswer::Weapon(Some((image, source)))
            if image == "bell.png" && source.contains("say2 old;"))
        );
        for path in [&class_path, &weapon_path] {
            std::fs::rename(path, path.with_extension("saved")).unwrap();
            std::fs::create_dir(path).unwrap();
        }
        assert_eq!(task.nc_store(class_request()), StoreAnswer::Done(false));
        assert_eq!(task.nc_store(weapon_request()), StoreAnswer::Done(false));
        assert_eq!(
            task.nc_store(StoreOp::ClassGet("fixture".into())),
            StoreAnswer::Class(Some(old_class.into()))
        );
        assert_eq!(
            task.nc_store(StoreOp::WeaponGet("bell".into())),
            old_weapon_answer
        );
        assert_eq!(task.nc_store(StoreOp::ClassNames), class_names);
        assert_eq!(task.nc_store(StoreOp::WeaponNames), weapon_names);
        assert_eq!(
            std::fs::read(class_path.with_extension("saved")).unwrap(),
            old_class.as_bytes()
        );
        assert_eq!(
            std::fs::read(weapon_path.with_extension("saved")).unwrap(),
            old_weapon.as_bytes()
        );
        assert_eq!(std::fs::read(&other_class).unwrap(), b"// retained class");
        assert_eq!(
            std::fs::read(&other_weapon).unwrap(),
            retained_weapon.as_bytes()
        );
        for path in [&class_path, &weapon_path] {
            std::fs::remove_dir(path).unwrap();
            std::fs::rename(path.with_extension("saved"), path).unwrap();
        }
        assert_eq!(task.nc_store(class_request()), StoreAnswer::Done(true));
        assert_eq!(task.nc_store(weapon_request()), StoreAnswer::Done(true));
        assert_eq!(
            task.nc_store(StoreOp::ClassGet("fixture".into())),
            StoreAnswer::Class(Some(new_class.into()))
        );
        assert!(matches!(task.nc_store(StoreOp::WeaponGet("Bell".into())),
            StoreAnswer::Weapon(Some((image, source))) if image == "new.png" && source == "say2 new;"));
        assert_eq!(std::fs::read(&class_path).unwrap(), new_class.as_bytes());
        let expected = crate::weapons::Weapon::new("Bell", "new.png", "say2 new;").to_text();
        assert_eq!(std::fs::read(&weapon_path).unwrap(), expected.as_bytes());
        let fresh_classes = crate::classes::Classes::load(&fixture.0.join("scripts"));
        let fresh_weapons = crate::weapons::Weapons::load(&fixture.0.join("weapons"));
        assert_eq!(fresh_classes.get("fixture").unwrap().source, new_class);
        let fresh_weapon = fresh_weapons.get("bell").unwrap();
        assert_eq!(fresh_weapon.image, "new.png");
        assert_eq!(fresh_weapon.source, "say2 new;\n");
        assert!(fresh_classes.get("other").is_some());
        assert!(fresh_weapons.get("other").is_some());
        assert_eq!(std::fs::read(&other_class).unwrap(), b"// retained class");
        assert_eq!(
            std::fs::read(&other_weapon).unwrap(),
            retained_weapon.as_bytes()
        );
        let mut names: Vec<_> = std::fs::read_dir(fixture.0.join("scripts"))
            .unwrap()
            .map(|e| e.unwrap().file_name())
            .collect();
        names.sort();
        assert_eq!(names, ["Fixture.TXT", "Other.txt"]);
    }

    #[test]
    fn failed_level_reload_retains_the_cache_then_recovers_at_the_same_timestamp() {
        struct Fixture(PathBuf);
        impl Drop for Fixture {
            fn drop(&mut self) {
                let _ = std::fs::remove_dir_all(&self.0);
            }
        }
        let root = std::env::temp_dir().join(format!(
            "seihai-level-reload-recovery-{}",
            std::process::id()
        ));
        std::fs::create_dir(&root).unwrap();
        let fixture = Fixture(root);
        let path = fixture.0.join("Start.nw");
        std::fs::write(
            &path,
            "GLEVNW01\nBOARD 0 0 2 0 ABAB\nLINK other.nw 0 0 1 1 30 30\n",
        )
        .unwrap();
        std::fs::write(fixture.0.join("other.nw"), "GLEVNW01\n").unwrap();
        let mut task = World::new(5, blank()).task.lock().unwrap().take().unwrap();
        task.levels.dir = fixture.0.clone();
        let old = task.find_level("start.nw").unwrap();
        let unrelated = task.find_level("other.nw").unwrap();
        assert_eq!(&old.board[..2], &[1, 1]);
        assert_eq!(old.links.len(), 1);
        assert!(task.players.is_empty());

        std::fs::remove_file(&path).unwrap();
        task.check_levels();
        assert!(Arc::ptr_eq(&old, &task.find_level("START.NW").unwrap()));
        assert_eq!(&task.find_level("start.nw").unwrap().board[..2], &[1, 1]);

        let changed_time =
            std::time::UNIX_EPOCH + std::time::Duration::from_secs(old.mod_time + 10);
        std::fs::write(&path, "not a level").unwrap();
        std::fs::File::options()
            .write(true)
            .open(&path)
            .unwrap()
            .set_modified(changed_time)
            .unwrap();
        assert_eq!(
            Level::load(&fixture.0, "start.nw").unwrap_err().kind(),
            std::io::ErrorKind::InvalidData
        );
        task.check_levels();
        let retained = task.find_level("start.nw").unwrap();
        assert!(Arc::ptr_eq(&old, &retained));
        assert_eq!(retained.board, old.board);
        assert_eq!(retained.links.len(), 1);
        assert!(Arc::ptr_eq(
            &unrelated,
            &task.find_level("other.nw").unwrap()
        ));

        // Recovery must not require another timestamp change after the failure.
        std::fs::write(&path, "GLEVNW01\nBOARD 0 0 2 0 ACAC\n").unwrap();
        std::fs::File::options()
            .write(true)
            .open(&path)
            .unwrap()
            .set_modified(changed_time)
            .unwrap();
        let disk = Level::load(&fixture.0, "start.nw").unwrap();
        assert_eq!(disk.mod_time, old.mod_time + 10);
        assert_eq!(&disk.board[..2], &[2, 2]);
        task.check_levels();
        let recovered = task.find_level("start.nw").unwrap();
        assert!(!Arc::ptr_eq(&old, &recovered));
        assert_eq!(&recovered.board[..2], &[2, 2]);
        assert!(recovered.links.is_empty());
        assert_eq!(recovered.mod_time, disk.mod_time);
        assert!(Arc::ptr_eq(
            &unrelated,
            &task.find_level("other.nw").unwrap()
        ));
        task.check_levels();
        assert!(Arc::ptr_eq(
            &recovered,
            &task.find_level("start.nw").unwrap()
        ));
    }

    fn outbox() -> (Outbox, mpsc::UnboundedReceiver<Vec<Vec<u8>>>) {
        mpsc::unbounded_channel()
    }

    fn blank() -> LevelSource {
        LevelSource {
            dir: PathBuf::from("no-such-world/levels"),
            blank_tile: 0x1FF,
            blank_mod_time: 5,
        }
    }

    fn who(account: &str, level: &str) -> Joining {
        Joining {
            account: account.into(),
            name: account.into(),
            level: level.into(),
            version: ClientVersion::V222,
            gen: EncryptionGen::Gen5,
            props: Vec::new(),
            chests: Vec::new(),
            flags: Vec::new(),
            kills: 0,
            deaths: 0,
            staff: false,
            weapons: Vec::new(),
            colors_tail: None,
            machines: Vec::new(),
            ip: None,
        }
    }

    fn joining(account: &str, level: &str, v: ClientVersion) -> Joining {
        let a = crate::accounts::Account::new(account, level, 30.0, 30.0);
        Joining {
            version: v,
            gen: v.encryption(),
            props: crate::burst::own_props(
                ClientVersion::V222,
                &crate::burst::Player {
                    id: 0,
                    account: &a,
                    leader: false,
                },
            ),
            ..who(account, level)
        }
    }

    /// What a client of build `v` makes of everything in its outbox.
    fn seen(v: ClientVersion, rx: &mut mpsc::UnboundedReceiver<Vec<Vec<u8>>>) -> SessionState {
        let mut st = SessionState::for_version(v);
        while let Ok(m) = rx.try_recv() {
            m.iter().for_each(|f| st.apply_body(f));
        }
        assert!(st.ignored.is_empty(), "{v:?}");
        st
    }

    /// A 2.x session holds prop 3 at 2,097,151; leaving must not write
    /// that over a bigger count (lab 2026-11-19, #163).
    #[test]
    fn leaving_keeps_gralats_past_the_prop_3_cap() {
        let mut was = crate::accounts::Account::new("cora", "start.nw", 30.0, 30.0);
        was.rupees = 3_000_000;
        let mut p = Props::default();
        p.apply(
            &crate::burst::own_props(
                ClientVersion::V222,
                &crate::burst::Player {
                    id: 1,
                    account: &was,
                    leader: false,
                },
            ),
            ClientVersion::V222,
        );
        let mut a = was.clone();
        Leaving {
            props: p.values().clone(),
            ..Default::default()
        }
        .apply_to(&mut a);
        assert_eq!(a.rupees, 3_000_000);
        // Below the cap, the session's count is saved as before.
        was.rupees = 100;
        let mut b = was.clone();
        b.rupees = 50;
        let mut q = Props::default();
        q.apply(
            &crate::burst::own_props(
                ClientVersion::V222,
                &crate::burst::Player {
                    id: 1,
                    account: &was,
                    leader: false,
                },
            ),
            ClientVersion::V222,
        );
        Leaving {
            props: q.values().clone(),
            ..Default::default()
        }
        .apply_to(&mut b);
        assert_eq!(b.rupees, 100);
    }

    /// A NewWorld beta's own pullover, pants and border last past the
    /// session: the account keeps all 8 COLORS on leave, the next join
    /// puts them back in the world, and a classic five-colour update
    /// keeps them.
    #[test]
    fn a_betas_eight_colours_persist() {
        let mut was = crate::accounts::Account::new("nwbone", "start.nw", 30.0, 30.0);
        was.colors_nw = Some([7, 3, 18]);
        let joined = crate::burst::own_props(
            ClientVersion::V222,
            &crate::burst::Player {
                id: 1,
                account: &was,
                leader: false,
            },
        );
        let tail: Vec<u8> = [7, 3, 18].map(gchar).to_vec();
        let mut p = Props::default();
        p.apply_colors(&joined, ClientVersion::V222, Some(&tail));
        assert_eq!(p.values()[&COLORS_PROP].len(), 8);
        // The beta changes its pants in the session.
        let five = [2, 0, 10, 4, 18].map(gchar);
        let mut raw = vec![gchar(COLORS_PROP)];
        raw.extend(five);
        p.apply_colors(
            &raw,
            ClientVersion::NewWorldB1,
            Some(&[7, 5, 18].map(gchar)),
        );
        let mut a = crate::accounts::Account::new("nwbone", "start.nw", 30.0, 30.0);
        Leaving {
            props: p.values().clone(),
            ..Default::default()
        }
        .apply_to(&mut a);
        assert_eq!(
            (a.colors, a.colors_nw),
            ([2, 0, 10, 4, 18], Some([7, 5, 18]))
        );
        // A 2.05 on the same account sets five colours: the three stay
        // (lab, 2026-11-20, run 20d: they were wiped before).
        let mut raw = vec![gchar(COLORS_PROP)];
        raw.extend([1, 1, 1, 1, 1].map(gchar));
        p.apply(&raw, ClientVersion::V205);
        Leaving {
            props: p.values().clone(),
            ..Default::default()
        }
        .apply_to(&mut a);
        assert_eq!((a.colors, a.colors_nw), ([1, 1, 1, 1, 1], Some([7, 5, 18])));
    }

    #[test]
    fn leaving_goes_into_the_account() {
        let mut was = crate::accounts::Account::new("cora", "start.nw", 30.0, 30.0);
        was.rupees = 7;
        let mut p = Props::default();
        p.apply(
            &crate::burst::own_props(
                ClientVersion::V222,
                &crate::burst::Player {
                    id: 1,
                    account: &was,
                    leader: false,
                },
            ),
            ClientVersion::V222,
        );
        let mut changed = others::give_item(&mut p, 2);
        changed.extend(others::give_item(&mut p, 11));
        assert_eq!(changed.len(), 3);
        p.moved(12.5, 40.0);
        let l = Leaving {
            account: "cora".into(),
            level: "house.nw".into(),
            x: p.x(),
            y: p.y(),
            props: p.values().clone(),
            chests: vec![("house.nw".into(), 1, 2)],
            flags: vec!["quest=2".into()],
            kills: 3,
            deaths: 2,
            weapons: vec!["Lantern".into()],
        };
        let mut a = was.clone();
        l.apply_to(&mut a);
        assert_eq!((a.level.as_str(), a.x, a.y), ("house.nw", 12.5, 40.0));
        assert_eq!(a.rupees, 37);
        assert_eq!((a.kills, a.deaths), (3, 2));
        assert_eq!(
            (a.max_hp, a.hp),
            (was.max_hp + 1, f32::from(was.max_hp + 1))
        );
        assert_eq!(
            (a.arrows, a.bombs, a.glove),
            (was.arrows, was.bombs, was.glove)
        );
        assert_eq!(a.chests, l.chests);
        assert_eq!(a.flags, l.flags);
        assert_eq!(a.password, was.password);
        assert_eq!(split_flag("a=b=c"), ("a".into(), "b=c".into()));
        assert_eq!(split_flag("door"), ("door".into(), String::new()));
    }

    #[tokio::test]
    async fn players_in_a_level_see_each_other_come_move_and_go() {
        let w = World::new(8, blank());
        w.start();
        let (a, mut ra) = outbox();
        let (b, mut rb) = outbox();
        let (c, mut rc) = outbox();
        let alice = w
            .join(joining("alice", "one.nw", ClientVersion::V205), a)
            .await
            .unwrap()
            .unwrap()
            .id;
        let bob = w
            .join(joining("bob", "ONE.nw", ClientVersion::V231), b)
            .await
            .unwrap()
            .unwrap()
            .id;
        // In another level: sees nobody, and nobody sees them.
        let carol = w
            .join(joining("carol", "two.nw", ClientVersion::V222), c)
            .await
            .unwrap()
            .unwrap()
            .id;
        let st = seen(ClientVersion::V205, &mut ra);
        assert_eq!(st.others.len(), 1);
        assert_eq!(st.others[0].id, bob);
        assert_eq!(st.others[0].nick.as_deref(), Some("bob"));
        let st = seen(ClientVersion::V231, &mut rb);
        assert_eq!(st.others.iter().map(|o| o.id).collect::<Vec<_>>(), [alice]);
        assert!(seen(ClientVersion::V222, &mut rc).others.is_empty());

        // Bob (2.31) walks with X2/Y2; Alice (2.05) sees it.
        let mut raw = vec![crate::wire::gchar(78)];
        crate::wire::gshort(seihai_core::protocol::encode_pos_precise(12.5), &mut raw);
        w.props(bob, &raw, None);
        w.left(carol);
        // Bob logs out: Alice sees him go.
        w.left(bob);
        let (d, _rd) = outbox();
        // A round trip, so the events above are handled.
        w.join(who("dave", "x.nw"), d).await.unwrap().unwrap();
        let mut st = SessionState::for_version(ClientVersion::V205);
        let mut moved = false;
        while let Ok(m) = ra.try_recv() {
            m.iter().for_each(|f| st.apply_body(f));
            if st.others.first().is_some_and(|o| o.x == 12.5) {
                moved = true;
            }
        }
        assert!(moved);
        assert!(st.others.is_empty(), "bob left");
        assert!(rb.try_recv().is_err(), "carol was in another level");
        let _ = carol;
    }

    /// Many moves in one tick reach each receiver as one body, with only the
    /// latest position of each mover.
    #[tokio::test(start_paused = true)]
    async fn moves_in_a_tick_go_out_as_one_body() {
        let w = World::new(8, blank());
        w.start();
        let mut ids = Vec::new();
        let mut rxs = Vec::new();
        for name in ["amy", "ben", "cat"] {
            let (o, r) = outbox();
            let id = w
                .join(joining(name, "one.nw", ClientVersion::V231), o)
                .await
                .unwrap()
                .unwrap()
                .id;
            ids.push(id);
            rxs.push(r);
        }
        // Let the joins go out, then drop what they sent. Half a tick
        // off, so the moves below are all in before the next tick is due.
        tokio::time::sleep(TICK * 2 + TICK / 2).await;
        for r in &mut rxs {
            while r.try_recv().is_ok() {}
        }
        let walk = |x: f32| {
            let mut raw = vec![crate::wire::gchar(78)];
            crate::wire::gshort(seihai_core::protocol::encode_pos_precise(x), &mut raw);
            raw
        };
        // Ben and Cat each walk five steps within one tick.
        for step in 1..=5 {
            w.props(ids[1], &walk(10.0 + step as f32), None);
            w.props(ids[2], &walk(20.0 + step as f32), None);
        }
        tokio::time::sleep(TICK * 2).await;
        // Amy gets one body: one message per mover, at the last step.
        let item = rxs[0].try_recv().expect("a batch");
        assert!(rxs[0].try_recv().is_err(), "one body per tick");
        assert_eq!(item.len(), 1, "one frame");
        let body = &item[0];
        assert_eq!(body.iter().filter(|&&b| b == b'\n').count(), 2);
        let mut st = SessionState::for_version(ClientVersion::V231);
        st.apply_body(body);
        let x = |id| st.others.iter().find(|o| o.id == id).map(|o| o.x);
        assert_eq!((x(ids[1]), x(ids[2])), (Some(15.0), Some(25.0)));
        // Ben hears only of Cat, not of himself.
        let body = rxs[1].try_recv().expect("a batch").concat();
        assert_eq!(body.iter().filter(|&&b| b == b'\n').count(), 1);
        // A quiet tick sends nothing.
        tokio::time::sleep(TICK * 2).await;
        assert!(rxs[0].try_recv().is_err());
    }

    #[tokio::test]
    async fn a_link_moves_the_player_and_the_level_goes_out() {
        let dir = std::env::temp_dir().join(format!("seihai-gserver-warp-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        std::fs::write(dir.join("one.nw"), "GLEVNW01\nLINK two.nw 0 0 1 1 30 30\n").unwrap();
        std::fs::write(dir.join("two.nw"), "GLEVNW01\nLINK one.nw 63 0 1 1 1 30\n").unwrap();
        let w = World::new(
            8,
            LevelSource {
                dir: dir.clone(),
                ..blank()
            },
        );
        w.start();
        let v = ClientVersion::V222;
        let (a, mut ra) = outbox();
        let (b, mut rb) = outbox();
        let (c, mut rc) = outbox();
        let amy = w
            .join(joining("amy", "one.nw", v), a)
            .await
            .unwrap()
            .unwrap()
            .id;
        let ben = w
            .join(joining("ben", "one.nw", v), b)
            .await
            .unwrap()
            .unwrap()
            .id;
        let cal = w
            .join(joining("cal", "two.nw", v), c)
            .await
            .unwrap()
            .unwrap()
            .id;
        let _ = (seen(v, &mut ra), seen(v, &mut rc));
        let mut sb = seen(v, &mut rb);
        assert_eq!(sb.others.iter().map(|o| o.id).collect::<Vec<_>>(), [amy]);

        // Amy walks into the link to two.nw; then asks for a missing level.
        w.warp(Warp {
            player: amy,
            level: "TWO.nw".into(),
            at: LocalPos::new(30.0, 30.0),
            mod_time: None,
        });
        w.warp(Warp {
            player: amy,
            level: "gone.nw".into(),
            at: LocalPos::new(1.0, 1.0),
            mod_time: None,
        });
        // A round trip so the warps are handled.
        let (d, _rd) = outbox();
        w.join(who("dave", "x.nw"), d).await.unwrap().unwrap();

        let st = seen(v, &mut ra);
        assert_eq!(st.current_level_name().as_deref(), Some("two.nw"));
        assert_eq!(st.links, ["one.nw 63 0 1 1 1 30"]);
        assert_eq!(st.others.iter().map(|o| o.id).collect::<Vec<_>>(), [cal]);
        assert_eq!((st.others[0].x, st.others[0].y), (30.0, 30.0));
        // Ben, left behind, saw Amy go; Cal saw her arrive at the link's
        // arrival.
        while let Ok(m) = rb.try_recv() {
            m.iter().for_each(|f| sb.apply_body(f));
        }
        assert!(sb.others.is_empty(), "amy left ben's level");
        let sc = seen(v, &mut rc);
        assert_eq!(sc.others.iter().map(|o| o.id).collect::<Vec<_>>(), [amy]);
        assert_eq!((sc.others[0].x, sc.others[0].y), (30.0, 30.0));
        let _ = ben;

        // Back to one.nw with its current mod time: no board this time.
        let one = Level::load(&dir, "one.nw").unwrap();
        w.warp(Warp {
            player: amy,
            level: "one.nw".into(),
            at: LocalPos::new(1.0, 30.0),
            mod_time: Some(one.mod_time),
        });
        let (e, _re) = outbox();
        w.join(who("eve", "x.nw"), e).await.unwrap().unwrap();
        let mut ids = Vec::new();
        while let Ok(m) = ra.try_recv() {
            ids.extend(
                seihai_core::protocol::split_messages(&m.concat())
                    .iter()
                    .map(|m| m.id),
            );
        }
        assert!(ids.contains(&6) && ids.contains(&156));
        assert!(!ids.contains(&101), "{ids:?}");
        let _ = std::fs::remove_dir_all(&dir);
    }

    /// Gmap warps keep level-local arrivals on the wire and lift them to
    /// gmap-global only for the anti-cheat walk: a non-zero cell must not
    /// put `cell*64 + local` into PLAYERWARP2's x/y bytes.
    #[tokio::test]
    async fn gmap_warps_keep_local_arrivals_on_the_wire() {
        let dir =
            std::env::temp_dir().join(format!("seihai-gserver-gmap-coord-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        std::fs::write(
            dir.join("world.gmap"),
            "GRMAP001\nWIDTH 2\nHEIGHT 1\nLEVELNAMES\n\
\"west.nw\",\"east.nw\",\nLEVELNAMESEND\n",
        )
        .unwrap();
        std::fs::write(
            dir.join("west.nw"),
            "GLEVNW01\nLINK east.nw 63 30 1 2 0.5 30\n",
        )
        .unwrap();
        std::fs::write(dir.join("east.nw"), "GLEVNW01\n").unwrap();
        std::fs::write(dir.join("house.nw"), "GLEVNW01\n").unwrap();
        let w = World::new(
            8,
            LevelSource {
                dir: dir.clone(),
                ..blank()
            },
        );
        w.start();
        let v = ClientVersion::V222;
        let (out, mut rx) = outbox();
        let id = w
            .join(joining("gia", "house.nw", v), out)
            .await
            .unwrap()
            .unwrap()
            .id;
        let _ = seen(v, &mut rx);

        // From a plain level onto the east cell (non-zero gmap offset).
        w.warp(Warp {
            player: id,
            level: "east.nw".into(),
            at: LocalPos::new(12.5, 40.0),
            mod_time: None,
        });
        let (ping, _pr) = outbox();
        w.join(who("rt1", "x.nw"), ping).await.unwrap().unwrap();
        let mut st = SessionState::for_version(v);
        while let Ok(frames) = rx.try_recv() {
            frames.iter().for_each(|f| st.apply_body(f));
        }
        let gm = st.gmap.as_ref().expect("on the gmap");
        assert_eq!((gm.name.as_str(), gm.cell), ("world.gmap", (1, 0)));
        assert_eq!(st.current_level_name().as_deref(), Some("east.nw"));
        assert_eq!((st.player_x, st.player_y), (Some(12.5), Some(40.0)));

        // Between adjacent gmap cells: still local arrival, new cell.
        w.warp(Warp {
            player: id,
            level: "west.nw".into(),
            at: LocalPos::new(62.0, 30.0),
            mod_time: None,
        });
        let (ping, _pr) = outbox();
        w.join(who("rt2", "x.nw"), ping).await.unwrap().unwrap();
        while let Ok(frames) = rx.try_recv() {
            frames.iter().for_each(|f| st.apply_body(f));
        }
        let gm = st.gmap.as_ref().expect("still on the gmap");
        assert_eq!((gm.name.as_str(), gm.cell), ("world.gmap", (0, 0)));
        assert_eq!(st.current_level_name().as_deref(), Some("west.nw"));
        assert_eq!((st.player_x, st.player_y), (Some(62.0), Some(30.0)));
        let _ = std::fs::remove_dir_all(&dir);
    }

    /// A gen-2 level answer is two frames (the raw-data header, then the
    /// board) and goes to the connection as one item, so nothing the
    /// connection sends itself can land between them (suite stress run,
    /// 1.32 and 1.39 lost a `WANTFILE` answer to the board slot).
    #[tokio::test]
    async fn a_gen2_level_answer_is_one_item() {
        let dir = std::env::temp_dir().join(format!("seihai-gserver-gen2-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        std::fs::write(dir.join("two.nw"), "GLEVNW01\n").unwrap();
        let w = World::new(
            8,
            LevelSource {
                dir: dir.clone(),
                ..blank()
            },
        );
        w.start();
        let v = ClientVersion::V139;
        let (a, mut ra) = outbox();
        let mut j = joining("old", "one.nw", v);
        j.gen = EncryptionGen::Gen2;
        let id = w.join(j, a).await.unwrap().unwrap().id;
        w.warp(Warp {
            player: id,
            level: "two.nw".into(),
            at: LocalPos::new(30.0, 30.0),
            mod_time: None,
        });
        let (b, _rb) = outbox();
        w.join(who("rt", "x.nw"), b).await.unwrap().unwrap();
        let item = ra.try_recv().expect("the level answer");
        assert!(item.len() >= 2, "header and board together");
        assert!(item[0].ends_with(b"\n"));
        let mut st = SessionState::for_version(v);
        item.iter().for_each(|f| st.apply_body(f));
        assert_eq!(st.current_level_name().as_deref(), Some("two.nw"));
        assert!(st.board.is_some());
        let _ = std::fs::remove_dir_all(&dir);
    }

    /// `join` for tests that only look at the id.
    async fn id(w: &World, account: &str, o: Outbox) -> Option<Result<u16, Refused>> {
        w.join(who(account, "start.nw"), o)
            .await
            .map(|r| r.map(|j| j.id))
    }

    #[tokio::test]
    async fn join_hands_out_the_level_from_the_folder() {
        let dir = std::env::temp_dir().join(format!("seihai-gserver-world-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        std::fs::write(dir.join("Lab.nw"), "GLEVNW01\nLINK b.nw 0 0 1 1 30 30\n").unwrap();
        let w = World::new(
            8,
            LevelSource {
                dir: dir.clone(),
                ..blank()
            },
        );
        w.start();
        let (a, _ra) = outbox();
        let j = w.join(who("alice", "lab.nw"), a).await.unwrap().unwrap();
        assert_eq!(j.level.name, "Lab.nw");
        assert_eq!(j.level.links.len(), 1);
        // Read once: the second player gets the same level.
        let (b, _rb) = outbox();
        let k = w.join(who("bob", "LAB.NW"), b).await.unwrap().unwrap();
        assert!(Arc::ptr_eq(&j.level, &k.level));
        // No file, or a name that may not name one: the stage 1 board.
        for name in ["gone.nw", "../Lab.nw"] {
            let (c, _rc) = outbox();
            let l = w.join(who(name, name), c).await.unwrap().unwrap().level;
            assert_eq!(l.name, name);
            assert!(l.board.iter().all(|&t| t == 0x1FF));
            assert_eq!(l.mod_time, 5);
            assert!(l.links.is_empty());
        }
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[tokio::test]
    async fn join_gives_ids_and_refuses_a_second_login() {
        let w = World::new(8, blank());
        w.start();
        let (a, _ra) = outbox();
        let (b, _rb) = outbox();
        let (c, _rc) = outbox();
        assert_eq!(id(&w, "Alice", a).await, Some(Ok(1)));
        assert_eq!(id(&w, "bob", b).await, Some(Ok(2)));
        // Account names are compared without case.
        assert_eq!(id(&w, "ALICE", c).await, Some(Err(Refused::InUse)));
        assert_eq!(w.online_accounts(), ["alice", "bob"]);
        assert_eq!(Refused::InUse.text(), "Account already in use.");
    }

    #[tokio::test]
    async fn leaving_frees_the_account_but_not_the_id_at_once() {
        let w = World::new(8, blank());
        w.start();
        let (a, _ra) = outbox();
        assert_eq!(id(&w, "alice", a).await, Some(Ok(1)));
        w.left(1);
        let (a2, _ra2) = outbox();
        // Events are handled in order, so the leave is in before this.
        assert_eq!(id(&w, "alice", a2).await, Some(Ok(2)));
        assert_eq!(w.online_accounts(), ["alice"]);
        w.left(2);
        // Leaving twice, or with an id nobody has, does nothing.
        w.left(2);
        w.left(77);
        let (b, _rb) = outbox();
        assert_eq!(id(&w, "bob", b).await, Some(Ok(3)));
        assert_eq!(w.online_accounts(), ["bob"]);
    }

    #[tokio::test]
    async fn full_world_refuses() {
        let w = World::new(2, blank());
        w.start();
        for (i, name) in ["a", "b"].into_iter().enumerate() {
            let (o, _r) = outbox();
            assert_eq!(id(&w, name, o).await, Some(Ok(i as u16 + 1)));
        }
        let (o, _r) = outbox();
        assert_eq!(id(&w, "c", o).await, Some(Err(Refused::Full)));
        w.left(1);
        let (o, _r) = outbox();
        assert_eq!(id(&w, "c", o).await, Some(Ok(3)));
    }

    #[test]
    fn ids_wrap_and_skip_taken_ones() {
        let w = World::new(usize::MAX, blank());
        let mut t = w.task.lock().unwrap().take().unwrap();
        t.last_id = ID_LIMIT - 3;
        let (o, _r) = outbox();
        assert_eq!(
            t.join("a", ClientVersion::V222, EncryptionGen::Gen5, o.clone()),
            Ok(ID_LIMIT - 2)
        );
        // Past the 14-bit limit the ids start again at 1, skipping 0 and
        // the NPC-server's id.
        assert_eq!(
            t.join("b", ClientVersion::V222, EncryptionGen::Gen5, o.clone()),
            Ok(1)
        );
        t.last_id = ID_LIMIT - 3;
        assert_eq!(
            t.join("c", ClientVersion::V222, EncryptionGen::Gen5, o.clone()),
            Ok(2)
        );
        // Every id taken: the world is full whatever max_players says.
        let mut full = World::new(usize::MAX, blank())
            .task
            .lock()
            .unwrap()
            .take()
            .unwrap();
        for id in 1..NPC_SERVER_ID {
            full.players.insert(
                id,
                Online {
                    account: format!("p{id}"),
                    version: ClientVersion::V222,
                    profile: ClientProfile::of(ClientVersion::V222),
                    gen: EncryptionGen::Gen5,
                    level: String::new(),
                    gmap: None,
                    three_d: false,
                    entered: HashSet::new(),
                    props: Props::default(),
                    opened: HashSet::new(),
                    flags: BTreeMap::new(),
                    kills: 0,
                    deaths: 0,
                    ap_at: None,
                    pk_until: None,
                    weapons: Vec::new(),
                    staff: false,
                    machines: Vec::new(),
                    walk: Walk::at(0.0, 0.0, Instant::now()),
                    score: Score::default(),
                    stale: None,
                    outbox: o.clone(),
                },
            );
        }
        assert_eq!(
            full.join("z", ClientVersion::V222, EncryptionGen::Gen5, o),
            Err(Refused::Full)
        );
    }

    #[tokio::test]
    async fn a_2d_player_leads_a_level_a_3d_player_is_in() {
        let w = World::new(8, blank());
        let mut t = w.task.lock().unwrap().take().unwrap();
        let join = |t: &mut WorldTask, name: &str| {
            let (o, r) = outbox();
            let (reply, mut answer) = oneshot::channel();
            t.handle(WorldIn::Joined {
                who: who(name, "start.nw"),
                outbox: o,
                reply,
            });
            let j = answer.try_recv().unwrap().unwrap();
            (j.id, j.leader, r)
        };
        let leads = |r: &mut mpsc::UnboundedReceiver<Vec<Vec<u8>>>| {
            let mut got = false;
            while let Ok(frames) = r.try_recv() {
                got |= frames.contains(&crate::wire::msg(PLO_ISLEADER, b""));
            }
            got
        };
        // Alice leads, then links 3D; Bob, in 2D, leads when he comes.
        let (alice, lead, _ra) = join(&mut t, "alice");
        assert!(lead);
        t.handle(WorldIn::ThreeD {
            player: alice,
            linked: true,
        });
        let (bob, lead, mut rb) = join(&mut t, "bob");
        assert!(lead);
        assert_eq!(t.leader_of("start.nw"), Some(bob));
        // A 3D player coming in leaves Bob leading.
        let (cy, lead, _rc) = join(&mut t, "cy");
        assert!(!lead);
        t.handle(WorldIn::ThreeD {
            player: cy,
            linked: true,
        });
        assert_eq!(t.leader_of("start.nw"), Some(bob));
        // Dee comes in 2D; Bob links 3D, and Dee leads.
        let (dee, lead, mut rd) = join(&mut t, "dee");
        assert!(!lead);
        leads(&mut rb);
        t.handle(WorldIn::ThreeD {
            player: bob,
            linked: true,
        });
        assert_eq!(t.leader_of("start.nw"), Some(dee));
        assert!(leads(&mut rd));
    }

    #[tokio::test]
    async fn a_join_nobody_waits_for_is_undone() {
        let w = World::new(8, blank());
        let mut t = w.task.lock().unwrap().take().unwrap();
        let (o, _r) = outbox();
        let (reply, answer) = oneshot::channel();
        drop(answer);
        t.handle(WorldIn::Joined {
            who: who("alice", "start.nw"),
            outbox: o,
            reply,
        });
        assert!(t.players.is_empty());
        assert!(t.by_account.is_empty());
        assert!(w.online_accounts().is_empty());
    }
}

/// The longest private message text taken, in bytes (GServer 1.3).
const MAX_PM: usize = 1024;
/// What a sender is told when a listed player's build reads no private
/// messages (GServer 1.3's wording, `docs/ORIGINAL-SERVERS.md`).
const OLD_BUILD_PM: &str =
    "The player cannot read the message because he/she has an older Graal version.";

/// `PLI_PRIVATEMESSAGE`: the ids and the text. `narrow` reads the count
/// and the ids as one `GCHAR` each.
/// A GSTRING: a length `GCHAR`, then that many bytes.
fn gstring(raw: &[u8]) -> Option<&[u8]> {
    let (n, rest) = raw.split_first()?;
    let n = usize::from(n.wrapping_sub(0x20));
    rest.get(..n)
}

/// `PLI_TRIGGERACTION` without the id: three bytes of npc id, two half-tile
/// `GCHAR`s, then text. `None` when there is no action text. The returned
/// name stops at the first comma; an empty name still means the body is
/// long enough to pass on.
fn trigger_parts(raw: &[u8]) -> Option<(u16, u16, Vec<u8>)> {
    let rest = raw.get(5..).filter(|r| !r.is_empty())?;
    let x = u16::from(raw[3].wrapping_sub(0x20));
    let y = u16::from(raw[4].wrapping_sub(0x20));
    let name = match rest.iter().position(|b| *b == b',') {
        Some(i) => rest[..i].to_vec(),
        None => rest.to_vec(),
    };
    Some((x, y, name))
}

fn parse_pm(raw: &[u8], narrow: bool) -> Option<(Vec<u16>, &[u8])> {
    let w = if narrow { 1 } else { 2 };
    let read = |b: &[u8]| -> Option<u16> {
        if narrow {
            b.first().map(|c| u16::from(c.wrapping_sub(0x20)))
        } else {
            seihai_core::protocol::read_gshort(b.get(..2)?)
        }
    };
    let n = usize::from(read(raw)?);
    let ids = raw.get(w..w + n * w)?;
    let to = ids.chunks(w).filter_map(read).collect();
    Some((to, &raw[w + n * w..]))
}

/// Player prop 32: alignment points (AP), 0 to 100.
const ALIGNMENT: u8 = 32;
/// Player prop 13, the colour indexes.
const COLORS_PROP: u8 = 13;

/// The counted props the items check guards: max hearts, hearts (in
/// halves), gralats, arrows, bombs.
const COUNTED: [u8; 5] = [1, 2, 3, 4, 5];

/// A counted prop's value from its 2.22 bytes (0 when unknown).
fn counted_value(id: u8, v: Option<&Vec<u8>>) -> u32 {
    match (id, v.map(Vec::as_slice)) {
        (3, Some(b)) => seihai_core::protocol::read_gint3(b).map_or(0, |r| r as u32),
        (_, Some([b, ..])) => u32::from(b.wrapping_sub(0x20)),
        _ => 0,
    }
}

fn counted_name(id: u8) -> &'static str {
    match id {
        1 => "max hearts",
        2 => "half hearts",
        3 => "gralats",
        4 => "arrows",
        _ => "bombs",
    }
}

/// The AP a kill costs the killer: 2, plus 2 for every full 20 AP they
/// have. GServer-v2 beta4 in the lab (2026-11-05) took 12 at 100, 10 at
/// 88, 8 from 62 to 78, 6 from 42 to 54, 4 from 21 to 37 and 2 from 3 to
/// 17, with the victim's AP left as it was.
/// A player's status (prop 18).
fn status_of(props: &Props) -> u8 {
    match props.values().get(&STATUS).map(Vec::as_slice) {
        Some([v, ..]) => v.wrapping_sub(0x20),
        _ => 0,
    }
}

/// A player's alignment (prop 32), 0 to 100.
fn ap_of(props: &Props) -> u8 {
    match props.values().get(&ALIGNMENT).map(Vec::as_slice) {
        Some([v, ..]) => v.wrapping_sub(0x20).min(100),
        _ => 0,
    }
}

/// `PLO_TOALL`.
const PLO_TOALL: u8 = 13;

/// Player prop 18, the status; bit 8 is dead.
const STATUS: u8 = 18;
const DEAD: u8 = 0x08;
/// Status bit 0x20: the player-killer flag of the servers before 1.3.
const PK_FLAG: u8 = 0x20;
const HEARTS: u8 = 2;
const SPRITE: u8 = 17;
/// The NPC the player carries (a three-byte id).
const CARRY: u8 = 24;
/// Before 1.3 the player-killer time; from 1.3 the alignment clock.
const PK_TIME: u8 = 25;

/// Hearts in half hearts, from a kept prop 2.
fn hearts_of(v: Option<&Vec<u8>>) -> u8 {
    v.and_then(|v| v.first())
        .map_or(0, |b| b.wrapping_sub(0x20))
}

/// Link text (Latin-1 bytes) as a string, one char per byte.
fn latin1_text(b: &[u8]) -> String {
    b.iter().map(|&c| c as char).collect()
}

/// `name=value`, or `name` alone for an empty value.
fn flag_text(name: &str, value: &str) -> String {
    if value.is_empty() {
        name.to_string()
    } else {
        format!("{name}={value}")
    }
}

/// A 2.22 prop stream with the player id (prop 14) set to `id`: the
/// login's props carry 0 there, since the world gives the id.
fn with_id(props: &[u8], id: u16) -> Vec<u8> {
    let mut out = Vec::with_capacity(props.len());
    for p in parse_player_props_with(props, false) {
        out.push(gchar(p.id));
        if p.id == 14 {
            crate::wire::gshort(id, &mut out);
        } else {
            out.extend_from_slice(&p.raw);
        }
    }
    out
}

/// How `p` reads a change to `level` (which is the gmap cell `at`, if on
/// a gmap): `PLO_BOARDMODIFY` (7) off a gmap in that level,
/// `PLO_BOARDMODIFY2` (186) on the same gmap in that cell or one next to
/// it, else not at all (`board.rs`).
fn board_form(p: &Online, level: &str, at: Option<&Place>) -> Option<crate::board::Form> {
    use crate::board::{Form, PLO_BOARDMODIFY, PLO_BOARDMODIFY2};
    match (&p.gmap, at) {
        (Some(mine), Some(at)) if mine.gmap == at.gmap => {
            let near = mine.cell.0.abs_diff(at.cell.0) <= 1 && mine.cell.1.abs_diff(at.cell.1) <= 1;
            (near && p.profile.reads(PLO_BOARDMODIFY2)).then_some(Form::Cell(at.cell.0, at.cell.1))
        }
        (None, _) if p.level == level => p.profile.reads(PLO_BOARDMODIFY).then_some(Form::Level),
        _ => None,
    }
}

/// NPC messages for a player in `level`. A gmap client keeps NPCs under
/// the gmap's name, so for one the messages go between a
/// `PLO_SETACTIVELEVEL` naming the gmap and one naming the level again (the
/// level is what the login burst made active). Real 2.22 neither draws nor
/// moves a gmap level's NPC sent under the level's own name (Wine lab,
/// 2026-11-05).
fn under_gmap(gmap: Option<&Place>, level: &str, msgs: Vec<Vec<u8>>) -> Vec<Vec<u8>> {
    let Some(g) = gmap else {
        return msgs;
    };
    let active = |name: &str| crate::wire::msg(PLO_SETACTIVELEVEL, &crate::wire::latin1(name));
    let mut out = vec![active(&g.gmap)];
    out.extend(msgs);
    out.push(active(level));
    out
}

#[cfg(test)]
mod bench {
    use super::*;
    use crate::codec::Codec;
    use seihai_core::protocol::EncryptionGen;
    use std::time::Instant;

    /// One level, everyone walking, every build Seihai knows; how long the
    /// tick's fan-out and the connections' frame encoding take.
    /// `SEIHAI_BENCH_PLAYERS=1000 cargo test --release --lib bench_fanout -- --ignored --nocapture`
    #[test]
    #[ignore]
    fn bench_fanout() {
        let n: usize = std::env::var("SEIHAI_BENCH_PLAYERS")
            .ok()
            .and_then(|s| s.parse().ok())
            .unwrap_or(300);
        let versions = ClientVersion::all_versions();
        let mut w = World::new(
            n,
            LevelSource {
                dir: PathBuf::from("no-such"),
                blank_tile: 0,
                blank_mod_time: 0,
            },
        )
        .task
        .lock()
        .unwrap()
        .take()
        .unwrap();
        let mut rxs = Vec::new();
        for i in 0..n {
            let (o, r) = mpsc::unbounded_channel();
            rxs.push(r);
            let v = versions[i % versions.len()];
            let id = w.join(&format!("p{i}"), v, v.encryption(), o).unwrap();
            let a = crate::accounts::Account::new(&format!("p{i}"), "one.nw", 30.0, 30.0);
            let p = w.players.get_mut(&id).unwrap();
            p.level = "one.nw".into();
            p.props.apply(
                &crate::burst::own_props(
                    ClientVersion::V222,
                    &crate::burst::Player {
                        id,
                        account: &a,
                        leader: false,
                    },
                ),
                ClientVersion::V222,
            );
            p.props.set_level("one.nw");
        }
        let ids: Vec<u16> = w.players.keys().copied().collect();
        let ticks = 40;
        let mut flush_t = std::time::Duration::ZERO;
        let mut enc_t = std::time::Duration::ZERO;
        let mut bytes = 0usize;
        let mut out_bytes = 0usize;
        let mut codecs: Vec<Codec> = (0..n)
            .map(|i| {
                let v = versions[i % versions.len()];
                Codec::new(v.encryption(), 0x33, Some(v))
            })
            .collect();
        for t in 0..ticks {
            // Half the players step each tick (walking every 100 ms).
            for (k, &id) in ids.iter().enumerate() {
                if (k + t) % 2 == 0 {
                    let mut raw = vec![crate::wire::gchar(78)];
                    crate::wire::gshort(
                        seihai_core::protocol::encode_pos_precise(10.0 + (t as f32) * 0.5),
                        &mut raw,
                    );
                    raw.push(crate::wire::gchar(79));
                    crate::wire::gshort(seihai_core::protocol::encode_pos_precise(20.0), &mut raw);
                    w.props(id, &raw, None);
                }
            }
            let s = Instant::now();
            w.flush();
            flush_t += s.elapsed();
            let s = Instant::now();
            for (i, r) in rxs.iter_mut().enumerate() {
                while let Ok(item) = r.try_recv() {
                    let b = item.concat();
                    bytes += b.len();
                    let f = codecs[i].encode(&b).unwrap();
                    out_bytes += f.len();
                    std::hint::black_box(f);
                }
            }
            enc_t += s.elapsed();
        }
        let _ = EncryptionGen::Gen5;
        eprintln!(
            "{n} players, {ticks} ticks: flush {:?}/tick, encode {:?}/tick, {} bytes/tick ({} on the wire); at 20 ticks/s: flush {:.0}% + encode {:.0}% of a core",
            flush_t / ticks as u32,
            enc_t / ticks as u32,
            bytes / ticks,
            out_bytes / ticks,
            flush_t.as_secs_f64() / ticks as f64 * 20.0 * 100.0,
            enc_t.as_secs_f64() / ticks as f64 * 20.0 * 100.0,
        );
    }
}
