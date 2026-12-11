//! The S3 tab of the Remote dialog.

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
use ve_ui_model::remote_form::{S3Fields, Shown};

pub(super) struct S3Form {
    bucket: Entity<InputState>,
    prefix: Entity<InputState>,
    endpoint: Entity<InputState>,
    region: Entity<InputState>,
    profile: Entity<InputState>,
    key: Entity<InputState>,
    secret: Entity<InputState>,
    /// `endpoint/bucket/key` URLs were switched on.
    path_style: Rc<Cell<bool>>,
}

impl S3Form {
    pub(super) fn new(window: &mut Window, cx: &mut Context<SettingsPage>) -> Self {
        let mut input = |hint: &'static str| cx.new(|cx| InputState::new(window, cx).placeholder(hint));
        let (bucket, prefix, endpoint) = (
            input("my-bucket"),
            input("backups/2024 (optional)"),
            input("https://host:9000 (optional)"),
        );
        let (region, profile, key) = (input("us-east-1"), input("default"), input("AKIA..."));
        let secret = cx.new(|cx| InputState::new(window, cx).placeholder("stored in the OS keyring").masked(true));
        Self {
            bucket,
            prefix,
            endpoint,
            region,
            profile,
            key,
            secret,
            path_style: Rc::default(),
        }
    }
}

impl RemoteForm for S3Form {
    fn title(&self) -> &'static str {
        S3Fields::TITLE
    }

    fn note(&self) -> &'static str {
        S3Fields::NOTE
    }

    fn inputs(&self) -> Vec<&Entity<InputState>> {
        vec![
            &self.bucket,
            &self.prefix,
            &self.endpoint,
            &self.region,
            &self.profile,
            &self.key,
            &self.secret,
        ]
    }

    fn reset(&self, window: &mut Window, cx: &mut App) {
        self.path_style.set(false);
        secret_hint(&self.secret, false, window, cx);
    }

    fn fill(&self, remote: &Remote, window: &mut Window, cx: &mut App) -> bool {
        let Some(Shown { fields: f, secret_kept }) = S3Fields::show(remote) else {
            return false;
        };
        self.path_style.set(f.path_style);
        set(&self.bucket, &f.bucket, window, cx);
        set(&self.prefix, &f.prefix, window, cx);
        set(&self.endpoint, &f.endpoint, window, cx);
        set(&self.region, &f.region, window, cx);
        set(&self.profile, &f.profile, window, cx);
        set(&self.key, &f.key, window, cx);
        set(&self.secret, "", window, cx);
        secret_hint(&self.secret, secret_kept, window, cx);
        true
    }

    fn read(&self, editing: Option<&Remote>, cx: &App) -> Result<(Remote, Option<String>), String> {
        S3Fields {
            bucket: value(&self.bucket, cx),
            prefix: value(&self.prefix, cx),
            endpoint: value(&self.endpoint, cx),
            region: value(&self.region, cx),
            profile: value(&self.profile, cx),
            key: value(&self.key, cx),
            secret: value(&self.secret, cx),
            path_style: self.path_style.get(),
        }
        .read(editing)
    }

    fn body(&self, field: &Field<'_>, page: &Entity<SettingsPage>, cx: &App) -> Div {
        let (path_style, muted) = (self.path_style.get(), palette(cx).muted);
        v_flex()
            .gap(px(11.))
            .child(
                h_flex()
                    .gap(px(12.))
                    .child(field("Bucket", &self.bucket))
                    .child(field("Prefix", &self.prefix)),
            )
            .child(
                h_flex()
                    .gap(px(12.))
                    .child(field("Endpoint", &self.endpoint))
                    .child(field("Region", &self.region)),
            )
            .child(field("Profile", &self.profile))
            .child(
                h_flex()
                    .gap(px(12.))
                    .child(field("Access key", &self.key))
                    .child(field("Secret", &self.secret)),
            )
            .child(
                h_flex()
                    .gap(px(10.))
                    .items_center()
                    .child(Switch::new("s3-path-style").checked(path_style).on_click({
                        let (page, flag) = (page.clone(), self.path_style.clone());
                        move |checked: &bool, _, cx| {
                            flag.set(*checked);
                            page.update(cx, |page, cx| page.forget_check(cx));
                        }
                    }))
                    .child(div().text_color(muted).child("Path-style URLs (MinIO and most custom endpoints)")),
            )
    }
}
