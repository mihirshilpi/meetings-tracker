# Tauri 2 on macOS for an Apple-quality app (research note, 2026-10-31)

Scope: what `apps/desktop` in DESIGN.md needs from Tauri 2 on macOS 14+ / Apple Silicon: vibrancy, transparent titlebar with traffic lights, menu-bar (tray) item, a non-activating HUD pill, notifications, launch-at-login, single instance, TCC permission checks from Rust, Info.plist/entitlements, sidecars and resources, and signing a personal build so permissions survive rebuilds.

Versions seen while researching (docs.rs, late October 2026): `tauri` 2.12.5, `tauri-utils` 2.10.2, `window-vibrancy` 0.8.1, `tauri-nspanel` 2.1.1, `tauri-plugin-autostart` 2.7.0, `objc2-*` 0.3.2 (`objc2` 0.6.x, `block2` 0.6.x). Anything marked **UNVERIFIED** was not confirmed against a primary source; treat it as a hypothesis to test on the Mac.

---

## 1. Window materials (vibrancy)

Two ways to get an `NSVisualEffectView` behind the webview. Both require the window to be `transparent: true` and the HTML `html, body { background: transparent }`.

### 1a. Built in: `windowEffects` in the window config (preferred, no extra crate)

Tauri's `WindowConfig` has `window_effects: Option<WindowEffectsConfig>` ("Requires the window to be transparent") and `WindowEffectsConfig { effects: Vec<WindowEffect>, state: Option<WindowEffectState>, radius: Option<f64>, color: Option<Color>, interactive: bool }`. `state` and `radius` are macOS-only; `color` only affects Liquid Glass on macOS. "On macOS, one Liquid Glass style and one Visual Effect material can be combined." ([WindowEffectsConfig](https://docs.rs/tauri-utils/latest/tauri_utils/config/struct.WindowEffectsConfig.html), [WindowConfig](https://docs.rs/tauri-utils/latest/tauri_utils/config/struct.WindowConfig.html))

`WindowEffect` variants relevant to macOS ([tauri::window::Effect](https://docs.rs/tauri/latest/tauri/window/enum.Effect.html)):

| Variant | macOS | Use for |
| --- | --- | --- |
| `Sidebar` | 10.11+ | System Settings / Notes source list column |
| `Titlebar`, `Selection` | 10.10+ | |
| `Menu`, `Popover` | 10.11+ | |
| `HeaderView`, `Sheet`, `WindowBackground`, `HudWindow`, `FullScreenUI`, `Tooltip`, `ContentBackground`, `UnderWindowBackground`, `UnderPageBackground` | 10.14+ | `UnderWindowBackground` for the main content area, `HudWindow` for the FaceTime-style pill |
| `LiquidGlassRegular`, `LiquidGlassClear` | 26.0+ | optional, only if running macOS 26 |
| `AppearanceBased`, `Light`, `Dark`, `MediumLight`, `UltraDark` | deprecated since 10.14 | do not use |

JSON key names: the Rust field is `window_effects`; the camelCase JSON key is **UNVERIFIED** (expected `windowEffects`, with sub-keys `effects`, `state`, `radius`, `color`; effect names expected lowerCamel such as `sidebar`, `hudWindow`, `underWindowBackground`). Confirm against the JSON schema generated in `src-tauri/gen/schemas/` after the first `tauri dev`.

```jsonc
// src-tauri/tauri.conf.json (key names UNVERIFIED, see above)
{
  "app": {
    "windows": [{
      "label": "main",
      "title": "Meetings",
      "width": 1100, "height": 720,
      "transparent": true,
      "titleBarStyle": "Overlay",
      "hiddenTitle": true,
      "windowEffects": { "effects": ["sidebar"], "state": "active", "radius": 0 }
    }]
  }
}
```

Runtime equivalent: `tauri::window::Window::set_effects(Option<WindowEffectsConfig>)` (**UNVERIFIED** exact name; the config form is enough for day one).

### 1b. `window-vibrancy` crate (Tauri's own crate, also fine)

```rust
// window-vibrancy 0.8.1
pub fn apply_vibrancy(
    window: impl HasWindowHandle,          // &tauri::WebviewWindow works
    effect: NSVisualEffectMaterial,
    state: Option<NSVisualEffectState>,     // None = FollowsWindowActiveState
    radius: Option<f64>,
) -> Result<(), Error>
pub fn clear_vibrancy(window: impl HasWindowHandle) -> Result<bool, Error>   // return type UNVERIFIED
```

```rust
use window_vibrancy::{apply_vibrancy, NSVisualEffectMaterial};
#[cfg(target_os = "macos")]
apply_vibrancy(&window, NSVisualEffectMaterial::Sidebar, None, None)
    .expect("apply_vibrancy is macOS only");
```

Materials: `Titlebar(3)`, `Selection(4)`, `Menu(5)`, `Popover(6)`, `Sidebar(7)`, `HeaderView(10)`, `Sheet(11)`, `WindowBackground(12)`, `HudWindow(13)`, `FullScreenUI(15)`, `Tooltip(17)`, `ContentBackground(18)`, `UnderWindowBackground(21)`, `UnderPageBackground(22)`; the five pre-10.14 ones are deprecated. 0.8.x also has `apply_liquid_glass` (`NSGlassEffectViewStyle::Clear`, `.radius(26.0)`, `.opaque(false)`; `.interactive(true)` needs macOS 27). README requirements: transparent `html`/`body`, `transparent: true` on the window, and `macOSPrivateApi` (which is a no-op since Tauri 2.12.1, where the transparent-background API is always on). ([docs.rs](https://docs.rs/window-vibrancy/latest/window_vibrancy/), [enum](https://docs.rs/window-vibrancy/latest/window_vibrancy/enum.NSVisualEffectMaterial.html), [README](https://github.com/tauri-apps/window-vibrancy), [config: macOSPrivateApi](https://v2.tauri.app/reference/config/))

Design note: vibrancy is one view per window. To get System Settings' look (translucent sidebar, opaque content), apply `Sidebar` to the whole window and paint the content column opaque in CSS with `background: Canvas` / `-apple-system-control-background` equivalents (or hard-coded light/dark values via `prefers-color-scheme`). Alternatively split into two windows; not worth it.

---

## 2. Transparent titlebar with traffic lights

`TitleBarStyle` ([docs.rs](https://docs.rs/tauri/latest/tauri/enum.TitleBarStyle.html)):

- `Visible`: "A normal title bar."
- `Transparent`: "Makes the title bar transparent, so the window background color is shown instead. Useful if you don't need to have actual HTML under the title bar. This lets you avoid the caveats of using `TitleBarStyle::Overlay`."
- `Overlay`: "Shows the title bar as a transparent overlay over the window's content." Caveats quoted from the docs: title bar height differs by OS version; "You need to define a custom drag region to make your window draggable, however due to a limitation you can't drag the window when it's not in focus" ([tauri#4316](https://github.com/tauri-apps/tauri/issues/4316)); title colour follows the system theme.

Related `WindowConfig` fields (all macOS-only): `hidden_title: bool` (hide the title text), `traffic_light_position: Option<LogicalPosition>` ("Requires titleBarStyle: Overlay and decorations: true"), `accept_first_mouse: bool`. JSON keys `titleBarStyle`, `hiddenTitle`, `trafficLightPosition` are the documented camelCase names; the `trafficLightPosition` value shape (`{ "x": 12, "y": 18 }`) is **UNVERIFIED**.

Recommended for the Notes-style three-column window: `titleBarStyle: "Overlay"`, `hiddenTitle: true`, `transparent: true`, a `windowEffects`/vibrancy material, and a top strip with `data-tauri-drag-region` so the window stays draggable. `data-tauri-drag-region` only works on the element it is directly applied to. The sidebar column should be the drag region above its content (as in Notes). ([window customization guide](https://v2.tauri.app/learn/window-customization/))

Rust alternative shown in the guide (uses `objc2-app-kit` 0.3.2 with features `NSColor`, `NSWindow`, `objc2-core-foundation`):

```rust
use tauri::{TitleBarStyle, WebviewUrl, WebviewWindowBuilder};
let win = WebviewWindowBuilder::new(app, "main", WebviewUrl::default())
    .title("Meetings").inner_size(1100.0, 720.0)
    .title_bar_style(TitleBarStyle::Overlay)
    .hidden_title(true)                      // UNVERIFIED builder method name
    .transparent(true)
    .build()?;
#[cfg(target_os = "macos")]
{
    use objc2_app_kit::{NSColor, NSWindow};
    let ns_window = unsafe { &*(win.ns_window()? as *mut NSWindow) };
    ns_window.setBackgroundColor(Some(&NSColor::clearColor()));
}
```

---

## 3. Menu bar (tray) item with menu, template icon

Cargo: `tauri = { version = "2", features = ["tray-icon"] }`. ([system tray guide](https://v2.tauri.app/learn/system-tray/))

```rust
use tauri::{
    menu::{Menu, MenuItem, PredefinedMenuItem},
    tray::{MouseButton, MouseButtonState, TrayIconBuilder, TrayIconEvent},
    image::Image, Manager,
};

let record = MenuItem::with_id(app, "record", "Start Recording", true, Some("CmdOrCtrl+Shift+R"))?;
let open   = MenuItem::with_id(app, "open",   "Open Meetings", true, None::<&str>)?;
let quit   = PredefinedMenuItem::quit(app, Some("Quit Meetings"))?;
let menu   = Menu::with_items(app, &[&record, &open, &PredefinedMenuItem::separator(app)?, &quit])?;

let _tray = TrayIconBuilder::with_id("main")
    .icon(Image::from_bytes(include_bytes!("../icons/trayTemplate.png"))?)
    .icon_as_template(true)              // macOS only: black + alpha PNG, system tints it
    .tooltip("Meetings")
    .menu(&menu)
    .show_menu_on_left_click(true)       // default true; `menu_on_left_click` is deprecated since 2.2.0
    .on_menu_event(|app, ev| match ev.id.as_ref() {
        "record" => { /* toggle */ }
        "open" => { if let Some(w) = app.get_webview_window("main") { let _ = w.show(); let _ = w.set_focus(); } }
        _ => {}
    })
    .on_tray_icon_event(|tray, ev| {
        if let TrayIconEvent::Click { button: MouseButton::Left, button_state: MouseButtonState::Up, .. } = ev {
            // only fires if show_menu_on_left_click(false)
            let _ = tray.app_handle();
        }
    })
    .build(app)?;
```

Builder signatures (tauri 2.12.5): `icon(self, Image<'_>)`, `icon_as_template(self, bool)` (macOS only), `menu<M: ContextMenu>(self, &M)`, `show_menu_on_left_click(self, bool)`, `title<S: AsRef<str>>(self, S)` (text next to the icon; fine on macOS, unsupported on Windows), `tooltip`, `on_menu_event<F: Fn(&AppHandle<R>, MenuEvent)>`, `on_tray_icon_event<F: Fn(&TrayIcon<R>, TrayIconEvent)>`, `build<M: Manager<R>>(self, &M) -> Result<TrayIcon<R>>`. `on_menu_event` receives every menu event in the app, not only this tray's. ([TrayIconBuilder](https://docs.rs/tauri/latest/tauri/tray/struct.TrayIconBuilder.html))

Config form (`app.trayIcon`): `iconPath`, `iconAsTemplate`, `showMenuOnLeftClick`, `id` (default `main`), `title`, `tooltip`. The icon is stored as raw pixels in the binary, keep it small. ([TrayIconConfig](https://docs.rs/tauri-utils/latest/tauri_utils/config/struct.TrayIconConfig.html))

Template image rules (Apple): "Images you mark as template images should consist of only black and clear colors. You can use the alpha channel in the image to adjust the opacity of black content." Ship 18x18 @1x and 36x36 @2x (sizes are convention, **UNVERIFIED** for Tauri's `Image`, which takes one RGBA buffer, so use the @2x and let AppKit scale). ([NSImage.isTemplate](https://developer.apple.com/documentation/appkit/nsimage/istemplate))

Menu-bar-only mode (no Dock icon): `app.set_activation_policy(tauri::ActivationPolicy::Accessory)` in `setup` (macOS only; wrap in `#[cfg(target_os = "macos")]`, `cfg!` is not enough because it still compiles the call on other targets). Seen in tao#189 maintainer code; the docs.rs page for `ActivationPolicy` could not be fetched, so the exact variant list is **UNVERIFIED** (expected `Regular`, `Accessory`, `Prohibited`). The Info.plist equivalent is `LSUIElement` = true ("agent app that runs in the background and doesn't appear in the Dock"). For this app: keep `Regular` while the main window is open; switching to `Accessory` when the last window closes is a later nicety. ([tao#189](https://github.com/tauri-apps/tao/issues/189), [LSUIElement](https://developer.apple.com/documentation/bundleresources/information-property-list/lsuielement))

---

## 4. The HUD / notification-style pill ("Meeting detected, record?")

### 4a. Plain Tauri window (good enough for a first pass)

```jsonc
{
  "label": "hud",
  "url": "hud.html",
  "width": 320, "height": 56,
  "decorations": false,
  "transparent": true,
  "shadow": true,
  "alwaysOnTop": true,
  "visibleOnAllWorkspaces": true,
  "focus": false,
  "resizable": false,
  "visible": false,
  "acceptFirstMouse": true,
  "windowEffects": { "effects": ["hudWindow"], "radius": 14 }
}
```

Field semantics from `WindowConfig`: `decorations` (borders and bars), `transparent`, `shadow`, `always_on_top`, `visible_on_all_workspaces` (unsupported on Windows/iOS/Android, fine on macOS), `focus` ("whether the window is focused when initially created"), `accept_first_mouse` (macOS: a click on an inactive window passes through to the webview), `content_protected` (keeps the window out of screen captures, useful so the pill does not appear in our own snapshots). Limits: an `NSWindow` that is `alwaysOnTop` + `visibleOnAllWorkspaces` may still not appear over full-screen apps on other Spaces, and showing it can activate the app and steal focus from Zoom. Open issue [tauri#9557](https://github.com/tauri-apps/tauri/issues/9557) (duplicate of #9439, pointing at [tao#189](https://github.com/tauri-apps/tao/issues/189)); workarounds there are `ActivationPolicy::Accessory` plus `setLevel_` and `NSWindowCollectionBehaviorCanJoinAllSpaces` through `ns_window()`, reported to work in dev but not always in release on macOS 15.

### 4b. Real `NSPanel` via `tauri-nspanel` (what the FaceTime-style pill actually wants)

`tauri-nspanel = "2.1"` (or `git = "https://github.com/ahkohd/tauri-nspanel", branch = "v2.1"`); register `.plugin(tauri_nspanel::init())`. Used by Handy, Cap, screenpipe, BongoCat. ([README](https://github.com/ahkohd/tauri-nspanel), [API docs](https://docs.aremu.dev/tauri-nspanel/tauri_nspanel/))

```rust
use tauri::{Manager, WebviewUrl, LogicalPosition, LogicalSize, Position, Size};
use tauri_nspanel::{tauri_panel, CollectionBehavior, ManagerExt, PanelBuilder, PanelLevel, StyleMask};

tauri_panel! {
    panel!(HudPanel {
        config: {
            can_become_key_window: false,   // never takes keyboard focus
            is_floating_panel: true
            // other config keys exist but were not listed in docs: UNVERIFIED
        }
    })
}

let panel = PanelBuilder::<_, HudPanel>::new(app.handle(), "hud")
    .url(WebviewUrl::App("hud.html".into()))
    .level(PanelLevel::Status)                       // 25; Floating=4, ModalPanel=8, Utility=19, PopUpMenu=101, Custom(i32)
    .add_style_mask(StyleMask::empty().nonactivating_panel().borderless())   // add_style_mask preferred over style_mask
    .collection_behavior(CollectionBehavior::new().can_join_all_spaces().full_screen_auxiliary().stationary().ignores_cycle())
    .transparent(true)
    .has_shadow(true)
    .corner_radius(14.0)
    .hides_on_deactivate(false)
    .becomes_key_only_if_needed(true)
    .movable_by_window_background(true)
    .no_activate(true)                               // "Temporarily prohibit activation during window creation"
    .size(Size::Logical(LogicalSize::new(320.0, 56.0)))
    .position(Position::Logical(LogicalPosition::new(x, 12.0)))
    .with_window(|b| b.decorations(false).always_on_top(true))   // escape hatch into WebviewWindowBuilder
    .build()?;                                        // -> Arc<dyn Panel<R>>

panel.order_front_regardless();   // show without activating the app
// later: panel.hide(); app.get_webview_panel("hud")?.show_and_make_key(); panel.to_window() to get the Tauri window back
```

Also available: `WebviewWindowExt::to_panel::<P>(&self) -> Result<PanelHandle<R>>` to convert a window declared in `tauri.conf.json`. `Panel` trait has `show`, `hide`, `order_front_regardless`, `make_key_and_order_front`, `set_level(i64)`, `set_style_mask(NSWindowStyleMask) -> Result<(), StyleMaskError>` ("Syncs the nonactivating flag and returns Objective-C exceptions as errors"), `add_style_mask`, `set_collection_behavior(NSWindowCollectionBehavior)`, `set_ignores_mouse_events`, `set_released_when_closed` ("Keep false while Tauri owns the window"), `set_corner_radius`, `set_transparent`, `set_event_handler(Option<&ProtocolObject<dyn NSWindowDelegate>>)`. `StyleMask` builders: `titled, closable, miniaturizable, resizable, unified_title_and_toolbar, full_size_content_view, utility_window, hud_window, nonactivating_panel, borderless`. `CollectionBehavior` builders: `can_join_all_spaces, move_to_active_space, managed, transient, stationary, participates_in_cycle, ignores_cycle, full_screen_primary, full_screen_auxiliary, full_screen_none, full_screen_allows_tiling, full_screen_disallows_tiling` (two one-line docs on that page look swapped; test `can_join_all_spaces` on the Mac). ([PanelBuilder](https://docs.aremu.dev/tauri-nspanel/tauri_nspanel/builder/struct.PanelBuilder.html), [Panel](https://docs.aremu.dev/tauri-nspanel/tauri_nspanel/trait.Panel.html), [StyleMask](https://docs.aremu.dev/tauri-nspanel/tauri_nspanel/builder/struct.StyleMask.html), [CollectionBehavior](https://docs.aremu.dev/tauri-nspanel/tauri_nspanel/builder/struct.CollectionBehavior.html), [PanelLevel](https://docs.aremu.dev/tauri-nspanel/tauri_nspanel/builder/enum.PanelLevel.html))

The `tauri_panel!` macro's full list of `config:` keys and `with:` options is only partially documented (`can_become_key_window`, `is_floating_panel`, `with: { tracking_area: {...} }`); read `src/common.rs` in the repo before relying on others. The crate tracks `v2.1` branch commits rather than crates.io releases, so pin a git rev.

---

## 5. Native notifications: `tauri-plugin-notification`

Rust-only use needs no JS package. `.plugin(tauri_plugin_notification::init())`, then:

```rust
use tauri_plugin_notification::NotificationExt;
app.notification().builder().title("Recording started").body("Zoom meeting, 14:02").show()?;
```

Implementation facts (plugins-workspace `desktop.rs`): macOS goes through `notify-rust`; `show()` calls `notify_rust::set_application(...)` with `"com.apple.Terminal"` when `tauri::is_dev()` and with the app's `identifier` otherwise, then sends asynchronously and discards errors; `request_permission()`/`permission_state()` return `Granted` unconditionally on desktop. Consequences: in `tauri dev` the banner shows under Terminal's name and icon; in a built `.app` it needs a real bundle identifier and the user's first-launch "Allow notifications" answer. `notify-rust` on macOS ignores `appname`, `icon`, and `timeout` on the `NSUserNotification` backend. Permissions (if ever called from JS): `notification:default` or `notification:allow-show`, `notification:allow-is-permission-granted`, `notification:allow-request-permission`. ([plugin page](https://v2.tauri.app/plugin/notification/), [desktop.rs](https://github.com/tauri-apps/plugins-workspace/blob/v2/plugins/notification/src/desktop.rs), [notify-rust](https://docs.rs/notify-rust/latest/notify_rust/))

For this app the in-window HUD pill (section 4) is the primary surface; a system notification is a fallback when the main window is closed.

---

## 6. Launch at login: `tauri-plugin-autostart`

```rust
#[cfg(desktop)]
app.handle().plugin(tauri_plugin_autostart::init(
    tauri_plugin_autostart::MacosLauncher::LaunchAgent,
    Some(vec!["--background"]),     // args passed to the app at login
))?;

use tauri_plugin_autostart::ManagerExt;
let al = app.autolaunch();
al.enable()?; al.is_enabled()?; al.disable()?;
```

`MacosLauncher::LaunchAgent`: "installing a Launch Agent plist under `~/Library/LaunchAgents`, which macOS starts automatically at login" (builder default). `MacosLauncher::AppleScript`: "adding a login item through an AppleScript command sent to the 'System Events' application" (shows under Login Items in System Settings, needs Automation permission for System Events; **UNVERIFIED** that it prompts). Capabilities for JS: `autostart:allow-enable`, `autostart:allow-disable`, `autostart:allow-is-enabled`. Requires Rust 1.90+. ([plugin page](https://v2.tauri.app/plugin/autostart/), [MacosLauncher](https://docs.rs/tauri-plugin-autostart/latest/tauri_plugin_autostart/enum.MacosLauncher.html))

Note: a LaunchAgent plist points at the `.app` path, so it only makes sense for the installed `/Applications/Meetings.app` build, not `target/debug`. Hide the toggle in dev.

---

## 7. Single instance: `tauri-plugin-single-instance`

Must be the first plugin registered. Callback is `|app: &AppHandle, args: Vec<String>, cwd: String|`.

```rust
let mut builder = tauri::Builder::default();
#[cfg(desktop)]
{
    builder = builder.plugin(tauri_plugin_single_instance::init(|app, _args, _cwd| {
        if let Some(w) = app.get_webview_window("main") { let _ = w.show(); let _ = w.set_focus(); }
    }));
}
```

macOS implementation: Unix domain socket at `/tmp/{identifier with . and - replaced by _}_si.sock` (optionally versioned with the `semver` feature); a second instance connects, writes `cwd\0\0arg\0arg`, and `exit(0)`s; if connecting gives `NotFound`/`ConnectionRefused`, the process deletes a stale socket and becomes the listener. ([plugin page](https://v2.tauri.app/plugin/single-instance/), [macos.rs](https://github.com/tauri-apps/plugins-workspace/blob/v2/plugins/single-instance/src/platform_impl/macos.rs))

---

## 8. Checking and requesting macOS permissions from Rust

Overview of what each capture path needs:

| Capability | TCC service | Check | Request | Info.plist key |
| --- | --- | --- | --- | --- |
| Microphone (`cpal`) | Microphone | `AVCaptureDevice.authorizationStatus(for: .audio)` | `AVCaptureDevice.requestAccess(for: .audio)` | `NSMicrophoneUsageDescription` (required; "Calling this method or attempting to start a capture session without a usage description raises an exception") |
| System audio via Core Audio process tap (macOS 14.2+) | System Audio Recording Only | no public API (**UNVERIFIED**: AudioCap README says "There's no public API to request audio recording permission or to check if the app has that permission") | prompted automatically "The first time you start recording from an aggregate device that contains a tap" | `NSAudioCaptureUsageDescription` (required by Apple's sample) |
| Screen snapshots via ScreenCaptureKit | Screen & System Audio Recording | `CGPreflightScreenCaptureAccess() -> Bool` (macOS 10.15+) | `CGRequestScreenCaptureAccess() -> Bool` (10.15+) | none required; a usage string is not used for screen recording |
| Speaker names via AX tree | Accessibility | `AXIsProcessTrusted()` | `AXIsProcessTrustedWithOptions({kAXTrustedCheckOptionPrompt: true})` | none |

Important correction to DESIGN.md section 4: the system-audio tap is **not** covered by Screen Recording. It is its own TCC class ("System Audio Recording Only") with its own usage-description key, so the app will show up to three prompts on the first recording: Microphone, System Audio Recording, Screen Recording. Plan the onboarding sheet accordingly. ([Apple: Capturing system audio with Core Audio taps](https://developer.apple.com/documentation/coreaudio/capturing-system-audio-with-core-audio-taps), [AudioCap README](https://github.com/insidegui/AudioCap))

Screen Recording on macOS 15+: Sequoia re-prompts users of screen-capture apps periodically (weekly in betas, monthly since 15.1; still present as of the Oct 2024 posts, suppressible only by editing a TCC-protected plist). Expect it and do not treat the dialog as a bug. ([9to5mac](https://9to5mac.com/2024/08/14/macos-sequoia-screen-recording-prompt-monthly/), [eternalstorms](https://blog.eternalstorms.at/?p=6655))

### 8a. Option A: `tauri-plugin-macos-permissions` (quickest)

`cargo add tauri-plugin-macos-permissions`, `.plugin(tauri_plugin_macos_permissions::init())`, capability `macos-permissions:default`. Commands: `check/request{Accessibility,FullDiskAccess,ScreenRecording,Microphone,Camera,InputMonitoring}Permission`. Implementation (from `src/commands.rs`): screen recording is `extern "C" { CGPreflightScreenCaptureAccess; CGRequestScreenCaptureAccess }`; microphone sends `authorizationStatusForMediaType:` with `NSString "soun"` and returns `status == 3` (authorized), request sends `requestAccessForMediaType:completionHandler:` with a null handler; accessibility uses `macos-accessibility-client` (`AXIsProcessTrusted`, `AXIsProcessTrustedWithOptions` with `kAXTrustedCheckOptionPrompt = true`). It is a thin wrapper; since the Rust core already depends on objc2 crates, prefer option B and keep the dependency list short. ([README](https://github.com/ayangweb/tauri-plugin-macos-permissions), [commands.rs](https://docs.rs/crate/tauri-plugin-macos-permissions/latest/source/src/commands.rs))

### 8b. Option B: direct objc2 bindings (recommended, lives in `mt-capture::permissions`)

Cargo (macOS only):

```toml
[target.'cfg(target_os = "macos")'.dependencies]
objc2 = "0.6"
block2 = "0.6"
objc2-foundation = "0.3"
objc2-av-foundation = { version = "0.3", features = ["AVCaptureDevice", "AVMediaFormat"] }   # feature names UNVERIFIED; a published crate (moq-video) uses 0.3.2 with default features
objc2-core-graphics = { version = "0.3", features = ["CGWindow"] }
objc2-application-services = { version = "0.3", features = ["HIServices", "AXUIElement"] }
objc2-core-foundation = "0.3"
```

```rust
// Screen Recording (objc2-core-graphics 0.3.2, feature CGWindow)
use objc2_core_graphics::{CGPreflightScreenCaptureAccess, CGRequestScreenCaptureAccess};
pub fn screen_recording_granted() -> bool { CGPreflightScreenCaptureAccess() }     // safe fn, no unsafe needed
pub fn request_screen_recording() -> bool { CGRequestScreenCaptureAccess() }       // shows the system dialog once; later calls just return false until the user enables it in System Settings. Needs an app relaunch after granting (long-standing macOS behaviour, UNVERIFIED for macOS 15+ with ScreenCaptureKit).

// Microphone (objc2-av-foundation 0.3.2). Pattern taken from moq-video's avfoundation.rs.
use block2::RcBlock;
use objc2::runtime::Bool;
use objc2_av_foundation::{AVAuthorizationStatus, AVCaptureDevice, AVMediaTypeAudio};
pub fn microphone_status() -> AVAuthorizationStatus {
    let media = unsafe { AVMediaTypeAudio }.expect("AVMediaTypeAudio");
    unsafe { AVCaptureDevice::authorizationStatusForMediaType(media) }   // NotDetermined / Restricted / Denied / Authorized
}
pub fn request_microphone(on_result: impl Fn(bool) + Send + 'static) {
    let media = unsafe { AVMediaTypeAudio }.expect("AVMediaTypeAudio");
    let handler = RcBlock::new(move |granted: Bool| on_result(granted.as_bool()));
    unsafe { AVCaptureDevice::requestAccessForMediaType_completionHandler(media, &handler) };
    // handler runs on an arbitrary queue; hop back to the Tauri main thread before touching UI (app.run_on_main_thread)
}

// Accessibility (objc2-application-services 0.3.2, features HIServices + AXUIElement)
use objc2_application_services::{AXIsProcessTrusted, AXIsProcessTrustedWithOptions, kAXTrustedCheckOptionPrompt};
use objc2_core_foundation::{CFBoolean, CFDictionary, CFString};
pub fn accessibility_trusted() -> bool { unsafe { AXIsProcessTrusted() } }
pub fn request_accessibility() -> bool {
    // signature: unsafe extern "C-unwind" fn AXIsProcessTrustedWithOptions(options: Option<&CFDictionary>) -> bool
    // kAXTrustedCheckOptionPrompt is a CFStringRef key whose value is a CFBooleanRef ("whether the user will be informed if the current process is untrusted")
    let key: &CFString = unsafe { kAXTrustedCheckOptionPrompt }.expect("kAXTrustedCheckOptionPrompt");
    let dict = CFDictionary::from_slices(&[key], &[CFBoolean::new(true).as_ref()]);   // exact constructor name UNVERIFIED for objc2-core-foundation 0.3
    unsafe { AXIsProcessTrustedWithOptions(Some(&dict)) }
}
```

Apple facts used above: `requestAccess(for:completionHandler:)` is macOS 10.14+, "doesn't block the thread while the system is prompting", "until the user grants permission, the system only vends black video frames and silent audio samples", and "Return control to the main queue ... before performing user interface updates". `AVAuthorizationStatus.notDetermined` is the default. `CGPreflightScreenCaptureAccess`/`CGRequestScreenCaptureAccess` are `func ... -> Bool`, macOS 10.15+. ([requestAccess](https://developer.apple.com/documentation/avfoundation/avcapturedevice/requestaccess(for:completionhandler:)), [CGPreflightScreenCaptureAccess](https://developer.apple.com/documentation/coregraphics/cgpreflightscreencaptureaccess()), [CGRequestScreenCaptureAccess](https://developer.apple.com/documentation/coregraphics/cgrequestscreencaptureaccess()), [AXIsProcessTrustedWithOptions on docs.rs](https://docs.rs/objc2-application-services/latest/objc2_application_services/fn.AXIsProcessTrustedWithOptions.html), [CGRequestScreenCaptureAccess on docs.rs](https://docs.rs/objc2-core-graphics/latest/objc2_core_graphics/fn.CGRequestScreenCaptureAccess.html), [moq-video avfoundation.rs](https://docs.rs/crate/moq-video/latest/source/src/capture/avfoundation.rs))

Deep links to the Privacy pane for the "Open System Settings" button (URL scheme is widely used but **UNVERIFIED** against an Apple doc): `x-apple.systempreferences:com.apple.preference.security?Privacy_Microphone`, `?Privacy_ScreenCapture`, `?Privacy_Accessibility`, `?Privacy_AudioCapture`. Open with `tauri-plugin-opener` or `open::that`.

Sidecar caveat: when the Swift sidecars (`audio-tap`, `screen-frames`) are launched by the app, TCC attributes the prompt to the *responsible process*, which is the `.app` (moq-video comment: "The prompt is attributed to the responsible app (the one that launched the process), so a bare CLI inherits its host app's grant"). So prompts and grants belong to the app bundle, as long as the sidecar is inside `Contents/MacOS` and launched by the app, not by a shell.

---

## 9. Info.plist keys and how Tauri merges them

Create `src-tauri/Info.plist`; Tauri merges it over the generated plist (user keys win because they are inserted last). `bundle.macOS.infoPlist` can point at a different path; otherwise "Tauri also checks for an `Info.plist` beside the config file." Do not override `CFBundleVersion`/`CFBundleShortVersionString` there (conflicts). ([macOS bundle guide](https://v2.tauri.app/distribute/macos-application-bundle/), [MacConfig](https://v2.tauri.app/reference/config/), [bundler app.rs](https://github.com/tauri-apps/tauri/blob/dev/crates/tauri-bundler/src/bundle/macos/app.rs))

```xml
<?xml version="1.0" encoding="UTF-8"?>
<!DOCTYPE plist PUBLIC "-//Apple//DTD PLIST 1.0//EN" "http://www.apple.com/DTDs/PropertyList-1.0.dtd">
<plist version="1.0">
<dict>
  <key>NSMicrophoneUsageDescription</key>
  <string>Meetings records your microphone so your side of the meeting is transcribed.</string>
  <key>NSAudioCaptureUsageDescription</key>
  <string>Meetings captures the audio other participants send so their words can be transcribed. Nothing leaves this Mac.</string>
  <!-- Screen Recording has no usage key; Accessibility has none. -->
  <key>NSAppleEventsUsageDescription</key>
  <string>Only needed if the AppleScript login-item launcher is used.</string>
  <key>NSSupportsAutomaticTermination</key><false/>
  <key>NSSupportsSuddenTermination</key><false/>
  <!-- optional, menu-bar-only mode instead of ActivationPolicy::Accessory: -->
  <!-- <key>LSUIElement</key><true/> -->
</dict>
</plist>
```

`tauri dev` does not run through the bundler, so in dev the binary runs without this plist. Microphone access through AVFoundation without `NSMicrophoneUsageDescription` "raises an exception" (crash). Two practical choices: (1) in dev, test audio only from the bundled `.app` (`tauri build --debug --bundles app`), or (2) keep a dev `Info.plist` next to the dev binary; Cargo can embed one into the executable with `cargo:rustc-link-arg=-Wl,-sectcreate,__TEXT,__info_plist,Info.plist` in `build.rs` (the `__info_plist` section trick is standard macOS; its interaction with Tauri's dev run is **UNVERIFIED**). `bundle.macOS.minimumSystemVersion` should be `"14.2"` (process taps) and the default is `"10.13"`.

---

## 10. Entitlements (hardened runtime, no sandbox)

Set `bundle.macOS.entitlements: "Entitlements.plist"` and leave `hardenedRuntime: true` (default). Tauri passes `--options runtime` only to executables, never to non-executables. Hardened Runtime entitlements (Apple): runtime exceptions `com.apple.security.cs.allow-jit`, `allow-unsigned-executable-memory`, `allow-dyld-environment-variables`, `disable-library-validation`, `disable-executable-page-protection`, `debugger`; resource access `com.apple.security.device.audio-input`, `device.camera`, `personal-information.*`, `automation.apple-events`. "The default value of these Boolean entitlements is false ... Don't include an entitlement if the value is false." ([Hardened Runtime](https://developer.apple.com/documentation/security/hardened-runtime), [audio-input](https://developer.apple.com/documentation/bundleresources/entitlements/com.apple.security.device.audio-input), [disable-library-validation](https://developer.apple.com/documentation/bundleresources/entitlements/com.apple.security.cs.disable-library-validation))

```xml
<plist version="1.0"><dict>
  <!-- Hardened runtime, no App Sandbox -->
  <key>com.apple.security.device.audio-input</key><true/>      <!-- mic + Core Audio input under hardened runtime -->
  <key>com.apple.security.cs.disable-library-validation</key><true/>
  <!-- needed if libonnxruntime.dylib / sherpa-onnx dylibs are not signed with the same identity as the app;
       library validation only allows libraries "signed by Apple or signed with the same Team ID as the main executable".
       Not needed if everything is statically linked or re-signed with the same identity at bundle time (Tauri signs frameworks listed in bundle.macOS.frameworks). -->
  <key>com.apple.security.cs.allow-unsigned-executable-memory</key><true/>   <!-- only if onnxruntime/XNNPACK JIT trips the runtime; try without first (UNVERIFIED need) -->
  <key>com.apple.security.automation.apple-events</key><true/>               <!-- only for MacosLauncher::AppleScript -->
</dict></plist>
```

Screen Recording, Accessibility and System Audio Recording are TCC-only; they have no entitlement in a non-sandboxed app. With ad-hoc signing (`-`) `--options runtime` still applies; openclaw's docs note they disable hardened runtime for ad-hoc builds to avoid library-validation crashes with third-party frameworks, which is the same concern as the onnxruntime dylib above.

---

## 11. Sidecars (`externalBin`) and resources (`bundle.resources`)

Sidecars ([guide](https://v2.tauri.app/develop/sidecar/)):

- `tauri.conf.json`: `"bundle": { "externalBin": ["binaries/audio-tap", "binaries/screen-frames"] }` (paths relative to `src-tauri`).
- Files must exist as `src-tauri/binaries/audio-tap-aarch64-apple-darwin` (suffix = `rustc --print host-tuple`). Build them from `native/*` with `swiftc -O -target arm64-apple-macos14.2 ... -o src-tauri/binaries/audio-tap-aarch64-apple-darwin` in a `build.rs` or a `beforeBuildCommand`.
- The bundler copies them to `Contents/MacOS/` next to the main executable and signs them (inside-out: frameworks, external binaries, bundled binaries, then the `.app`).
- Run from Rust with `tauri-plugin-shell` (`.plugin(tauri_plugin_shell::init())`), name only, no path:

```rust
use tauri_plugin_shell::{ShellExt, process::CommandEvent};
let (mut rx, child) = app.shell().sidecar("audio-tap")?.args(["--rate", "16000"]).spawn()?;
tauri::async_runtime::spawn(async move {
    while let Some(ev) = rx.recv().await {
        match ev {
            CommandEvent::Stdout(bytes) => { /* PCM chunk */ }
            CommandEvent::Stderr(bytes) => { /* log */ }
            CommandEvent::Terminated(_) => break,
            _ => {}
        }
    }
});
```

For a binary stdout stream of PCM, the shell plugin's line-oriented event stream is a poor fit (it splits on newlines and the Swift helper writes raw frames); alternatives: have the Swift helper write to a Unix socket / named pipe the Rust side reads with `tokio::net::UnixStream`, or spawn with `std::process::Command` using the resolved path `app.path().resolve("audio-tap", BaseDirectory::Resource)`-style (sidecars live in `Contents/MacOS`, so resolve as `std::env::current_exe()?.parent()?.join("audio-tap")` in release and `src-tauri/binaries/audio-tap-aarch64-apple-darwin` in dev; `tauri_plugin_shell::process::Command::new_sidecar` also resolves the path for you, **UNVERIFIED** exact API). JS use needs `shell:allow-execute` / `shell:allow-spawn` with `{ "name": "binaries/audio-tap", "sidecar": true }`; not needed if only Rust spawns them.

Resources ([guide](https://v2.tauri.app/develop/resources/)):

- Array form keeps structure under `$RESOURCE`; map form `{ "src": "dest" }` lets you rename, but globs flatten. `../x` becomes `_up_/x`, absolute roots become `_root_/`. `"dir/**"` errors (`**` matches only directories); use `"dir/**/*"`.
- macOS: `$RESOURCE` is `Contents/Resources` (`resource_dir` "Resolves to `${exe_dir}/../Resources` (inside .app)"). ([PathResolver](https://docs.rs/tauri/latest/tauri/path/struct.PathResolver.html))
- Runtime: `app.path().resolve("models/silero_vad.onnx", tauri::path::BaseDirectory::Resource)?` (from `setup` or a command via `AppHandle`).
- App data dir on macOS: `app.path().app_data_dir()` = `~/Library/Application Support/<bundle identifier>`; set `identifier` to e.g. `com.mihir.meetings` and DESIGN.md's `~/Library/Application Support/MeetingsTracker/` becomes that path (or use `app > appDirectoriesOverride`, **UNVERIFIED** exact key).

Do not bundle the 670 MB Orukeet model as a resource (bundle size, and the resource is re-copied and re-signed every build). Keep DESIGN.md's plan: models live in app data, copied/symlinked from `~/.cache/openwhispr` on first run. Small models (Silero VAD, ~2 MB) can be resources.

---

## 12. Signing a personal build so TCC permissions persist

### Why ad-hoc (`-`) breaks TCC

Apple DTS (Quinn), Aug 2025: "macOS tracks code identity using the code's designated requirement. Ad hoc signed code does not include a stable DR, and thus macOS is unable to tell that version N+1 of your app is the 'same code' as version N." TN3127: "Unsigned code has no DR. Ad hoc signed code ... has a DR but it's tied to that specific version of the code ... If you tweak the code and run it again, macOS repeats that prompt." The ad-hoc DR is a `cdhash H"..."` constraint, which changes with every build. Apple's fix list is Apple Development / Apple Distribution / Developer ID certificates. ([forum thread 795739](https://developer.apple.com/forums/thread/795739), [TN3127](https://developer.apple.com/documentation/technotes/tn3127-inside-code-signing-requirements))

Tauri's bundler runs `codesign --force -s <identity> [--options runtime] [--keychain <p>] [--entitlements <p>] <path>` per target, no `--deep`, no `--timestamp`; `"signingIdentity": "-"` is passed through to `-s -` unchanged; `--no-sign` skips signing; with no identity at all the bundler does not sign (the linker's own ad-hoc signature on Apple Silicon remains, **UNVERIFIED** here but standard `ld` behaviour). ([keychain.rs](https://github.com/tauri-apps/tauri/blob/dev/crates/tauri-macos-sign/src/keychain.rs), [sign.rs](https://github.com/tauri-apps/tauri/blob/dev/crates/tauri-bundler/src/bundle/macos/sign.rs), [signing guide](https://v2.tauri.app/distribute/sign/macos/))

### Options without a paid Apple Developer account

1. **Free Apple ID + Xcode "Apple Development" certificate (best).** Sign in to Xcode with any Apple ID (no paid program needed), create a certificate under Settings > Accounts > Manage Certificates. The DR becomes `identifier "com.mihir.meetings" and anchor apple generic and certificate leaf[subject.CN] = "Apple Development: ..." and certificate 1[field.1.2.840.113635.100.6.2.1]`, which is stable across rebuilds (TN3127). **UNVERIFIED**: that a free (non-program) Apple ID can mint an Apple Development certificate usable by `codesign` outside Xcode; it has worked historically for local development ("Personal Team"), and the certificate expires yearly. Then:

   ```bash
   security find-identity -v -p codesigning            # copy the "Apple Development: Name (TEAMID)" line
   export APPLE_SIGNING_IDENTITY="Apple Development: Mihir Shilpi (XXXXXXXXXX)"
   cargo tauri build --bundles app
   codesign -dvv --display -r - "target/release/bundle/macos/Meetings.app"   # check: designated => identifier ... anchor apple generic ...
   ```
   or `"bundle": { "macOS": { "signingIdentity": "Apple Development: ..." } }`.

2. **Self-signed code-signing certificate (works, Apple does not endorse it).** Keychain Access > Certificate Assistant > Create a Certificate; name e.g. `Meetings Dev Signing`, Identity Type "Self Signed Root", Certificate Type **"Code Signing"**; after creation set Trust > Code Signing to "Always Trust". `codesign`'s default DR for a non-Apple chain (from Apple's `drmaker.cpp`: `nonAppleAnchor()` "nail[s] the last cert with the leaf's Organization value" by hash; for a self-signed cert leaf = anchor) is `identifier "com.mihir.meetings" and certificate leaf = H"<sha1 of your cert>"` (exact rendering **UNVERIFIED**; read it with `codesign -d -r - Meetings.app`). The hash is stable as long as you keep the same certificate, so TCC grants survive rebuilds. Community write-ups (openclaw, macos-codesign-skill) agree: "Same bundle ID + same certificate = same app identity to TCC." Use it the same way: `APPLE_SIGNING_IDENTITY="Meetings Dev Signing"`. Gatekeeper will complain if the app is ever copied to another Mac, which does not matter for a personal build. ([Keychain Access guide](https://support.apple.com/guide/keychain-access/create-self-signed-certificates-kyca8916/mac), [drmaker.cpp](https://git.saurik.com/apple/libsecurity_codesigning.git/blob/HEAD:/lib/drmaker.cpp), [openclaw signing notes](https://docs.openclaw.ai/platforms/mac/signing), [Code Signing Requirement Language](https://developer.apple.com/library/archive/documentation/Security/Conceptual/CodeSigningGuide/RequirementLang/RequirementLang.html))

3. **Stay ad-hoc and re-grant** after each build (what happens by default). Acceptable only in the first weeks of development; `tccutil reset ScreenCapture com.mihir.meetings` etc. clears stale rows.

### Other rules that keep TCC happy

- Same bundle identifier, same install path (`/Applications/Meetings.app`), same signing certificate. Changing any of the three looks like a new app.
- Keep the code-signing identifier (= bundle id) different for sidecars only if they are standalone bundles; Tauri signs sidecars as plain Mach-O executables inside `Contents/MacOS`, and TCC attributes their prompts to the responsible app anyway.
- `tauri dev` runs `target/debug/meetings` unsigned/ad-hoc from a different path; its TCC grants are separate from the `.app`'s. Test permission flows from a debug *bundle* (`cargo tauri build --debug --bundles app`) and launch that.
- After granting Screen Recording the process must be restarted (classic behaviour; **UNVERIFIED** for macOS 15/26, test).
- Notarization is impossible without a paid account; irrelevant for a personal build (Gatekeeper is only consulted for downloaded apps).

---

## 13. Recommended `tauri.conf.json` skeleton for this app

```jsonc
{
  "$schema": "https://schema.tauri.app/config/2",
  "productName": "Meetings",
  "identifier": "com.mihir.meetings",
  "build": { "beforeBuildCommand": "pnpm build", "beforeDevCommand": "pnpm dev", "frontendDist": "../dist", "devUrl": "http://localhost:1420" },
  "app": {
    "windows": [
      { "label": "main", "title": "Meetings", "width": 1100, "height": 720, "minWidth": 820, "minHeight": 520,
        "transparent": true, "titleBarStyle": "Overlay", "hiddenTitle": true,
        "windowEffects": { "effects": ["sidebar"] } }
      // "hud" is created in Rust via tauri-nspanel
    ],
    "trayIcon": { "id": "main", "iconPath": "icons/trayTemplate.png", "iconAsTemplate": true, "tooltip": "Meetings" },
    "security": { "csp": null }
  },
  "bundle": {
    "active": true,
    "targets": ["app"],
    "icon": ["icons/icon.icns"],
    "externalBin": ["binaries/audio-tap", "binaries/screen-frames"],
    "resources": { "models/silero_vad.onnx": "models/silero_vad.onnx" },
    "macOS": {
      "minimumSystemVersion": "14.2",
      "entitlements": "Entitlements.plist",
      "hardenedRuntime": true,
      "signingIdentity": null          // set APPLE_SIGNING_IDENTITY in the shell instead
    }
  }
}
```

Plugins in `lib.rs`, in this order: `single_instance` (first), `shell`, `notification`, `autostart`, `nspanel`, then `setup` builds the tray and the HUD panel. Capabilities for the webview: `core:default`, `core:window:allow-start-dragging`, plus whatever the UI calls; permission checks are Rust commands, so no `macos-permissions:*` capability is needed.

---

## 14. Things to test on the Mac on day one (because the docs did not settle them)

1. JSON key names for `windowEffects`/`trafficLightPosition` against `src-tauri/gen/schemas/desktop-schema.json`.
2. `tauri-nspanel` `tauri_panel!` config keys and whether `order_front_regardless()` on a `nonactivating_panel` really leaves Zoom as the active app.
3. Whether a free Apple ID yields an "Apple Development" identity usable from the CLI; otherwise fall back to the self-signed certificate and check the DR with `codesign -d -r -`.
4. objc2 feature names for `objc2-av-foundation` (`AVCaptureDevice`, `AVMediaFormat`) and the `CFDictionary` constructor in `objc2-core-foundation` 0.3.
5. Whether the system-audio tap prompt is attributed to the `.app` when the tap runs in the Swift sidecar, and whether `NSAudioCaptureUsageDescription` in the app's Info.plist is enough.
6. Whether onnxruntime/sherpa dylibs load under hardened runtime without `disable-library-validation` once signed with the app's identity via `bundle.macOS.frameworks`.
