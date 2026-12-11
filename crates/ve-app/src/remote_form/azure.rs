//! The Azure Blob tab of the Remote dialog.

use super::{Field, RemoteForm, secret_hint, set, value};
use crate::settings_page::SettingsPage;
use crate::theme::palette;
use gpui_kit::component::input::InputState;
use gpui_kit::component::switch::Switch;
use gpui_kit::component::{h_flex, v_flex};
use gpui_kit::*;
use std::cell::Cell;
use std::rc::Rc;
use ve_core::Remote;
use ve_ui_model::remote_form::{AzureFields, Shown};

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
        AzureFields::TITLE
    }

    fn note(&self) -> &'static str {
        AzureFields::NOTE
    }

    fn inputs(&self) -> Vec<&Entity<InputState>> {
        vec![&self.account, &self.container, &self.prefix, &self.endpoint, &self.secret]
    }

    fn reset(&self, window: &mut Window, cx: &mut App) {
        self.sas.set(false);
        secret_hint(&self.secret, false, window, cx);
    }

    fn fill(&self, remote: &Remote, window: &mut Window, cx: &mut App) -> bool {
        let Some(Shown { fields: f, secret_kept }) = AzureFields::show(remote) else {
            return false;
        };
        self.sas.set(f.sas);
        set(&self.account, &f.account, window, cx);
        set(&self.container, &f.container, window, cx);
        set(&self.prefix, &f.prefix, window, cx);
        set(&self.endpoint, &f.endpoint, window, cx);
        set(&self.secret, "", window, cx);
        secret_hint(&self.secret, secret_kept, window, cx);
        true
    }

    fn read(&self, editing: Option<&Remote>, cx: &App) -> Result<(Remote, Option<String>), String> {
        AzureFields {
            account: value(&self.account, cx),
            container: value(&self.container, cx),
            prefix: value(&self.prefix, cx),
            endpoint: value(&self.endpoint, cx),
            secret: value(&self.secret, cx),
            sas: self.sas.get(),
        }
        .read(editing)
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
