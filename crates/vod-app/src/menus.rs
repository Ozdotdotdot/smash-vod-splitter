//! Application menu, its shortcuts, and files opened from the desktop.

use gpui::{App, KeyBinding, Menu, MenuItem, OsAction, SystemMenuType, actions};
use std::path::PathBuf;

actions!(
    vod_splitter,
    [
        Quit, HideApp, HideOthers, ShowAll, OpenVideo, CloseWindow, Undo, Redo, Minimize
    ]
);

fn bindings() -> Vec<KeyBinding> {
    let mac = cfg!(target_os = "macos");
    let on = |mac_keys, other_keys| if mac { mac_keys } else { other_keys };
    let mut keys = vec![
        KeyBinding::new(on("cmd-q", "ctrl-q"), Quit, None),
        KeyBinding::new(on("cmd-o", "ctrl-o"), OpenVideo, None),
        KeyBinding::new(on("cmd-z", "ctrl-z"), Undo, None),
        KeyBinding::new(on("cmd-shift-z", "ctrl-shift-z"), Redo, None),
    ];
    // These belong to macOS. Elsewhere the window manager has its own.
    if mac {
        keys.extend([
            KeyBinding::new("cmd-h", HideApp, None),
            KeyBinding::new("alt-cmd-h", HideOthers, None),
            KeyBinding::new("cmd-w", CloseWindow, None),
            KeyBinding::new("cmd-m", Minimize, None),
        ]);
    } else {
        keys.push(KeyBinding::new("ctrl-y", Redo, None));
    }
    keys
}

pub fn install(cx: &mut App) {
    cx.on_action(|_: &Quit, cx| cx.quit());
    cx.on_action(|_: &HideApp, cx| cx.hide());
    cx.on_action(|_: &HideOthers, cx| cx.hide_other_apps());
    cx.on_action(|_: &ShowAll, cx| cx.unhide_other_apps());

    cx.bind_keys(bindings());
    cx.set_menus([
        Menu::new("Smash VOD Splitter").items([
            MenuItem::os_submenu("Services", SystemMenuType::Services),
            MenuItem::separator(),
            MenuItem::action("Hide Smash VOD Splitter", HideApp),
            MenuItem::action("Hide Others", HideOthers),
            MenuItem::action("Show All", ShowAll),
            MenuItem::separator(),
            MenuItem::action("Quit Smash VOD Splitter", Quit),
        ]),
        Menu::new("File").items([
            MenuItem::action("Open…", OpenVideo),
            MenuItem::separator(),
            MenuItem::action("Close Window", CloseWindow),
        ]),
        Menu::new("Edit").items([
            MenuItem::os_action("Undo", Undo, OsAction::Undo),
            MenuItem::os_action("Redo", Redo, OsAction::Redo),
        ]),
        Menu::new("Window").items([MenuItem::action("Minimize", Minimize)]),
    ]);
}

/// Path of a `file://` URL, with its `%20` style escapes decoded.
pub fn file_url_path(url: &str) -> Option<PathBuf> {
    let rest = url.strip_prefix("file://")?;
    // An empty host and `localhost` both mean this machine.
    let path = &rest[rest.find('/')?..];
    let host = &rest[..rest.len() - path.len()];
    if !host.is_empty() && host != "localhost" {
        return None;
    }
    let mut bytes = Vec::with_capacity(path.len());
    let mut rest = path.as_bytes();
    while let [first, tail @ ..] = rest {
        let escaped = match (first, tail) {
            (b'%', [hi, lo, ..]) => {
                let digit = |b: &u8| (*b as char).to_digit(16);
                digit(hi).zip(digit(lo)).map(|(h, l)| (h * 16 + l) as u8)
            }
            _ => None,
        };
        bytes.push(escaped.unwrap_or(*first));
        rest = if escaped.is_some() { &tail[2..] } else { tail };
    }
    Some(PathBuf::from(String::from_utf8(bytes).ok()?))
}

#[cfg(test)]
mod tests {
    use super::*;

    /// `KeyBinding::new` panics on a keystroke it cannot parse, which would stop the app at launch.
    #[test]
    fn shortcuts_parse() {
        assert!(bindings().len() >= 4);
        for keys in [
            "cmd-q", "cmd-o", "cmd-z", "cmd-shift-z", "cmd-h", "alt-cmd-h", "cmd-w", "cmd-m",
        ] {
            KeyBinding::new(keys, Minimize, None);
        }
    }

    #[test]
    fn file_urls_become_paths() {
        let path = |u| file_url_path(u).map(|p| p.to_string_lossy().into_owned());
        assert_eq!(
            path("file:///Users/oz/My%20VOD%20%28day%201%29.mp4").as_deref(),
            Some("/Users/oz/My VOD (day 1).mp4")
        );
        assert_eq!(path("file://localhost/a/b.mkv").as_deref(), Some("/a/b.mkv"));
        assert_eq!(path("file:///a/Pok%C3%A9mon.mov").as_deref(), Some("/a/Pokémon.mov"));
        assert_eq!(path("file:///a/100%.mp4").as_deref(), Some("/a/100%.mp4"));
        assert_eq!(path("file:///a/%zz%2").as_deref(), Some("/a/%zz%2"));
        assert_eq!(path("https://www.start.gg/x"), None);
        assert_eq!(path("file://server/share.mp4"), None);
    }
}
