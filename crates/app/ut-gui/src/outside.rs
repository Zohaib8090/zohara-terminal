//! Reaching the window from outside it: the tray icon, and the drop-down
//! window that a key brings and takes away.
//!
//! A hidden window can't always bring itself back. On X11 it can. On
//! Wayland only the window manager may, so on Plasma this asks KWin with a
//! small script, which also puts the drop-down window at the top of the
//! screen. Other Wayland desktops offer no such way; there neither the tray
//! icon nor the drop-down window is offered ([`can_return`]).

use std::io::{Read, Write};
use std::os::unix::fs::{DirBuilderExt, MetadataExt, PermissionsExt};
use std::os::unix::net::{UnixListener, UnixStream};
use std::path::PathBuf;
use std::sync::mpsc::Sender;
use zbus::blocking::{connection, fdo::DBusProxy, Connection};
use zbus::zvariant::{ObjectPath, OwnedValue, Value};

/// What was asked for.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Ask {
    /// Show the window, or hide it if it's in front.
    Toggle,
    Show,
    NewWindow,
    Quit,
}

fn on_wayland() -> bool {
    std::env::var_os("WAYLAND_DISPLAY").is_some_and(|v| !v.is_empty())
}

fn has_name(bus: &Connection, name: &str) -> bool {
    DBusProxy::new(bus).is_ok_and(|p| name.try_into().is_ok_and(|n| p.name_has_owner(n).unwrap_or(false)))
}

/// Can a hidden window be brought back here?
pub fn can_return() -> bool {
    !on_wayland() || Connection::session().is_ok_and(|bus| has_name(&bus, "org.kde.KWin"))
}

// ---- KWin -------------------------------------------------------------------

/// What KWin runs to show, hide or place this process's window. Written for
/// Plasma 6, with the names Plasma 5 had where they differ.
fn kwin_script(pid: u32, ask: Ask, drop_down: bool) -> String {
    let place = if drop_down {
        "w.onAllDesktops = true; w.keepAbove = true; w.skipTaskbar = true; w.skipPager = true; w.skipSwitcher = true;
        if (workspace.sendClientToScreen) workspace.sendClientToScreen(w, workspace.activeScreen);
        var a = workspace.clientArea(2, w);
        w.frameGeometry = { x: a.x, y: a.y, width: a.width, height: Math.round(a.height * 0.45) };"
    } else {
        ""
    };
    let may_hide = ask == Ask::Toggle;
    format!(
        "var six = 'activeWindow' in workspace;
var all = six ? workspace.windowList() : workspace.clientList();
for (var i = 0; i < all.length; i++) {{
    var w = all[i];
    if (w.pid !== {pid} || !w.normalWindow) continue;
    var front = !w.minimized && (six ? workspace.activeWindow : workspace.activeClient) === w;
    if ({may_hide} && front) {{ w.minimized = true; }}
    else {{
        w.minimized = false;
        {place}
        if (six) workspace.activeWindow = w; else workspace.activeClient = w;
    }}
}}"
    )
}

fn runtime_dir() -> std::io::Result<PathBuf> {
    // SAFETY: getuid can't fail.
    let uid = unsafe { libc::getuid() };
    let own = std::env::var_os("XDG_RUNTIME_DIR").map(PathBuf::from).filter(|p| p.is_absolute() && p.is_dir());
    let folder = own.map(|p| p.join("zohara-terminal")).unwrap_or_else(|| std::env::temp_dir().join(format!("zohara-terminal-{uid}")));
    match std::fs::DirBuilder::new().mode(0o700).create(&folder) {
        Err(e) if e.kind() != std::io::ErrorKind::AlreadyExists => return Err(e),
        _ => {}
    }
    // In the shared temporary folder anyone could have made it first.
    let info = std::fs::symlink_metadata(&folder)?;
    if !info.is_dir() || info.uid() != uid || info.permissions().mode() & 0o077 != 0 {
        return Err(std::io::ErrorKind::PermissionDenied.into());
    }
    Ok(folder)
}

/// Ask KWin. `false` when it isn't there.
fn ask_kwin(ask: Ask, drop_down: bool) -> bool {
    let run = || -> Option<()> {
        let bus = Connection::session().ok()?;
        if !has_name(&bus, "org.kde.KWin") {
            return None;
        }
        let pid = std::process::id();
        let (name, file) = (format!("zohara-terminal-{pid}"), runtime_dir().ok()?.join(format!("window-{pid}.js")));
        ut_history::store::write_private(&file, kwin_script(pid, ask, drop_down).as_bytes()).ok()?;
        let scripting = |method: &str, path: Option<&str>| match path {
            Some(path) => bus.call_method(Some("org.kde.KWin"), "/Scripting", Some("org.kde.kwin.Scripting"), method, &(path, name.as_str())),
            None => bus.call_method(Some("org.kde.KWin"), "/Scripting", Some("org.kde.kwin.Scripting"), method, &(name.as_str(),)),
        };
        let _ = scripting("unloadScript", None);
        let id: i32 = scripting("loadScript", file.to_str()).ok()?.body().deserialize().ok()?;
        // Plasma 6 and Plasma 5 keep scripts in different places.
        let ran = [format!("/Scripting/Script{id}"), format!("/{id}")]
            .iter()
            .any(|path| bus.call_method(Some("org.kde.KWin"), path.as_str(), Some("org.kde.kwin.Script"), "run", &()).is_ok());
        let _ = scripting("unloadScript", None);
        let _ = std::fs::remove_file(&file);
        ran.then_some(())
    };
    run().is_some()
}

/// Show or hide this process's window. Returns at once.
pub fn show(ctx: &egui::Context, ask: Ask, drop_down: bool) {
    let ctx = ctx.clone();
    std::thread::spawn(move || {
        if ask_kwin(ask, drop_down) || on_wayland() {
            return;
        }
        use egui::ViewportCommand as Do;
        let (minimized, focused, screen) = ctx.input(|i| (i.viewport().minimized.unwrap_or(false), i.viewport().focused.unwrap_or(false), i.viewport().monitor_size));
        if ask == Ask::Toggle && focused && !minimized {
            ctx.send_viewport_cmd(Do::Minimized(true));
        } else {
            ctx.send_viewport_cmd(Do::Minimized(false));
            if let Some(size) = screen.filter(|_| drop_down) {
                ctx.send_viewport_cmd(Do::OuterPosition(egui::Pos2::ZERO));
                ctx.send_viewport_cmd(Do::InnerSize(egui::vec2(size.x, (size.y * 0.45).round())));
                ctx.send_viewport_cmd(Do::WindowLevel(egui::WindowLevel::AlwaysOnTop));
            }
            ctx.send_viewport_cmd(Do::Focus);
        }
        ctx.request_repaint();
    });
}

// ---- The drop-down window ---------------------------------------------------

/// The first drop-down window stays; starting another one only calls it.
pub enum DropDown {
    First(UnixListener),
    Called,
}

pub fn drop_down() -> std::io::Result<DropDown> {
    let path = runtime_dir()?.join("drop-down.sock");
    if let Ok(mut other) = UnixStream::connect(&path) {
        other.write_all(b"t")?;
        return Ok(DropDown::Called);
    }
    let _ = std::fs::remove_file(&path); // left by one that didn't end well
    Ok(DropDown::First(UnixListener::bind(&path)?))
}

/// Pass calls on to the window.
pub fn listen(listener: UnixListener, to: Sender<Ask>, ctx: egui::Context) {
    std::thread::spawn(move || {
        for call in listener.incoming() {
            let mut byte = [0];
            let Ok(mut call) = call else { continue };
            let _ = call.set_read_timeout(Some(std::time::Duration::from_secs(1)));
            if call.read_exact(&mut byte).is_ok() && byte == *b"t" {
                if to.send(Ask::Toggle).is_err() {
                    return;
                }
                ctx.request_repaint();
            }
        }
    });
}

// ---- The tray icon ----------------------------------------------------------

/// The icon, as Plasma and others ask for it.
/// <https://www.freedesktop.org/wiki/Specifications/StatusNotifierItem/>
struct Icon {
    to: Sender<Ask>,
    ctx: egui::Context,
}

#[zbus::interface(name = "org.kde.StatusNotifierItem")]
impl Icon {
    #[zbus(property)]
    fn category(&self) -> &str {
        "ApplicationStatus"
    }
    #[zbus(property)]
    fn id(&self) -> &str {
        "zohara-terminal"
    }
    #[zbus(property)]
    fn title(&self) -> &str {
        "Zohara Terminal"
    }
    #[zbus(property)]
    fn status(&self) -> &str {
        "Active"
    }
    #[zbus(property)]
    fn icon_name(&self) -> &str {
        "utilities-terminal"
    }
    #[zbus(property)]
    fn item_is_menu(&self) -> bool {
        false
    }
    #[zbus(property)]
    fn menu(&self) -> ObjectPath<'_> {
        ObjectPath::from_static_str_unchecked("/MenuBar")
    }
    fn activate(&self, _x: i32, _y: i32) {
        let _ = self.to.send(Ask::Toggle);
        self.ctx.request_repaint();
    }
    fn secondary_activate(&self, _x: i32, _y: i32) {
        let _ = self.to.send(Ask::NewWindow);
        self.ctx.request_repaint();
    }
}

/// The icon's menu, in the one form desktops draw themselves.
struct Menu {
    to: Sender<Ask>,
    ctx: egui::Context,
}

const ITEMS: [(i32, &str, Ask); 3] = [(1, "Show or hide the window", Ask::Toggle), (2, "New window", Ask::NewWindow), (3, "Quit", Ask::Quit)];

type Properties = std::collections::HashMap<String, OwnedValue>;
type Node = (i32, Properties, Vec<OwnedValue>);

fn owned(v: Value<'_>) -> OwnedValue {
    v.try_to_owned().expect("holds no file descriptor")
}

fn properties(id: i32) -> Properties {
    match ITEMS.iter().find(|i| i.0 == id) {
        Some((_, name, _)) => Properties::from([("label".into(), owned(crate::lang::raw(name).into())), ("enabled".into(), owned(true.into()))]),
        None => Properties::from([("children-display".into(), owned("submenu".into()))]),
    }
}

#[zbus::interface(name = "com.canonical.dbusmenu")]
impl Menu {
    #[zbus(property)]
    fn version(&self) -> u32 {
        3
    }
    #[zbus(property)]
    fn status(&self) -> &str {
        "normal"
    }
    #[zbus(property)]
    fn text_direction(&self) -> &str {
        "ltr"
    }
    #[zbus(property)]
    fn icon_theme_path(&self) -> Vec<String> {
        Vec::new()
    }
    fn get_layout(&self, parent: i32, depth: i32, _names: Vec<String>) -> (u32, Node) {
        let children = if parent == 0 && depth != 0 { ITEMS.iter().map(|(id, ..)| owned(Value::from((*id, properties(*id), Vec::<OwnedValue>::new())))).collect() } else { Vec::new() };
        (1, (parent, properties(parent), children))
    }
    fn get_group_properties(&self, ids: Vec<i32>, _names: Vec<String>) -> Vec<(i32, Properties)> {
        let ids = if ids.is_empty() { ITEMS.iter().map(|i| i.0).collect() } else { ids };
        ids.into_iter().map(|id| (id, properties(id))).collect()
    }
    fn get_property(&self, id: i32, name: String) -> zbus::fdo::Result<OwnedValue> {
        properties(id).remove(&name).ok_or_else(|| zbus::fdo::Error::InvalidArgs(name))
    }
    fn event(&self, id: i32, kind: String, _data: Value<'_>, _time: u32) {
        if let Some((.., ask)) = ITEMS.iter().find(|i| i.0 == id).filter(|_| kind == "clicked") {
            let _ = self.to.send(*ask);
            self.ctx.request_repaint();
        }
    }
    fn about_to_show(&self, _id: i32) -> bool {
        false
    }
}

/// The icon is there as long as this is.
pub struct Tray {
    _bus: Connection,
}

const WATCHER: &str = "org.kde.StatusNotifierWatcher";

impl Tray {
    /// `None` where the desktop has no place for it, a hidden window
    /// couldn't come back, or another window already has the icon.
    pub fn new(to: Sender<Ask>, ctx: &egui::Context) -> Option<Tray> {
        if !can_return() {
            return None;
        }
        let bus = connection::Builder::session()
            .ok()?
            .serve_at("/StatusNotifierItem", Icon { to: to.clone(), ctx: ctx.clone() })
            .ok()?
            .serve_at("/MenuBar", Menu { to, ctx: ctx.clone() })
            .ok()?
            .build()
            .ok()?;
        if !has_name(&bus, WATCHER) {
            return None;
        }
        // One icon for all windows: the first one has it.
        let reply = DBusProxy::new(&bus).ok()?.request_name("os.zohara.Terminal.Tray".try_into().ok()?, zbus::fdo::RequestNameFlags::DoNotQueue.into()).ok()?;
        if reply != zbus::fdo::RequestNameReply::PrimaryOwner {
            return None;
        }
        register(&bus)?;
        // The desktop's panel can start again, and forgets the icon then.
        let again = bus.clone();
        std::thread::spawn(move || {
            let Ok(proxy) = DBusProxy::new(&again) else { return };
            let Ok(changes) = proxy.receive_name_owner_changed() else { return };
            for change in changes {
                if change.args().is_ok_and(|a| a.name() == WATCHER && a.new_owner().is_some()) {
                    register(&again);
                }
            }
        });
        Some(Tray { _bus: bus })
    }
}

fn register(bus: &Connection) -> Option<()> {
    let me = bus.unique_name()?.to_string();
    bus.call_method(Some(WATCHER), "/StatusNotifierWatcher", Some(WATCHER), "RegisterStatusNotifierItem", &(me,)).ok().map(drop)
}
