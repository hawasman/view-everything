//! The Azure Blob tab of the Remote dialog.

use super::{Field, RemoteForm, secret_hint, set};
use crate::settings_page::SettingsPage;
use crate::theme::palette;
use gpui_kit::component::input::InputState;
use gpui_kit::component::switch::Switch;
use gpui_kit::component::{h_flex, v_flex};
use gpui_kit::*;
use std::cell::Cell;
use std::rc::Rc;
use ve_core::{AzureRemote, Remote};

pub(super) struct AzureForm {
    account: Entity<InputState>,
    container: Entity<InputState>,
    prefix: Entity<InputState>,
    endpoint: Entity<InputState>,
    secret: Entity<InputState>,
    /// The secret is a SAS token rather than an account key.
    sas: Rc<Cell<bool>>,
}

impl AzureForm {
    pub(super) fn new(window: &mut Window, cx: &mut Context<SettingsPage>) -> Self {
        let mut input = |hint: &'static str| cx.new(|cx| InputState::new(window, cx).placeholder(hint));
        let (account, container, prefix) = (input("mystorageaccount"), input("backups"), input("2024 (optional)"));
        let endpoint = input("Azurite etc. (optional)");
        let secret = cx.new(|cx| InputState::new(window, cx).placeholder("stored in the OS keyring").masked(true));
        Self {
            account,
            container,
            prefix,
            endpoint,
            secret,
            sas: Rc::default(),
        }
    }
}

impl RemoteForm for AzureForm {
    fn title(&self) -> &'static str {
        "Azure"
    }

    fn note(&self) -> &'static str {
        "Account key or SAS token"
    }

    fn inputs(&self) -> Vec<&Entity<InputState>> {
        vec![&self.account, &self.container, &self.prefix, &self.endpoint, &self.secret]
    }

    fn reset(&self, window: &mut Window, cx: &mut App) {
        self.sas.set(false);
        secret_hint(&self.secret, false, window, cx);
    }

    fn fill(&self, remote: &Remote, window: &mut Window, cx: &mut App) -> bool {
        let Remote::Azure(remote) = remote else { return false };
        self.sas.set(remote.sas);
        set(&self.account, &remote.account, window, cx);
        set(&self.container, &remote.container, window, cx);
        set(&self.prefix, &remote.prefix, window, cx);
        set(&self.endpoint, remote.endpoint.as_deref().unwrap_or(""), window, cx);
        set(&self.secret, "", window, cx);
        secret_hint(&self.secret, true, window, cx);
        true
    }

    /// The secret of the Remote being edited stays when none is typed, unless it was the other
    /// kind of secret or is for another endpoint.
    fn read(&self, editing: Option<&Remote>, cx: &App) -> Result<(Remote, Option<String>), String> {
        let text = |i: &Entity<InputState>| i.read(cx).value().trim().to_owned();
        let sas = self.sas.get();
        let remote = AzureRemote::new(
            &text(&self.account),
            &text(&self.container),
            &text(&self.prefix),
            &text(&self.endpoint),
            sas,
        )?;
        let secret = self.secret.read(cx).value().trim().to_owned();
        // The stored secret is only for the endpoint and kind it was typed for.
        let kept = matches!(editing, Some(Remote::Azure(old)) if old.identity() == remote.identity() && old.sas == sas);
        if secret.is_empty() && !kept {
            return Err(if sas { "Enter the SAS token" } else { "Enter the account key" }.into());
        }
        Ok((Remote::Azure(remote), Some(secret).filter(|s| !s.is_empty())))
    }

    fn body(&self, field: &Field<'_>, page: &Entity<SettingsPage>, cx: &App) -> Div {
        let (sas, muted) = (self.sas.get(), palette(cx).muted);
        v_flex()
            .gap(px(11.))
            .child(
                h_flex()
                    .gap(px(12.))
                    .child(field("Account", &self.account))
                    .child(field("Container", &self.container)),
            )
            .child(
                h_flex()
                    .gap(px(12.))
                    .child(field("Prefix", &self.prefix))
                    .child(field("Endpoint", &self.endpoint)),
            )
            .child(field(if sas { "SAS token" } else { "Account key" }, &self.secret))
            .child(
                h_flex()
                    .gap(px(10.))
                    .items_center()
                    .child(Switch::new("azure-sas").checked(sas).on_click({
                        let (page, flag) = (page.clone(), self.sas.clone());
                        move |checked: &bool, _, cx| {
                            flag.set(*checked);
                            page.update(cx, |page, cx| page.forget_check(cx));
                        }
                    }))
                    .child(div().text_color(muted).child("The secret is a SAS token, not an account key")),
            )
    }
}
