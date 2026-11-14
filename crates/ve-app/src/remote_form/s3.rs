//! The S3 tab of the Remote dialog.

use super::{Field, RemoteForm, secret_hint, set};
use crate::settings_page::SettingsPage;
use crate::theme::palette;
use gpui_kit::component::input::InputState;
use gpui_kit::component::switch::Switch;
use gpui_kit::component::{h_flex, v_flex};
use gpui_kit::*;
use std::cell::Cell;
use std::rc::Rc;
use ve_core::{Remote, S3Remote};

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
        "S3"
    }

    fn note(&self) -> &'static str {
        "Keys left empty: AWS_* or ~/.aws"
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
        let Remote::S3(remote) = remote else { return false };
        self.path_style.set(remote.path_style);
        set(&self.bucket, &remote.bucket, window, cx);
        set(&self.prefix, &remote.prefix, window, cx);
        set(&self.endpoint, remote.endpoint.as_deref().unwrap_or(""), window, cx);
        set(&self.region, &remote.region, window, cx);
        set(&self.profile, remote.profile.as_deref().unwrap_or(""), window, cx);
        set(&self.key, remote.access_key.as_deref().unwrap_or(""), window, cx);
        set(&self.secret, "", window, cx);
        secret_hint(&self.secret, remote.access_key.is_some(), window, cx);
        true
    }

    /// Empty Region and Endpoint are taken from the profile or the environment, as the AWS tools
    /// do. The secret of the Remote being edited stays when none is typed for the same Access key.
    fn read(&self, editing: Option<&Remote>, cx: &App) -> Result<(Remote, Option<String>), String> {
        let text = |i: &Entity<InputState>| i.read(cx).value().trim().to_owned();
        let (profile, key, secret) = (text(&self.profile), text(&self.key), self.secret.read(cx).value().to_string());
        let defaults = ve_scan::s3::with_system_chain(|c| c.defaults(Some(profile.as_str()).filter(|p| !p.is_empty())));
        let (mut region, mut endpoint) = (text(&self.region), text(&self.endpoint));
        if region.is_empty() {
            region = defaults.region.unwrap_or_else(|| "us-east-1".into());
        }
        if endpoint.is_empty() {
            endpoint = defaults.endpoint.unwrap_or_default();
        }
        let remote = S3Remote::new(
            &text(&self.bucket),
            &text(&self.prefix),
            &endpoint,
            &region,
            self.path_style.get(),
            &profile,
            &key,
        )?;
        let kept = matches!(editing, Some(Remote::S3(old)) if old.access_key.is_some() && old.access_key == remote.access_key);
        match (key.is_empty(), secret.is_empty()) {
            (false, _) if !profile.is_empty() => return Err("Use a Profile or an Access key, not both".into()),
            (false, true) if kept => {}
            (false, true) => return Err("Enter the Secret key that goes with the Access key".into()),
            (true, false) => return Err("Enter the Access key that goes with the Secret key".into()),
            _ => {}
        }
        Ok((Remote::S3(remote), Some(secret).filter(|s| !s.is_empty())))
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
