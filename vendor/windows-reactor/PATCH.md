# Vendored `windows-reactor` 0.101.0

Upstream: <https://crates.io/crates/windows-reactor/0.101.0> (MIT OR Apache-2.0; licenses alongside).
Wired in through `[patch.crates-io]` in the workspace `Cargo.toml`.

## 1. DropDownButton menus open downward (`src/native/winui/attachments.rs`)

`WinUiAdapter::set_menu` builds the MenuFlyout behind `DropDownButton.menu(..)` in
code with `MenuFlyout::new()` and never sets a placement, so it keeps
`FlyoutBase`'s default, `Top`: every dropdown menu (the scheduling page's
更多 / 添加节点 / 视图) opened upward over its own button even with plenty of room
below. The patch sets `BottomEdgeAlignedLeft` for `ObjectType::DropDownButton`
only — the placement a XAML `DropDownButton`/`ComboBox` uses; WinUI still flips
to another side when the preferred one does not fit. Plain `Button.menu(..)`
keeps upstream behaviour.

Upstream's declarative `Menu` carries no placement option (`Flyout` does, via
`Flyout::placement`), and upstream's own `transient_menu.rs` already sets
`BottomEdgeAlignedLeft`, so only the declarative attachment path needs this.

## 2. Mouse wheel on a Border (`on_pointer_wheel_changed`)

Upstream still has no wheel event: `IUIElement.PointerWheelChanged` exists only
as an untyped vtable placeholder and `PointerPointProperties.MouseWheelDelta` is
not bound. The workflow canvas needs the wheel to zoom. Added, all marked
`GTT PATCH`:

- `Border::on_pointer_wheel_changed` — a copy of the PointerMoved plumbing in
  `src/generated.rs` (event id, Border event contract) and
  `src/generated_declarations.rs` (builder method), plus `src/native/generated.rs`
  (field/init/clear/dispatch and the subscription);
- `PointerEventInfo::wheel_delta` (`src/declaration.rs`), 120 per notch, 0 for
  every other event; `src/native/winui/events.rs` reads the delta only for the
  wheel subscription and ignores horizontal wheel;
- typed `PointerWheelChanged` / `RemovePointerWheelChanged` slots and methods on
  `IUIElement`, a typed `IsHorizontalMouseWheel`, and `IsXButton1Pressed` /
  `IsXButton2Pressed` / `MouseWheelDelta` appended to `IPointerPointProperties`
  (`src/native/bindings.rs`). 0.101 already reserves the two wheel slots as
  `usize` placeholders in the published order, so only their types change;
  `MouseWheelDelta` follows the interface's alphabetical getter order (after the
  two XButton getters) and its neighbours are all 1–4 byte getters, so a wrong
  slot reads 0 or junk, never writes past the i32 — the app only accepts
  0 < |delta| <= 2400.

Drop this vendor copy once upstream sets a downward default for DropDownButton
menus (or lets `Menu` carry a placement) and exposes a wheel event.
