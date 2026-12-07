//! Accounts and skins screen. The state is [`AccountsState`](crate::ui::accounts_view::AccountsState).

use gpui_kit::{AnyElement, AppContext as _, Context, IntoElement, Window};

use crate::app::HermesApp;
use crate::ui::accounts_view::AccountsState;

pub fn render(app: &mut HermesApp, window: &mut Window, cx: &mut Context<HermesApp>) -> AnyElement {
    app.screen::<AccountsState>(cx, |cx| cx.new(|cx| AccountsState::new(window, cx))).into_any_element()
}
